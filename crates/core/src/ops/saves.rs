//! Save sync of a game for the surfaces (F-SAV-04, F-SAV-07, F-SAV-08):
//! its status, the save commands, the save folder candidates and the list of
//! all of them ([`list`]).
//!
//! A game of prefix mode `shared` has one vault for every sandbox: the
//! route's sandbox only has to exist, the commands act through the first
//! running session that shows the game, else the first sandbox that does.
//! Any other game has a vault per sandbox, which must show it.

mod list;

pub use list::{list, list_with};

use podstage_proto::api::{
    SaveAction, SaveCandidates, SaveCandidatesRequest, SaveCommand, SaveMessage, SaveScope,
    SaveStatus, Side,
};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{self, Config, field};
use crate::error::{Error, Result};
use crate::games::model::{self, Game, Roots};
use crate::games::places::{KeptLibraries, Reach, SessionReach};
use crate::ops::fs;
use crate::podman::argv;
use crate::podman::calls::{self, Running};
use crate::run::{Caller, Ctx, Silent};
use crate::saves::candidates::{self, Place};
use crate::saves::engine::parse_keep;
use crate::saves::{host, plan, status as save_status};
use crate::session::way;

/// The game and the sandbox its saves act through; None for a shared game
/// no sandbox shows.
struct Target {
    game: Game,
    sid: Option<Sid>,
}

fn target(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    id: &GameId,
    now: Option<&Running>,
) -> Result<Target> {
    let sandbox = cfg
        .sandboxes
        .iter()
        .find(|s| &s.name == sid)
        .ok_or_else(|| {
            Error::new(Code::NotFound, format!("no sandbox {sid}")).with("sandbox", sid.as_str())
        })?;
    let game = find(ctx, cfg, id)?;
    if plan::scope(&game) == SaveScope::Sandbox {
        if !sandbox.shows(id) {
            return Err(Error::new(
                Code::NotFound,
                format!("{} is hidden in {sid}", game.name),
            ));
        }
        return Ok(Target {
            game,
            sid: Some(sid.clone()),
        });
    }
    let showing: Vec<&Sid> = showing(cfg, id).collect();
    let live =
        |s: &Sid| now.is_some_and(|r| r.sessions.iter().any(|row| &row.sid == s && row.live()));
    let pick = showing
        .iter()
        .find(|s| live(s))
        .or_else(|| showing.first())
        .map(|s| (*s).clone());
    Ok(Target { game, sid: pick })
}

/// Where a command acts when the caller names no sandbox ([`through`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Through {
    Sandbox(Sid),
    /// Two sandboxes or more show a game with a vault per sandbox: the
    /// caller names one.
    PerSandbox,
}

/// The sandbox whose vault of `game` the status and the commands act on
/// when the caller names none. A shared game has one vault: the first
/// sandbox that shows it, else the first one. Any other game is picked
/// only when one sandbox shows it, since a vault picked silently puts a
/// restore or a resolution on another sandbox's saves. `Code::NotShown`
/// when there is none.
pub fn through(ctx: &Ctx, _caller: Caller, game: &GameId) -> Result<Through> {
    let cfg = config::load(ctx)?;
    let game = find(ctx, &cfg, game)?;
    let mut shows = showing(&cfg, &game.id);
    let first = shows.next();
    if plan::scope(&game) == SaveScope::Shared {
        return first
            .or_else(|| cfg.sandboxes.first().map(|s| &s.name))
            .map(|s| Through::Sandbox(s.clone()))
            .ok_or_else(|| host::not_shown(&game));
    }
    match (first, shows.next()) {
        (Some(only), None) => Ok(Through::Sandbox(only.clone())),
        (Some(_), Some(_)) => Ok(Through::PerSandbox),
        (None, _) => Err(host::not_shown(&game)),
    }
}

fn find(ctx: &Ctx, cfg: &Config, id: &GameId) -> Result<Game> {
    model::all(cfg, &Roots::resolve(&ctx.paths))?
        .into_iter()
        .find(|g| &g.id == id)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no game {id}")))
}

/// The sandboxes that show game `id`, in config order.
fn showing<'a>(cfg: &'a Config, id: &'a GameId) -> impl Iterator<Item = &'a Sid> {
    cfg.sandboxes
        .iter()
        .filter(move |s| s.shows(id))
        .map(|s| &s.name)
}

/// The save sync of `game` through sandbox `sid` ([`save_status::of`]).
/// No runtime probe: a shared game's vault is the same from every
/// sandbox, which only feeds the problems what its session mounts
/// (`argv::reach`, read only for a session side outside the sandbox HOME).
pub fn status(ctx: &Ctx, caller: Caller, sid: &Sid, game: &GameId) -> Result<SaveStatus> {
    status_with(ctx, caller, sid, game, &KeptLibraries::for_call())
}

/// [`status`] with the host libraries read through `libs`: the service
/// keeps them between the reads a page polls.
pub fn status_with(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    game: &GameId,
    libs: &KeptLibraries,
) -> Result<SaveStatus> {
    let cfg = config::load(ctx)?;
    let t = target(ctx, &cfg, sid, game, None)?;
    let make = || reach_of(ctx, &cfg, t.sid.as_ref(), &t.game, libs);
    let reach = Reach::new(&make);
    Ok(save_status::of(ctx, &cfg, &t.game, t.sid.as_ref(), &reach))
}

/// What a session of `sid` has of `game` (`argv::reach`); unknown without
/// a sandbox: no session runs the game then.
pub(crate) fn reach_of(
    ctx: &Ctx,
    cfg: &Config,
    sid: Option<&Sid>,
    game: &Game,
    libs: &KeptLibraries,
) -> SessionReach {
    match sid {
        Some(sid) => argv::reach(ctx, cfg, sid, game, libs),
        None => SessionReach::unknown(),
    }
}

/// A save command: `resolve` (arg `host` or `sandbox`), `restore` (arg a
/// snapshot name) or `sync`.
pub fn command(
    ctx: &Ctx,
    caller: Caller,
    sid: &Sid,
    game: &GameId,
    req: SaveCommand,
) -> Result<SaveMessage> {
    let arg = req.arg.as_deref().unwrap_or("");
    match req.action {
        SaveAction::Resolve => resolve(ctx, caller, sid, game, arg),
        SaveAction::Restore => restore(ctx, caller, sid, game, arg),
        SaveAction::Sync => sync(ctx, caller, sid, game),
        SaveAction::Other(_) => Err(field("action", "resolve, restore or sync")),
    }
}

/// Settles every open conflict of the game's vault by keeping `keep`
/// (R-SAV-18). In a running session the engine runs there; with the
/// session stopped the choice is recorded and applies at its next start
/// ([`request`]).
pub fn resolve(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    game: &GameId,
    keep: &str,
) -> Result<SaveMessage> {
    let side = parse_keep(keep).map_err(|_| field("arg", "host or sandbox"))?;
    way::aside(ctx, &Silent, || run(ctx, sid, game, Action::Resolve(side)))
}

/// Restores snapshot `snapshot` into the side it was taken from
/// (R-SAV-20), in the running session only.
pub fn restore(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    game: &GameId,
    snapshot: &str,
) -> Result<SaveMessage> {
    if snapshot.is_empty() {
        return Err(field("arg", "a snapshot name"));
    }
    run(ctx, sid, game, Action::Restore(snapshot))
}

/// Reconciles the game's vault in the running session: a pending
/// resolution applied, the post of a game that ended without one.
pub fn sync(ctx: &Ctx, _caller: Caller, sid: &Sid, game: &GameId) -> Result<SaveMessage> {
    run(ctx, sid, game, Action::Sync)
}

#[derive(Debug, Clone, Copy)]
enum Action<'a> {
    Resolve(Side),
    Restore(&'a str),
    Sync,
}

fn keeping(game: &Game, side: Side) -> SaveMessage {
    SaveMessage {
        message: format!(
            "{}: keeping {}, applies at the next session start.",
            game.name,
            side.as_str()
        ),
    }
}

fn run(ctx: &Ctx, sid: &Sid, id: &GameId, action: Action<'_>) -> Result<SaveMessage> {
    let cfg = config::load(ctx)?;
    let now = way::played(ctx, calls::running(ctx)?);
    let what = match action {
        Action::Resolve(_) => "resolve",
        Action::Restore(_) => "restore",
        Action::Sync => "sync",
    };
    let t = target(ctx, &cfg, sid, id, Some(&now))?;
    let acting = match action {
        Action::Resolve(_) => host::resolvable(ctx, &t.game, t.sid.as_ref())?,
        Action::Restore(_) | Action::Sync => host::acting(ctx, &t.game, t.sid.as_ref(), what)?,
    };
    let (g, sid, dir, vault) = (&t.game, &acting.sid, &acting.dir, acting.vault);
    match action {
        Action::Restore(name)
            if !vault
                .as_ref()
                .is_some_and(|v| v.snapshot_names().iter().any(|n| n == name)) =>
        {
            return Err(Error::new(
                Code::NotFound,
                format!("{}: no snapshot {name}", g.name),
            ));
        }
        _ => {}
    }
    host::refuse_desktop(ctx, g)?;
    let session = now
        .sessions
        .iter()
        .find(|row| &row.sid == sid && row.live());
    let Some(row) = session else {
        return match action {
            Action::Resolve(side) => {
                host::request(ctx, sid, g, side)?;
                Ok(keeping(g, side))
            }
            Action::Restore(_) | Action::Sync => Err(Error::new(
                Code::SaveRefused,
                "the session is not running; start the session first",
            )),
        };
    };
    let mut lines = host::before_command(ctx, &row.name, g, dir, vault.as_ref())?;
    match action {
        Action::Sync => {}
        Action::Resolve(side) => {
            lines.extend(host::engine(ctx, &row.name, "resolve", dir, side.as_str())?)
        }
        Action::Restore(name) => lines.extend(host::engine(ctx, &row.name, "restore", dir, name)?),
    }
    Ok(SaveMessage {
        message: lines.join("\n"),
    })
}

/// What the save folder candidates refuse before the walk: the sandbox
/// and the game ([`target`]), a `prefix` the caller may not name
/// (`forbidden`) or one without `drive_c/users` (`invalid`).
pub fn check_candidates(
    ctx: &Ctx,
    caller: &Caller,
    sid: &Sid,
    game: &GameId,
    req: &SaveCandidatesRequest,
) -> Result<()> {
    place(ctx, caller, sid, game, req).map(|_| ())
}

/// The save-like folders of a Wine prefix, newest first: of the host
/// prefix `prefix` (its folder or its `drive_c`), else of the game's own
/// prefix (none when it has none). Walks the prefix: a job.
pub fn candidates(
    ctx: &Ctx,
    caller: &Caller,
    sid: &Sid,
    game: &GameId,
    req: &SaveCandidatesRequest,
) -> Result<SaveCandidates> {
    let roots = Roots::resolve(&ctx.paths);
    let candidates = match place(ctx, caller, sid, game, req)? {
        Some(p) => candidates::list(&roots, &p),
        None => Vec::new(),
    };
    Ok(SaveCandidates { candidates })
}

fn place(
    ctx: &Ctx,
    caller: &Caller,
    sid: &Sid,
    id: &GameId,
    req: &SaveCandidatesRequest,
) -> Result<Option<Place>> {
    let cfg = config::load(ctx)?;
    let t = target(ctx, &cfg, sid, id, None)?;
    let roots = Roots::resolve(&ctx.paths);
    let raw = req.prefix.as_deref().unwrap_or("");
    if raw.is_empty() {
        let home = t.sid.as_ref().and_then(|s| {
            let sc = cfg.sandboxes.iter().find(|c| &c.name == s)?;
            cfg.home_dir(&ctx.paths, sc).ok()
        });
        return Ok(candidates::own_place(&roots, &t.game, home.as_deref()));
    }
    let mut pfx = fs::check_path(ctx, caller, raw, "prefix")?;
    if pfx.file_name().is_some_and(|n| n == "drive_c") {
        pfx.pop();
    }
    let root = crate::fsx::Folder::open_beneath(&pfx, &[], false)
        .ok()
        .filter(|f| {
            f.open_below(
                &[
                    std::ffi::OsStr::new("drive_c"),
                    std::ffi::OsStr::new("users"),
                ],
                false,
            )
            .is_ok()
        })
        .ok_or_else(|| {
            field(
                "prefix",
                format!(
                    "{} is no Wine prefix: it has no drive_c/users",
                    pfx.display()
                ),
            )
        })?;
    Ok(Some(Place {
        root,
        shown: candidates::home_relative(&roots, &pfx),
        path: pfx,
        side: Side::Host,
    }))
}

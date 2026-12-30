//! The switches between prefix kinds (R-PFX-02 to R-PFX-06): a game that
//! runs per sandbox gets one shared prefix ([`to_shared_with`]), a game in
//! the desktop's prefix gets a copy of it ([`detach_with`], in
//! `prefix::detach`), a shared game runs per sandbox again
//! ([`to_parallel_with`]). Each runs from a journal (`switch.json` of the
//! game folder) under the global lock and the prefix locks: a kill
//! anywhere leaves the game out of every start until the same switch, run
//! again, finishes it (as 0.10: nothing finishes it at the service's
//! start). A switch that stopped is finished, never planned anew; a
//! finished one moves into `journals/` when the next one begins. The
//! product calls them through `ops::games`, with the appid carry.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use podstage_proto::session_files::{BackupEntry, JournalOp, MoveMethod, Ordered};
use podstage_proto::{Code, GameId, Sid};

use super::checks::{env_free, no_users, pairs_inside, refused, switchable, vaults_settled};
pub use super::detach::{check_detach, detach_with};
use super::folders::World;
use super::gamedir::GameDir;
use super::journal;
pub use super::resume::{Carry, Moved};
use super::resume::{base_journal, finish, resume, started};
use super::steps::Steps;
use super::survey::{ordered, pin_of, replaced_names, survey};
use super::{backups, guard, pin};
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::games::model::PrefixMode;
use crate::locks::GlobalGuard;
use crate::run::{Ctx, Progress};

/// Options of [`to_shared_with`].
#[derive(Debug, Clone, Default)]
pub struct ToShared {
    /// The sandbox whose prefix becomes the shared one; None: the newest.
    pub from: Option<Sid>,
}

/// Options of [`to_parallel_with`].
#[derive(Debug, Clone, Copy)]
pub struct ToParallel {
    /// `save_sync` of the game afterwards, for a game with save pairs.
    pub keep_sync: bool,
}

/// What a switch did.
#[derive(Debug, Clone, PartialEq)]
pub struct Switched {
    pub game: GameId,
    pub op: JournalOp,
    /// It finished a change that had stopped half way.
    pub resumed: bool,
    /// None for a to_parallel, which moves no prefix.
    pub moved: Option<Moved>,
    /// The backups of this change as listed now.
    pub backups: Vec<BackupEntry>,
    pub notes: Vec<String>,
    /// A leftover copy is still written: the game waits, nothing failed.
    pub waiting: Option<String>,
}

pub(super) fn open(ctx: &Ctx, game: &GameId) -> Result<(World, GameDir)> {
    let world = World::load(ctx)?;
    world.game(game)?;
    let dir = GameDir::open(ctx, game, true)?
        .ok_or_else(|| Error::new(Code::GamesDir, format!("no game folder for {game}")))?;
    Ok((world, dir))
}

/// Gives a game that runs per sandbox one prefix for every sandbox: the
/// own prefix of `opts.from` (default: the newest) is moved, or copied
/// across file systems, to S; every other sandbox's own prefix stays where
/// it is as a not chosen backup; the vaults merge into the shared one; the
/// Proton pin is set. umu-run's default folder is never a source of a new
/// change: a game of 0.10 that ran there names it in `env` and is refused
/// (a change of 0.10 that kept it is finished from its journal). With no
/// prefix found the game starts empty, unless a
/// sandbox's folder could not be told apart.
///
/// Refused with no step of the switch run: `NotSwitchable` for another
/// prefix kind or a prefix named in `env`, `NotFound` for an unknown
/// sandbox, `SessionRunning`,
/// `OtherSession`, `NoAnswer`, `SandboxSteamOpen` (the global guard),
/// `LockBusy` while a game runs on S, `PairOutsidePrefix`, `SaveConflict`,
/// `SavePending`, `DesktopUsesPrefix`, `MoveUnfinished` while another
/// change of the game stopped half way. A to_shared that stopped half way
/// is finished.
///
/// `carry` runs under the guard, before the survey of the sandboxes'
/// prefixes (a `Carry` that returns no lines runs none); refused also with
/// `carry`'s error.
/// `DesktopUsesPrefix` and a `from` that holds no prefix are refused after
/// it: what `carry` moved stays moved.
pub fn to_shared_with(
    ctx: &Ctx,
    game: &GameId,
    opts: &ToShared,
    carry: Carry,
    progress: &dyn Progress,
) -> Result<Switched> {
    let global = guard::global(ctx)?;
    to_shared_under(ctx, &global, game, opts, carry, progress)
}

fn to_shared_under(
    ctx: &Ctx,
    global: &GlobalGuard,
    game: &GameId,
    opts: &ToShared,
    carry: Carry,
    progress: &dyn Progress,
) -> Result<Switched> {
    let (world, dir) = open(ctx, game)?;
    let g = world.game(game)?;
    if let Some(j) = started(ctx, &dir, g, JournalOp::ToShared)? {
        return resume(ctx, global, &world, g, &dir, j, progress);
    }
    switchable(g, PrefixMode::Parallel)?;
    env_free(g)?;
    let from = opts.from.as_ref().map(|s| s.to_string());
    if let Some(f) = &from
        && world.place(f).is_none()
    {
        return Err(refused(Code::NotFound, format!("no sandbox {f}")));
    }
    let s_path = world.s(game);
    let _held = guard::for_switch(ctx, global, &world, std::slice::from_ref(&s_path))?;
    // A list that does not read refuses before anything is begun: the
    // backups step would fail on it after the move, half way.
    backups::read(&dir)?;
    pairs_inside(g)?;
    vaults_settled(&world, g)?;
    let carried = carry(&world.cfg, g)?;
    let sv = survey(ctx, &world, g, from.as_deref())?;
    let mut users = sv.sources.clone();
    users.push(s_path.clone());
    no_users(ctx, &users)?;
    let chosen = match &from {
        Some(f) => {
            if !sv.prefixes.iter().any(|(n, _, _)| n == f) {
                return Err(refused(
                    Code::NotFound,
                    format!("{f} holds no prefix of {}", g.name),
                ));
            }
            Some(f.clone())
        }
        None => sv
            .prefixes
            .iter()
            .fold(None::<&(String, PathBuf, u128)>, |best, p| match best {
                Some(b) if b.2 >= p.2 => Some(b),
                _ => Some(p),
            })
            .map(|p| p.0.clone()),
    };
    if chosen.is_none()
        && let Some(why) = sv.unread.first()
    {
        return Err(refused(
            Code::PrefixChangeFailed,
            format!(
                "{why}; no other sandbox holds a prefix of {}, it would start empty",
                g.name
            ),
        ));
    }
    let stamp = super::stamp(ctx);
    let (replaced, vault_replaced) = replaced_names(&world, &dir, game, &stamp);
    let mut j = base_journal(ctx, g, JournalOp::ToShared, stamp);
    let (src, method) = match &chosen {
        Some(c) => {
            let src = sv
                .prefixes
                .iter()
                .find(|(n, _, _)| n == c)
                .map(|p| p.1.clone())
                .unwrap_or_default();
            let same = same_device(&world, &src, &dir);
            (
                src.to_string_lossy().into_owned(),
                if same {
                    MoveMethod::Rename
                } else {
                    MoveMethod::Copy
                },
            )
        }
        None => (String::new(), MoveMethod::Empty),
    };
    j.sandbox = Some(chosen.clone().unwrap_or_default());
    j.source = Some(src.clone());
    j.method = Some(method);
    j.replaced = Some(replaced);
    j.vault_replaced = Some(vault_replaced);
    j.others = Some(ordered(
        sv.prefixes
            .iter()
            .filter(|(n, _, _)| Some(n) != chosen.as_ref())
            .map(|(n, p, _)| (n.clone(), p.to_string_lossy().into_owned())),
    ));
    j.kept = Some(Ordered(Vec::new()));
    j.kept_why = Some(Ordered(Vec::new()));
    j.vaults = Some(ordered(sv.vaults.clone()));
    j.roots = Some(ordered(sv.roots.clone()));
    j.new_root = Some(world.new_root(game));
    let sandboxes: Vec<String> = sv.vaults.iter().map(|(n, _)| n.clone()).collect();
    let pin_from = chosen.clone().or_else(|| sandboxes.first().cloned());
    j.pin = Some(pin_of(ctx, &world, g, pin_from.as_deref())?);
    j.count = Some(sv.prefixes.len() as u64);
    let mut notes = carried;
    notes.extend(sv.notes);
    if j.pin.as_deref() == Some("")
        && pin::wants_pin(g.proton_drift_ok, g.kind, g.env.contains_key("PROTONPATH"))
    {
        notes.push(pin::UNPINNED_UMU.to_owned());
    }
    journal::begin(&dir, g, &j)?;
    super::say(
        progress,
        game,
        &match &chosen {
            Some(c) => format!("one prefix from {c} ({src})"),
            None => "one prefix, it starts empty".to_owned(),
        },
    );
    finish(
        &Steps {
            ctx,
            world: &world,
            game: g,
            dir: &dir,
            progress,
        },
        j,
        false,
        notes,
    )
}

/// `rename(2)` from `src` to the game folder will not fail with EXDEV.
fn same_device(world: &World, src: &Path, dir: &GameDir) -> bool {
    let Some(place) = world.places.iter().find(|p| src.starts_with(&p.home)) else {
        return false;
    };
    let Some(rest) = src.parent().and_then(|p| p.strip_prefix(&place.home).ok()) else {
        return false;
    };
    let parts: Vec<&OsStr> = rest.iter().collect();
    match (
        Folder::open_beneath(&place.home, &parts, false).and_then(|f| f.device()),
        dir.folder().device(),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Gives each sandbox its own prefix of a shared game again; with save
/// pairs `save_sync` becomes `opts.keep_sync`. S and SV stay as they are:
/// the template a seed copies into a sandbox without a prefix. A backup
/// listed where a sandbox runs its own prefix from now on is renamed
/// beside it to `<name>.backup-T` and stays listed there; one whose folder
/// is gone is dropped from the list. Already per sandbox: nothing.
///
/// Refused: `NotSwitchable` for another prefix kind, the global guard's
/// codes, `LockBusy` while a game runs on S, `MoveUnfinished`.
///
/// `carry` runs under the guard, before the backups at the sandboxes' own
/// prefixes are looked for (a `Carry` that returns no lines runs none);
/// refused also with `carry`'s error. Not run for a game that is per sandbox already.
pub fn to_parallel_with(
    ctx: &Ctx,
    game: &GameId,
    opts: &ToParallel,
    carry: Carry,
    progress: &dyn Progress,
) -> Result<Switched> {
    let global = guard::global(ctx)?;
    to_parallel_under(ctx, &global, game, opts, carry, progress)
}

fn to_parallel_under(
    ctx: &Ctx,
    global: &GlobalGuard,
    game: &GameId,
    opts: &ToParallel,
    carry: Carry,
    progress: &dyn Progress,
) -> Result<Switched> {
    let (world, dir) = open(ctx, game)?;
    let g = world.game(game)?;
    if let Some(j) = started(ctx, &dir, g, JournalOp::ToParallel)? {
        return resume(ctx, global, &world, g, &dir, j, progress);
    }
    if g.prefix().mode() == PrefixMode::Parallel {
        return Ok(Switched {
            game: game.clone(),
            op: JournalOp::ToParallel,
            resumed: false,
            moved: None,
            backups: Vec::new(),
            notes: Vec::new(),
            waiting: None,
        });
    }
    switchable(g, PrefixMode::Shared)?;
    let s_path = world.s(game);
    let _held = guard::for_switch(ctx, global, &world, std::slice::from_ref(&s_path))?;
    let carried = carry(&world.cfg, g)?;
    let stamp = super::stamp(ctx);
    let listed = backups::read(&dir)?;
    let mut aside = Vec::new();
    for place in &world.places {
        if let Some(p) = world.p(&place.home, g) {
            let text = p.to_string_lossy().into_owned();
            // Resolved, as `set_aside` compares: a list that spells the
            // HOME another way (a root respelled) still names P(n), and
            // missed, the sandbox would run the listed backup as its own.
            let real = crate::fsx::canonicalize_lax(&p);
            if listed
                .iter()
                .any(|e| crate::fsx::canonicalize_lax(Path::new(&e.path)) == real)
            {
                aside.push((
                    text,
                    super::folders::aside_of(&p, &stamp)
                        .to_string_lossy()
                        .into_owned(),
                ));
            }
        }
    }
    let mut j = base_journal(ctx, g, JournalOp::ToParallel, stamp);
    j.aside = Some(ordered(aside));
    j.save_sync = Some(if g.saves.is_empty() {
        None
    } else {
        Some(opts.keep_sync)
    });
    journal::begin(&dir, g, &j)?;
    super::say(progress, game, "to a prefix per sandbox");
    finish(
        &Steps {
            ctx,
            world: &world,
            game: g,
            dir: &dir,
            progress,
        },
        j,
        false,
        carried,
    )
}

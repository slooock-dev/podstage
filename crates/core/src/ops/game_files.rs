//! Artwork, MO2 starts and own copies for the CLI and the service: one
//! function per route of the contract (host listings are [`super::fs`]).
//! Each reads the config once and looks the game up through the game
//! model: the global list for artwork, the games the named sandbox shows
//! for the rest. The rules live in `games::{art, mo2, own}`.

use std::path::{Path, PathBuf};

use podstage_proto::api::{
    ArtQuery, ArtStored, Empty, Mo2Choices, Mo2Query, Mo2Starts, OwnAdd, OwnFile, OwnLine, OwnPath,
    OwnText, OwnWrite,
};
use podstage_proto::{Code, GameId, Sid};
use serde_json::Value;

use crate::config::{self, Config, RawGame, trim_space};
use crate::error::{Error, Result};
use crate::fsx::{self, Place};
use crate::games::art::{self, Served};
use crate::games::mo2;
use crate::games::model::{self, Game, Roots};
use crate::games::own::{self, Fence, Scope};
use crate::run::{Caller, Ctx};
use crate::sources;

use super::fs as host_fs;

/// The picture `art[slot]` of game `game` (the global list) names, by the
/// rules of a device's listing whoever asks ([`art::serve`]). `NotFound`
/// for an unknown game and for every picture that is not served,
/// `Invalid` for an unknown slot.
pub fn art(
    ctx: &Ctx,
    _caller: Caller,
    game: &GameId,
    slot: &str,
    _req: ArtQuery,
) -> Result<Served> {
    let cfg = config::load(ctx)?;
    let entry = global(&cfg, game)?;
    let reach = host_fs::listing_reach(ctx, &cfg);
    art::serve(ctx, &entry.art, slot, &|p, at| {
        reach.allows_at(p, at).is_ok()
    })
}

/// Stages `data` as game `game`'s picture for `slot` ([`art::stage`]); the
/// answer's `path` goes into the editor's `art[slot]`. `NotFound` for an
/// unknown game. An artwork folder a link takes elsewhere is `Internal`:
/// no caller can change it, and the route has no `Forbidden`.
pub fn art_store(
    ctx: &Ctx,
    _caller: Caller,
    game: &GameId,
    slot: &str,
    data: &[u8],
) -> Result<ArtStored> {
    let cfg = config::load(ctx)?;
    global(&cfg, game)?;
    let path = art::stage(ctx, game, slot, data).map_err(internal_forbidden)?;
    Ok(ArtStored {
        path: path.to_string_lossy().into_owned(),
    })
}

/// Deletes game `game`'s staged uploads ([`art::discard`]): the editor
/// closed without a save. `NotFound` for an unknown game; refusals as
/// [`art_store`].
pub fn art_discard(ctx: &Ctx, _caller: Caller, game: &GameId, _req: Empty) -> Result<Empty> {
    let cfg = config::load(ctx)?;
    global(&cfg, game)?;
    art::discard(ctx, game).map_err(internal_forbidden)?;
    Ok(Empty {})
}

/// MO2's start choices for start file `req.target` as the editor holds it
/// (saved or typed) in sandbox `sid`: the ini's titles and the direct start
/// in `req.args` ("" the MO2 window) when the target is `ModOrganizer.exe`
/// with its ini ([`mo2::read`]), `mo2` None otherwise. A target a game of
/// the sandbox names (by text, `..` folded) is judged by the own-file
/// fence alone: the sandbox HOMEs and this program's folders except the
/// shared prefixes. Any other target must pass [`host_fs::Reach::check`]
/// for the caller first (a device: inside the browse roots) and that rule
/// joins the judge. The ini's paths are walked with the same judge.
/// `Invalid` for a control character in `target` or `args`, `Forbidden`
/// for a target the judge refuses (a device gets the one text of
/// [`host_fs`]), `NotFound` for an unknown sandbox.
pub fn mo2_starts(ctx: &Ctx, caller: Caller, sid: &Sid, req: Mo2Query) -> Result<Mo2Starts> {
    let args = req.args.as_deref().unwrap_or("");
    for (key, value) in [("target", req.target.as_str()), ("args", args)] {
        if value.chars().any(char::is_control) {
            return Err(config::field(key, "must be a string"));
        }
    }
    let cfg = config::load(ctx)?;
    let roots = Roots::resolve(&ctx.paths);
    let games = model::shown(&cfg, &roots, sid)?;
    let none = Mo2Starts { mo2: None };
    let Ok(target) = roots.expand(trim_space(&req.target)) else {
        return Ok(none);
    };
    let target = PathBuf::from(target);
    let named = target
        .file_name()
        .is_some_and(|n| n.to_string_lossy().to_lowercase() == "modorganizer.exe");
    if !target.is_absolute() || !named {
        return Ok(none);
    }
    let folded = fsx::fold(&target);
    let saved = games
        .iter()
        .any(|g| g.target.starts_with('/') && fsx::fold(Path::new(&g.target)) == folded);
    let reach = (!saved).then(|| host_fs::reach_with(ctx, &cfg, &caller));
    if let Some(reach) = &reach {
        reach.check(ctx, &req.target, "target")?;
    }
    let fence = Fence::new(&ctx.paths, &cfg, &ctx.paths.games_dir());
    let allows = |p: &Path, place: Place| {
        fence.judge(p, place).is_none()
            && reach.as_ref().is_none_or(|r| r.allows_at(p, place).is_ok())
    };
    let info = mo2::read(&target, &allows).map_err(|e| match &reach {
        Some(reach) if e.code == Code::Forbidden => reach.refusal(&e.detail),
        _ => e,
    })?;
    Ok(Mo2Starts {
        mo2: info.map(|info| Mo2Choices {
            titles: info.titles,
            start: mo2::start_of(args),
        }),
    })
}

/// The own-file line *Add file* adds for `req.path` to the editor's entry
/// in sandbox `sid` ([`own::add`]): the stored game `req.original_id` (one
/// the sandbox shows; None a new game) with the fields of `req.game`
/// ([`model::merged`]). Writes nothing. Only the shape of what it reads is
/// judged: the entry's `mounts` and `own_files` by their rules
/// (`RawGame::list_problems`), the rest resolved without the load rules
/// ([`Game::sketch`]), which are the save's: a blank name or start file is
/// no refusal. A device's path must lie inside the browse roots first
/// ([`host_fs::Reach::check`]); that refusal is the field `path`.
/// `Invalid` with fields `game.<key>` for a list entry of the wrong shape
/// or a slot that does not exist, `NotFound` for an unknown sandbox or a
/// stored game the sandbox does not show.
pub fn own_add(ctx: &Ctx, caller: Caller, sid: &Sid, req: OwnAdd) -> Result<OwnLine> {
    let cfg = config::load(ctx)?;
    let scope = Scope::new(ctx, &cfg, sid)?;
    let roots = Roots::resolve(&ctx.paths);
    let base = match &req.original_id {
        Some(id) => {
            let shown = model::shown(&cfg, &roots, sid)?;
            let stored = cfg
                .games
                .iter()
                .find(|g| g.id.as_str() == id && shown.iter().any(|s| s.id == g.id));
            Some(stored.ok_or_else(not_shown)?)
        }
        None => None,
    };
    let raw = model::merged(&cfg, base, &req.game)?;
    let mut bad = config::Problems::default();
    for (key, why) in raw.list_problems() {
        bad.add(format!("game.{key}"), why);
    }
    bad.into_result()?;
    let entry = Game::sketch(&raw, &roots).map_err(|e| below("game", e))?;
    if matches!(caller, Caller::Device(_)) {
        host_fs::reach_with(ctx, &cfg, &caller)
            .check(ctx, &req.path, "path")
            .map_err(|e| match e.code {
                Code::Forbidden => config::field("path", e.detail),
                _ => e,
            })?;
    }
    let added = own::add(ctx, &scope, &entry, &req.path)?;
    Ok(OwnLine {
        line: added.line,
        host: added.host.to_string_lossy().into_owned(),
    })
}

/// The text of own file `req.path` of game `game` in sandbox `sid`
/// ([`own::read`]). `NotFound` for an unknown sandbox, a game it does not
/// show or a file the game does not list.
pub fn own_read(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    game: &GameId,
    req: OwnPath,
) -> Result<OwnText> {
    let cfg = config::load(ctx)?;
    let (scope, game) = shown_game(ctx, &cfg, sid, game)?;
    let read = own::read(ctx, &scope, &game, &req.path)?;
    Ok(OwnText {
        path: sources::home_relative(&Roots::resolve(&ctx.paths), &read.host),
        host: read.host.to_string_lossy().into_owned(),
        text: read.text,
        size: read.size,
        source: read.source,
        max: own::TEXT_MAX,
        newline: read.newline.to_owned(),
    })
}

/// Writes `req.text` as the sandbox's copy of own file `req.path`
/// ([`own::write`]); `newline` absent or "" writes the text as sent. The
/// file's state after the write. Refusals as [`own_read`].
pub fn own_write(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    game: &GameId,
    req: OwnWrite,
) -> Result<OwnFile> {
    let cfg = config::load(ctx)?;
    let (scope, game) = shown_game(ctx, &cfg, sid, game)?;
    let newline = req.newline.as_deref().filter(|n| !n.is_empty());
    own::write(ctx, &scope, &game, &req.path, &req.text, newline)?;
    own_file(ctx, &scope, &game, own::listed(ctx, &game, &req.path)?)
}

/// Copies the host file of own file `req.path` over the sandbox's copy
/// ([`own::reset`]); the file's state after it. Refusals as [`own_read`].
pub fn own_reset(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    game: &GameId,
    req: OwnPath,
) -> Result<OwnFile> {
    let cfg = config::load(ctx)?;
    let (scope, game) = shown_game(ctx, &cfg, sid, game)?;
    let host = own::listed(ctx, &game, &req.path)?;
    own::reset(ctx, &scope, &game, &host)?;
    own_file(ctx, &scope, &game, host)
}

/// The own files of `game` as sandbox `sid` holds them, with the problem
/// of one that cannot be copied. Reads only; a game hidden in the sandbox
/// is listed too.
pub fn own_list(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    game: &GameId,
) -> Result<Vec<own::OwnState>> {
    let cfg = config::load(ctx)?;
    let scope = Scope::new(ctx, &cfg, sid)?;
    let game = model::all(&cfg, &Roots::resolve(&ctx.paths))?
        .into_iter()
        .find(|g| &g.id == game)
        .ok_or_else(|| Error::new(Code::NotFound, "no such game"))?;
    Ok(own::state(ctx, &scope, &game))
}

/// The sandbox's copy of own file `req.path`, made from the desktop file
/// when it is missing; an existing copy holds the sandbox's settings and
/// is never refreshed here. For front ends that open the copy. Refused,
/// as [`own_reset`], for a game the sandbox does not show.
pub fn own_path(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    game: &GameId,
    req: OwnPath,
) -> Result<OwnFile> {
    let cfg = config::load(ctx)?;
    let (scope, game) = shown_game(ctx, &cfg, sid, game)?;
    let host = own::listed(ctx, &game, &req.path)?;
    own::ensure_copy(ctx, &scope, &game, &host)?;
    own_file(ctx, &scope, &game, host)
}

/// The entry `game` of the global list; `NotFound` without one.
fn global<'a>(cfg: &'a Config, game: &GameId) -> Result<&'a RawGame> {
    cfg.games
        .iter()
        .find(|g| &g.id == game)
        .ok_or_else(|| Error::new(Code::NotFound, "no such game"))
}

/// The scope of sandbox `sid` and its game `game`, parsed.
fn shown_game(ctx: &Ctx, cfg: &Config, sid: &Sid, game: &GameId) -> Result<(Scope, Game)> {
    let scope = Scope::new(ctx, cfg, sid)?;
    let game = model::shown(cfg, &Roots::resolve(&ctx.paths), sid)?
        .into_iter()
        .find(|g| &g.id == game)
        .ok_or_else(not_shown)?;
    Ok((scope, game))
}

fn not_shown() -> Error {
    Error::new(Code::NotFound, "the sandbox shows no such game")
}

/// Own file `host` of `game` as the editor lists it ([`own::state`]).
fn own_file(ctx: &Ctx, scope: &Scope, game: &Game, host: PathBuf) -> Result<OwnFile> {
    let mut probe = game.clone();
    probe.own_files = vec![host];
    let state = own::state(ctx, scope, &probe)
        .into_iter()
        .next()
        .ok_or_else(|| Error::new(Code::Internal, "an own file without a state"))?;
    Ok(OwnFile {
        path: sources::home_relative(&Roots::resolve(&ctx.paths), &state.host),
        host: state.host.to_string_lossy().into_owned(),
        copy: state.copy.to_string_lossy().into_owned(),
        copied: state.copied,
        desktop_missing: state.desktop_missing,
        not_regular: state.not_regular,
        live: state.live(),
    })
}

/// `e` with each of its fields keyed below `prefix` (`game.name`); an
/// `Invalid` without fields (a home that is needed and not known) as the
/// field `prefix`, the shape the contract gives `invalid`.
fn below(prefix: &str, e: Error) -> Error {
    let fields = match e.extra.get("fields") {
        Some(Value::Object(fields)) => fields,
        _ if e.code == Code::Invalid => return config::field(prefix, e.detail),
        _ => return e,
    };
    let mut bad = config::Problems::default();
    for (key, why) in fields {
        bad.add(format!("{prefix}.{key}"), why.as_str().unwrap_or_default());
    }
    bad.into_result().err().unwrap_or(e)
}

/// `Forbidden` of the artwork folder as `Internal`, every other refusal as
/// it came.
fn internal_forbidden(e: Error) -> Error {
    if e.code == Code::Forbidden {
        Error::new(Code::Internal, e.detail)
    } else {
        e
    }
}

//! The game list for the CLI and the service: the list and one game, add
//! and save, where a game shows, remove, the data removed games left, the
//! probes the list leaves out, the switch between one prefix and one per
//! sandbox, the detach from the desktop's prefix and its backups, the rows
//! of a source, the batch add and the update from a source. Every write
//! is one `config::update` (a fresh read under the config lock): edits are
//! allowed while games run and apply at the next start (R-GAM-25); only
//! the switch, the detach and a delete with its prefix look at what runs.
//! The rules live in `config`, `games` and `prefix`.
//!
//! A write asks before it changes more than the request names (R-GAM-26):
//! `confirm_needed` with the open codes, after every refusal of the
//! request and before anything is written.

mod backups;
mod batch;
mod kept;
mod sources;
mod switch;
mod view;
mod write;

use podstage_proto::api::{
    Confirm, Game, GameDelete, GameDeleted, GameList, GameMembership, GameNew, GamePatch,
    GameSaved, GameStatus, LeftoverList, MembershipSaved,
};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{self, Config, RawGame};
use crate::error::{Error, Result};
use crate::games::places::KeptLibraries;
use crate::games::{carry, own};
use crate::prefix;
use crate::run::{Caller, Ctx, Silent};
use crate::session::way;

use sources::linked;
use write::Origin;

pub use backups::{backups, delete_backup};
pub use batch::{ADDING, batch_add, check_batch};
pub use sources::{check_source_rows, check_update_from_source, source_rows, update_from_source};
pub use switch::{KEEP_SYNC_QUESTION, check_detach, check_set_prefix, detach, set_prefix};

/// The id an add derives for `name`: past every listed id and every id with
/// kept data.
pub fn free_id(ctx: &Ctx, cfg: &Config, name: &str) -> Result<GameId> {
    let taken = cfg
        .games
        .iter()
        .map(|g| g.id.to_string())
        .chain(kept::ids(ctx)?.iter().map(ToString::to_string))
        .collect();
    Ok(crate::games::model::slug(name, &taken))
}

/// The global list in its order, each game with its view per sandbox
/// (`appears_in`). Reads no prefix lock and no vault: those are
/// [`status`]'s (design 6.13).
pub fn list(ctx: &Ctx, _caller: Caller) -> Result<GameList> {
    let cfg = config::load(ctx)?;
    let view = view::View::new(ctx, &cfg)?;
    Ok(GameList {
        games: cfg.games.iter().map(|g| view.item(ctx, g)).collect(),
    })
}

/// Game `game` as [`list`] shows it; `NotFound` without one.
pub fn get(ctx: &Ctx, _caller: Caller, game: &GameId) -> Result<Game> {
    let cfg = config::load(ctx)?;
    let raw = global(&cfg, game)?;
    Ok(view::View::new(ctx, &cfg)?.item(ctx, raw))
}

/// Adds a game to the global list (F-GAC-02). Its id is `req.id`, or
/// derived from the name past every id of the list and every id with kept
/// data ([`leftover`]); an explicit id with kept data is `IdHasData` unless
/// `req.adopt_data` takes that data over. Shown in `req.appears_in`
/// (default every sandbox); source `manual` when none is named; the folders
/// behind the links its start needs join its mounts ([`linked`]), as on a
/// save that changes the start file; a new shared Proton or umu game without
/// a tool is pinned. Otherwise as [`save`].
pub fn add(ctx: &Ctx, caller: Caller, req: GameNew) -> Result<GameSaved> {
    add_with(ctx, caller, req, Origin::REQUEST)
}

/// [`add`] of an entry that came about as `origin` says (a batch row).
fn add_with(ctx: &Ctx, caller: Caller, mut req: GameNew, origin: Origin) -> Result<GameSaved> {
    let confirm = confirm_codes(req.confirm.as_deref().unwrap_or_default())?;
    if !origin.host_made {
        let mounts = req.mounts.as_deref().unwrap_or_default();
        if let Some(all) = linked::typed(ctx, &caller, &req.target, mounts) {
            req.mounts = Some(all);
        }
    }
    let patch = write::patch_of(&req);
    write::text_problems(&patch).into_result()?;
    if req.adopt_data && req.id.is_none() {
        return Err(config::field("adopt_data", "goes with an explicit id"));
    }
    let w = write::Write {
        base: None,
        patch: &patch,
        id: req.id.as_deref(),
        adopt: req.adopt_data,
        appears: req.appears_in.as_deref(),
        confirm: &confirm,
        origin,
    };
    w.run(ctx, &caller)
}

/// Changes the fields `req` names on game `game` (F-GAC-03); the rest keeps
/// its value. `appears_in` shows it there and hides it everywhere else;
/// `mo2_start` swaps the MO2 direct start in the arguments; an `art` value
/// naming the game's staged upload is stored under its content name; own
/// copies of own files the save drops are deleted in every sandbox after
/// the write. A save never moves a prefix: parallel to shared and back is
/// [`set_prefix`].
///
/// Refused, nothing written: `Invalid` with `fields` for a value the rules
/// refuse (keys below the entry, `name`, `mounts[0]`), `MoveUnfinished` for
/// a change of the prefix while a switch of it stopped half way,
/// `confirm_needed` for `new_shortcut_id` (the shortcut appid changes) and
/// `library_rw` (extra `sandboxes`: the overlay sandboxes that would run a
/// take-over on Steam's own Proton; confirmed, they switch), `NotFound`.
/// A device's new host paths must lie inside the game folders: a folder
/// the session mounts outside them is `LocalOnly`, an own file or a
/// picture outside them a field problem. A per-sandbox problem never
/// refuses the write; it comes back as `appears_in[].left_out`.
pub fn save(ctx: &Ctx, caller: Caller, game: &GameId, req: GamePatch) -> Result<GameSaved> {
    save_with(ctx, caller, game, req, Origin::REQUEST)
}

/// [`save`] of a patch that came about as `origin` says (a source's
/// fields, a save folder a batch found).
fn save_with(
    ctx: &Ctx,
    caller: Caller,
    game: &GameId,
    mut req: GamePatch,
    origin: Origin,
) -> Result<GameSaved> {
    let confirm = confirm_codes(req.confirm.as_deref().unwrap_or_default())?;
    if !origin.host_made
        && let Some(target) = &req.target
    {
        let cfg = config::load(ctx)?;
        let stored = global(&cfg, game)?;
        let mounts = req.mounts.as_ref().unwrap_or(&stored.mounts);
        if *target != stored.target
            && let Some(all) = linked::typed(ctx, &caller, target, mounts)
        {
            req.mounts = Some(all);
        }
    }
    write::text_problems(&req).into_result()?;
    let w = write::Write {
        base: Some(game),
        patch: &req,
        id: None,
        adopt: false,
        appears: req.appears_in.as_deref(),
        confirm: &confirm,
        origin,
    };
    w.run(ctx, &caller)
}

/// Shows or hides game `game` in sandbox `sid` and makes it the sandbox's
/// autostart game or not; an absent field leaves its value (F-GAC-04).
/// Hiding clears the sandbox's autostart of the game; a hidden game cannot
/// autostart (`Invalid`, field `autostart`); hiding it in the last sandbox
/// that shows it is `LastSandbox` (a game shown nowhere is one to remove);
/// another autostart game asks `autostart_moves` (extra
/// `autostart_from_name`). `autostart_from` is the game that no longer
/// starts with the session. `NotFound` for an unknown sandbox or game.
pub fn set_membership(
    ctx: &Ctx,
    caller: Caller,
    sid: &Sid,
    game: &GameId,
    req: GameMembership,
) -> Result<MembershipSaved> {
    let confirm = confirm_codes(req.confirm.as_deref().unwrap_or_default())?;
    let from = config::update(ctx, |cfg| membership(cfg, sid, game, &req, &confirm))?;
    Ok(MembershipSaved {
        game: get(ctx, caller, game)?,
        autostart_from: from,
    })
}

fn membership(
    cfg: &mut Config,
    sid: &Sid,
    game: &GameId,
    req: &GameMembership,
    confirm: &[Confirm],
) -> Result<String> {
    let name = global(cfg, game)?.name.clone();
    let names: Vec<(GameId, String)> = cfg
        .games
        .iter()
        .map(|g| (g.id.clone(), g.name.clone()))
        .collect();
    let showing: Vec<Sid> = cfg
        .sandboxes
        .iter()
        .filter(|s| s.shows(game))
        .map(|s| s.name.clone())
        .collect();
    let sc = cfg
        .sandboxes
        .iter_mut()
        .find(|s| &s.name == sid)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no sandbox {sid}")))?;
    if req.shown == Some(false) && showing == [sid.clone()] {
        return Err(Error::new(
            Code::LastSandbox,
            format!("{name} appears only in {sid}; remove it instead"),
        ));
    }
    if let Some(shown) = req.shown {
        write::show(sc, game, shown);
    }
    let mut from = String::new();
    match req.autostart {
        Some(true) => {
            if !sc.shows(game) {
                return Err(config::field(
                    "autostart",
                    format!("{name} is hidden in {sid}"),
                ));
            }
            let other = sc
                .autostart_game
                .as_ref()
                .filter(|o| *o != game)
                .and_then(|o| names.iter().find(|(id, _)| id == o));
            if let Some((other, other_name)) = other {
                if !confirm.contains(&Confirm::AutostartMoves) {
                    return Err(write::question(&[Confirm::AutostartMoves], other_name, &[]));
                }
                from = other.to_string();
            }
            sc.autostart_game = Some(game.clone());
            sc.autostart_app = None;
        }
        Some(false) if sc.autostart_game.as_ref() == Some(game) => sc.autostart_game = None,
        _ => {}
    }
    Ok(from)
}

/// Removes game `game` (F-GAC-05, R-GAM-22): the entry and every sandbox's
/// reference to it are written first; then its appid record in every
/// sandbox, its staged uploads, its stored pictures no other entry names
/// and its own copies in every sandbox go. A failure there is logged or
/// reported (`own_errors`); the entry is gone either way. Per-sandbox
/// vaults, `backups.json` and the backups it lists stay.
///
/// `req.delete_prefix` also deletes the shared prefix and the shared vault,
/// under the global lock and the prefix lock held across the write: refused
/// before anything is written with `SessionRunning`, `OtherSession`,
/// `NoAnswer`, `LockBusy` or `MoveUnfinished`; a removal that fails after
/// the write is `prefix_error`. `NotFound` for an unknown game.
pub fn delete(ctx: &Ctx, _caller: Caller, game: &GameId, req: GameDelete) -> Result<GameDeleted> {
    let write = || remove(ctx, game);
    let (removed, prefix_deleted, prefix_error) = if req.delete_prefix {
        let (removed, gone) = way::aside(ctx, &Silent, || prefix::delete_after(ctx, game, write))?;
        match gone {
            Ok(d) => (removed, d.prefix || d.vault, String::new()),
            Err(e) => (removed, false, e.detail),
        }
    } else {
        (write()?, false, String::new())
    };
    Ok(GameDeleted {
        id: game.clone(),
        sandbox_count: removed.count,
        own_errors: removed.own_errors,
        prefix_deleted,
        prefix_error,
    })
}

/// What [`remove`] did.
struct Removed {
    count: u32,
    own_errors: Vec<String>,
}

/// The config write of a delete, then the cleanup in R-GAM-22's order.
/// Fails only when the write fails, which leaves everything as it was.
fn remove(ctx: &Ctx, game: &GameId) -> Result<Removed> {
    let (count, sandboxes, before, games) = config::update(ctx, |cfg| {
        let raw = global(cfg, game)?.clone();
        let count = cfg.sandboxes.iter().filter(|s| s.shows(game)).count();
        cfg.games.retain(|g| &g.id != game);
        for sc in &mut cfg.sandboxes {
            sc.hidden_games.retain(|g| g != game);
            if sc.autostart_game.as_ref() == Some(game) {
                sc.autostart_game = None;
            }
        }
        let sandboxes: Vec<Sid> = cfg.sandboxes.iter().map(|s| s.name.clone()).collect();
        Ok((count, sandboxes, raw.art, cfg.games.clone()))
    })?;
    carry::forget(ctx, game);
    write::sweep_art(ctx, game, &[before], &games);
    let mut own_errors = Vec::new();
    for sid in &sandboxes {
        if let Err(e) = own::drop_all(ctx, sid, game) {
            own_errors.push(format!("{sid}: {}", e.detail));
        }
    }
    Ok(Removed {
        count: u32::try_from(count).unwrap_or(u32::MAX),
        own_errors,
    })
}

/// The ids with kept data and no game: a folder under `games/` or a vault
/// under `saves/`, with the shared prefix's bytes, the vaults, their
/// snapshots, own copies and listed backups. A game added under such an id
/// takes the data over only by `adopt_data`.
pub fn leftover(ctx: &Ctx, _caller: Caller) -> Result<LeftoverList> {
    let cfg = config::load(ctx)?;
    Ok(LeftoverList {
        games: kept::leftover(ctx, &cfg)?,
    })
}

/// The probes [`list`] leaves out, for game `game`: who holds the lock of
/// its prefix outside the sandboxes, a marked Proton change, the number of
/// listed backups and, for a game with save pairs, the status of each vault
/// (one without a sandbox for a shared vault). `NotFound` for an unknown
/// game; a vault or a backup list that does not read is its error, never
/// "nothing there".
pub fn status(ctx: &Ctx, caller: Caller, game: &GameId) -> Result<GameStatus> {
    status_with(ctx, caller, game, &KeptLibraries::for_call())
}

/// [`status`] with the host libraries read through `libs`: the service
/// keeps them between the reads its pages poll, the CLI's list shares
/// one scan among its games.
pub fn status_with(
    ctx: &Ctx,
    _caller: Caller,
    game: &GameId,
    libs: &KeptLibraries,
) -> Result<GameStatus> {
    let cfg = config::load(ctx)?;
    global(&cfg, game)?;
    kept::status(ctx, &cfg, game, libs)
}

/// Dismisses the marked Proton change of game `game` (F-GAC-06): the same
/// change is not marked again, the next other one is. `Busy` while a start
/// holds the game folder, `NotFound` for an unknown game.
pub fn clear_proton_change(ctx: &Ctx, _caller: Caller, game: &GameId) -> Result<()> {
    global(&config::load(ctx)?, game)?;
    prefix::pin::clear_change(ctx, game)
}

/// `texts` as the codes of a question, for a surface that takes them as
/// text. `Invalid` with the field `confirm` for an unknown code: read past,
/// the write would ask again without saying why (R-GAM-26).
pub fn confirm_codes(texts: &[String]) -> Result<Vec<Confirm>> {
    let mut codes = Vec::new();
    let mut unknown = Vec::new();
    for text in texts {
        match Confirm::ALL.iter().find(|c| c.as_str() == text) {
            Some(code) => codes.push(*code),
            None => unknown.push(text.as_str()),
        }
    }
    if unknown.is_empty() {
        return Ok(codes);
    }
    let known: Vec<&str> = Confirm::ALL.iter().map(|c| c.as_str()).collect();
    let why = format!(
        "unknown code {}: one of {}",
        unknown.join(", "),
        known.join(", ")
    );
    Err(config::field("confirm", &why))
}

/// The entry `game` of the global list; `NotFound` without one.
fn global<'a>(cfg: &'a Config, game: &GameId) -> Result<&'a RawGame> {
    cfg.games
        .iter()
        .find(|g| &g.id == game)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no game {game}")))
}

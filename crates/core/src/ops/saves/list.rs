//! The save sync of every game at once (F-SAV-13), one entry per vault.

use podstage_proto::api::{SaveEntry, SaveList, SaveScope, SaveState, SaveStatus, VaultStatus};
use podstage_proto::{GameId, Sid};

use crate::config::{self, Config};
use crate::error::Result;
use crate::games::model::{self, Game, Roots};
use crate::games::places::{KeptLibraries, Reach};
use crate::prefix::desktop;
use crate::run::{Caller, Ctx};
use crate::saves::{pending, plan, status};

use super::{reach_of, showing};

/// [`list_with`] of one call.
pub fn list(ctx: &Ctx, caller: Caller) -> Result<SaveList> {
    list_with(ctx, caller, &KeptLibraries::for_call())
}

/// The vaults of the games that sync saves: a shared one, or one per sandbox
/// that shows the game, each read as its status reads it ([`status::of`]).
/// The states that need someone come first ([`SaveState`]'s order). No look
/// at the desktop's processes without such a game; when they do not list,
/// the call fails: a list without "locked" would say "synced" of a game
/// whose saves the desktop writes now.
pub fn list_with(ctx: &Ctx, _caller: Caller, libs: &KeptLibraries) -> Result<SaveList> {
    let cfg = config::load(ctx)?;
    let mut games = model::all(&cfg, &Roots::resolve(&ctx.paths))?;
    games.retain(plan::syncs);
    if games.is_empty() {
        return Ok(SaveList::default());
    }
    ctx.procs.pids()?;
    let hits = desktop::hits(ctx, &games.iter().collect::<Vec<_>>());
    let mut saves = Vec::new();
    for game in &games {
        let desktop = hits.iter().any(|h| h.game == game.id);
        for sid in readers(&cfg, game) {
            let make = || reach_of(ctx, &cfg, sid, game, libs);
            let of = status::of(ctx, &cfg, game, sid, &Reach::new(&make));
            let shared = of.scope == SaveScope::Shared;
            saves.push(SaveEntry {
                game: game.id.clone(),
                name: game.name.clone(),
                sandbox: sid.filter(|_| !shared).cloned(),
                state: state(&of, desktop, &|| unsynced(ctx, &cfg, sid, &game.id, shared)),
                last_sync: of.last_sync,
                snapshots: u32::try_from(of.snapshots.len()).unwrap_or(u32::MAX),
            });
        }
    }
    let order = |e: &SaveEntry| SaveState::ALL.iter().position(|s| *s == e.state);
    saves.sort_by(|a, b| {
        (order(a), a.name.to_lowercase(), &a.game, &a.sandbox).cmp(&(
            order(b),
            b.name.to_lowercase(),
            &b.game,
            &b.sandbox,
        ))
    });
    Ok(SaveList { saves })
}

/// The sandboxes `game`'s vaults are read through: the first that shows it
/// for a shared vault (None when none does), else each that shows it.
fn readers<'a>(cfg: &'a Config, game: &'a Game) -> Vec<Option<&'a Sid>> {
    let mut shows = showing(cfg, &game.id);
    match plan::scope(game) {
        SaveScope::Shared => vec![shows.next()],
        SaveScope::Sandbox | SaveScope::Other(_) => shows.map(Some).collect(),
    }
}

/// The first state that applies. A word the vault does not know is a
/// problem, never "synced".
fn state(of: &SaveStatus, desktop: bool, unsynced: &dyn Fn() -> bool) -> SaveState {
    match of.status {
        VaultStatus::Conflict => SaveState::Conflict,
        VaultStatus::Problem | VaultStatus::Other(_) => SaveState::Problem,
        _ if desktop => SaveState::Locked,
        VaultStatus::New => SaveState::Waiting,
        VaultStatus::Synced
            if of.running.is_some()
                || of.pending_resolution.is_some()
                || of.pairs.iter().any(|p| p.status != VaultStatus::Synced)
                || unsynced() =>
        {
            SaveState::Waiting
        }
        VaultStatus::Synced => SaveState::Synced,
    }
}

/// Whether a stop of `sid`'s session (of any sandbox's for a shared vault)
/// left the saves of `game` in the sandbox. A record that does not read may
/// name it.
fn unsynced(ctx: &Ctx, cfg: &Config, sid: Option<&Sid>, game: &GameId, shared: bool) -> bool {
    cfg.sandboxes
        .iter()
        .map(|s| &s.name)
        .filter(|s| shared || Some(*s) == sid)
        .any(|s| {
            pending::read(ctx, s).map_or(true, |record| {
                record.is_some_and(|p| p.games.iter().any(|g| g == game.as_str()))
            })
        })
}

//! The host's part of the interim sync (F-SAV-05, `saves::interim`): it
//! knows what code in a session cannot, whether a game runs on the desktop
//! (R-SAV-17), and asks the session's engine for the vaults where none
//! does.

use std::path::PathBuf;

use podstage_proto::Sid;
use podstage_proto::session_files::paths::SHARED_VAULT;

use crate::config;
use crate::error::Result;
use crate::games::model::{self, Game, Roots};
use crate::prefix::desktop;
use crate::run::Ctx;
use crate::saves::vault::Vault;
use crate::saves::{interim, plan, reconcile};

use super::state;

/// The interim sync of the games of `sid`'s session whose start program
/// returned while a process of them lives on; the engine's log lines, empty
/// when nothing synced. Without such a game no program runs and no config is
/// read. A game a desktop process uses is left out, as at the stop; when the
/// processes do not list, every game is: no list would read as no desktop
/// game.
pub fn sync(ctx: &Ctx, sid: &Sid) -> Result<Vec<String>> {
    let none = Vec::new();
    if *sid == Sid::RUNTIME {
        return Ok(none);
    }
    let Some(record) = state::load(ctx, sid)? else {
        return Ok(none);
    };
    let left: Vec<&String> = record
        .kept
        .iter()
        .filter(|id| {
            let saves = ctx.paths.saves_dir();
            [sid.as_str(), SHARED_VAULT]
                .iter()
                .any(|root| left_behind(saves.join(root).join(id)))
        })
        .collect();
    if left.is_empty() {
        return Ok(none);
    }
    let games = model::all(&config::load(ctx)?, &Roots::resolve(&ctx.paths))?;
    let games: Vec<&Game> = games
        .iter()
        .filter(|g| plan::syncs(g) && left.iter().any(|id| *id == g.id.as_str()))
        .collect();
    ctx.procs.pids()?;
    let hits = desktop::hits(ctx, &games);
    let vaults: Vec<PathBuf> = games
        .into_iter()
        .filter(|g| !hits.iter().any(|h| h.game == g.id))
        .map(|g| plan::vault_dir(&ctx.paths, sid, g))
        .filter(|dir| left_behind(dir.clone()))
        .collect();
    if vaults.is_empty() {
        return Ok(none);
    }
    let Some(container) = state::own_container(ctx, sid, Some(&record))? else {
        return Ok(none);
    };
    reconcile::exec(ctx, &container, interim::argv(&vaults))
}

/// Whether the vault's marker says an interim sync may be due: the runner
/// recorded what it left, and no interim sync of this run broke off. A vault
/// that does not read has no marker to go by; the post and the status say so.
fn left_behind(dir: PathBuf) -> bool {
    Vault::open(&dir)
        .and_then(|vault| vault.state())
        .ok()
        .and_then(|state| state.running)
        .is_some_and(|m| m.failed_at.is_none() && matches!(m.tree, Some(Some(_))))
}

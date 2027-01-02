//! The two locks of the orders for Steam's games: one for whoever works on
//! them, one for a start that goes before that work.

use std::time::Duration;

use super::{FileGuard, Mode, Rank, SESSION_WAIT, acquire, busy, probe, runtime};
use crate::error::Result;
use crate::run::Ctx;

/// The lock of whoever works on the orders for Steam's games,
/// `data_dir/runtime/steam-run.lock`, exclusive: one process changes what is
/// installed and runs Steam for it. Tried only; None while another holds it.
pub fn steam_run(ctx: &Ctx) -> Result<Option<FileGuard>> {
    let path = runtime(ctx).join("steam-run.lock");
    acquire(&path, Mode::Exclusive, Duration::ZERO, Some(Rank::Steam))
}

/// The hold of a start that goes before the work on those orders,
/// `data_dir/runtime/steam-way.lock`, shared: starts do not wait for each
/// other here. While one holds it that work ends and none begins
/// ([`steam_way_asked`]).
pub fn steam_way(ctx: &Ctx) -> Result<FileGuard> {
    let path = runtime(ctx).join("steam-way.lock");
    acquire(&path, Mode::Shared, SESSION_WAIT, Some(Rank::Steam))?.ok_or_else(|| {
        busy(
            "steam-way",
            "the orders for Steam's games are in the way".into(),
        )
    })
}

/// True while a start holds [`steam_way`], and when that is not known.
pub fn steam_way_asked(ctx: &Ctx) -> bool {
    probe(&runtime(ctx).join("steam-way.lock"), Mode::Exclusive)
}

/// True while somebody holds [`steam_run`], and when that is not known.
pub fn steam_run_busy(ctx: &Ctx) -> bool {
    probe(&runtime(ctx).join("steam-run.lock"), Mode::Shared)
}

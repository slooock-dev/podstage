//! The game-end watcher of a session (F-SAV-05, R-SAV-15): every 5 s a
//! [`reconcile::pass`] over the bound vault roots, so a game whose runner
//! died still gets its post, exactly once.
//!
//! The entrypoint starts `podstage saves watch` in every stream session and
//! restarts it 5 s after it exits; the CLI hands over the roots of
//! `PS_SAVES_VAULT`. With no root, or none that holds a vault, the loop
//! stays up and does nothing: an exit would be restarted every 5 s.

use std::path::PathBuf;
use std::time::Duration;

use crate::run::Ctx;

use super::reconcile::{self, Pass, Report, Said};

/// The pause between two passes.
pub const INTERVAL: Duration = Duration::from_secs(5);

/// The roots of `PS_SAVES_VAULT`: its `:`-joined parts, empty parts left
/// out.
pub fn roots(value: &str) -> Vec<PathBuf> {
    value
        .split(':')
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// One pass of the watcher: a failed post is retried only once a side
/// changed; a lasting condition is logged once through `said`.
pub fn tick(ctx: &Ctx, roots: &[PathBuf], said: &mut Said) -> Report {
    reconcile::pass(ctx, roots, &[], Pass::Watch, said)
}

/// The watcher loop; never returns. Its lines go to each vault's
/// `log.txt`.
pub fn run(ctx: &Ctx, roots: &[PathBuf]) -> ! {
    let mut said = Said::default();
    loop {
        tick(ctx, roots, &mut said);
        ctx.clock.sleep(INTERVAL);
    }
}

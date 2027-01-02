//! The orders for Steam's games ([`podstage_core::ops::steam::run`]),
//! worked on by the service: once a second it looks whether open orders can
//! be worked on, and blocks one thread while Steam loads. Without orders
//! the look is one file that is not there.
//!
//! Started again during a run, the service finds it at its first look and
//! goes on with it: the run's session lives in a scope of its own.

use std::sync::Arc;
use std::time::Duration;

use podstage_core::ops::steam::run::{self, Watch, Worked};
use podstage_core::podman::argv::Host;
use podstage_core::run::Progress;

use crate::discovery::stopped;
use crate::server::Shared;

/// The time between two looks.
const EVERY: Duration = Duration::from_secs(1);

pub(crate) async fn run(shared: Arc<Shared>) {
    let mut stop = shared.stop_signal();
    let mut kept = Some(Watch::default());
    loop {
        tokio::select! {
            _ = stopped(&mut stop) => return,
            _ = tokio::time::sleep(EVERY) => {}
        }
        let on = shared.clone();
        let mut watch = kept.take().unwrap_or_default();
        let looked = tokio::task::spawn_blocking(move || {
            look(&on, &mut watch);
            watch
        });
        tokio::select! {
            // The run lives on; the next service takes it over.
            _ = stopped(&mut stop) => return,
            looked = looked => match looked {
                Ok(watch) => kept = Some(watch),
                Err(e) => log::error!("the work on Steam's orders failed: {e}"),
            }
        }
    }
}

fn look(shared: &Shared, watch: &mut Watch) {
    let ctx = &shared.ctx;
    if !watch.due(ctx) {
        return;
    }
    shared.companion.set_loading(true);
    let came = run::work(ctx, &Host::this(ctx), &Log);
    shared.companion.set_loading(false);
    watch.worked(ctx, &came);
    match came {
        Ok(Worked::Done) => shared.touch(),
        Ok(other) => log::info!("the orders for Steam's games wait: {other:?}"),
        Err(e) => log::warn!("the orders for Steam's games are not worked on: {e}"),
    }
}

struct Log;

impl Progress for Log {
    fn step(&self, line: &str) {
        log::info!("Steam's games: {line}");
    }
}

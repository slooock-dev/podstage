//! The tick, once a second and after each served change: the idle watch
//! ([`IdleWatch`]) over running sessions (its reap's listing waits for
//! the one a state build made), its acts (an idle device's
//! session stopped, a revoked device's stream ended) each on the blocking
//! pool, and the lists pushed to the head when they differ from the last
//! ones sent. The lists are rebuilt from the files every tick, so a write
//! of the CLI (a pairing, a rights change, a sandbox) reaches the head
//! within a tick without telling the service. The host's IPv4 addresses
//! go to the Moonlight record every tick as well: DHCP moves them.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use podstage_core::ops;
use podstage_core::ops::idle::{self, Due, IdleWatch, Why};
use podstage_proto::Sid;

use super::{CompanionOpts, lock};
use crate::discovery;
use crate::server::Shared;

pub(super) async fn run(shared: Arc<Shared>, opts: Arc<CompanionOpts>) {
    let mut stop = shared.stop_signal();
    let mut touches = shared.touches();
    let stopping: Arc<Mutex<BTreeSet<Sid>>> = Arc::default();
    let mut watch = Some(IdleWatch::default());
    loop {
        tokio::select! {
            _ = tokio::time::sleep(opts.timing.tick) => {}
            Ok(()) = touches.changed() => {}
            _ = discovery::stopped(&mut stop) => return,
        }
        let mut w = watch.take().unwrap_or_default();
        let (sh, st) = (shared.clone(), stopping.clone());
        let looked = tokio::task::spawn_blocking(move || {
            let skip = |sid: &Sid| sh.companion.held(sid) || lock(&st).contains(sid);
            if let Some(at) = sh.snapshot.built_at() {
                w.listed(at);
            }
            let due = w.look(&sh.ctx, &skip);
            sh.companion.push_logged(&sh.ctx, false);
            // The streamer writes its state into the session's share and
            // tells nobody: without this look the tray hears no change.
            let last = sh.companion.streams().unwrap_or_default();
            match ops::play::streams(&sh.ctx, &last) {
                Ok(streams) => {
                    if sh.companion.set_streams(streams) {
                        // Else the touch's read is answered from the cache.
                        sh.snapshot.invalidate();
                        sh.touch();
                    }
                }
                // No answer is no news: the last look stands.
                Err(e) => log::debug!("the sessions' streams are not read: {}", e.detail),
            }
            sh.handovers.sweep(&sh.ctx);
            sh.discovery.set_head_addresses(discovery::host_ipv4());
            (w, due)
        })
        .await;
        let due = match looked {
            Ok((w, due)) => {
                watch = Some(w);
                due
            }
            // The watch starts afresh: a session's idle count restarts.
            Err(e) => {
                log::error!("the companion's tick failed: {e}");
                continue;
            }
        };
        for due in due {
            if !lock(&stopping).insert(due.sid.clone()) {
                continue;
            }
            let (sh, st) = (shared.clone(), stopping.clone());
            tokio::task::spawn_blocking(move || {
                act(&sh, &due);
                lock(&st).remove(&due.sid);
            });
        }
    }
}

fn act(shared: &Shared, due: &Due) {
    let what = match &due.why {
        Why::Ended => "a device's session stops, its stream ended",
        Why::GameEnded => "a session stops, the game a device started it for is over",
        Why::Unused => "a device's session stops, no device streamed it",
        Why::Revoked(_) => "the stream of a device that may no longer open it ends",
    };
    log::info!("{}: {what}", due.sid);
    match idle::act(&shared.ctx, due) {
        Ok(()) => shared.touch(),
        // Judged again next tick while it still runs or streams.
        Err(e) => log::warn!("{}: {what} failed: {e}", due.sid),
    }
}

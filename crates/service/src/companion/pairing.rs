//! Which Moonlight pairings wait for a PIN, asked of the head once a
//! tick while somebody shows it ([`Companion::watch_pairing`]): the head
//! sends no event for it. The connection is kept between asks.
//!
//! An ask without an answer keeps what was recorded: read as "nobody
//! waits", one slow answer would drop the entry and the next good one
//! would tell the person again. Only an answered empty list or a head
//! that is down clears it. After a failure the next ask skips ticks, each
//! connect costing two podman calls.

use std::sync::Arc;
use std::time::Duration;

use podstage_core::ops::devices;
use podstage_core::run::Ctx;
use podstage_core::session::headlink::Head;
use podstage_proto::api::PendingPairing;

use super::CompanionOpts;
use crate::discovery;
use crate::server::Shared;

/// What the connect and each ask wait for the head.
const ASK: Duration = Duration::from_secs(2);

/// The failures past which the wait stops doubling: 31 ticks.
const DOUBLINGS_MAX: u32 = 5;

pub(super) async fn run(shared: Arc<Shared>, opts: Arc<CompanionOpts>) {
    let mut stop = shared.stop_signal();
    let mut head: Option<Head> = None;
    let mut failures = 0u32;
    let mut skip = 0u32;
    loop {
        tokio::select! {
            _ = tokio::time::sleep(opts.timing.tick) => {}
            _ = discovery::stopped(&mut stop) => return,
        }
        if !shared.companion.up() {
            (head, failures, skip) = (None, 0, 0);
            // An ask in flight as the head went down may have set it.
            if shared.companion.set_pairing(Vec::new()) {
                shared.touch();
            }
            continue;
        }
        if !shared.companion.watched() {
            continue;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let ctx = shared.ctx.clone();
        let kept = head.take();
        let asked = tokio::task::spawn_blocking(move || ask(&ctx, kept))
            .await
            .map_err(|e| e.to_string())
            .and_then(|asked| asked.map_err(|e| e.to_string()));
        match asked {
            Ok((kept, waiting)) => {
                head = Some(kept);
                failures = 0;
                if shared.companion.set_pairing(waiting) {
                    shared.touch();
                }
            }
            Err(why) => {
                log::debug!("the head did not say which pairings wait: {why}");
                failures = (failures + 1).min(DOUBLINGS_MAX);
                skip = (1 << failures) - 1;
            }
        }
    }
}

fn ask(ctx: &Ctx, head: Option<Head>) -> podstage_core::error::Result<(Head, Vec<PendingPairing>)> {
    let mut head = match head {
        Some(head) => head,
        None => {
            let mut head = Head::connect(ctx, ASK)?;
            head.set_timeout(ASK);
            head
        }
    };
    let waiting = devices::waiting(head.pair_pending()?);
    Ok((head, waiting))
}

//! NVIDIA's graphics part after a driver update: on a host where podstage
//! once fetched it (`podstage_core::setup::nvidia`), the service looks at
//! its start whether it still fits the driver that runs, and fetches the
//! matching version as a job, the one the doctor's fix starts. The owner
//! agreed to the part when it was fetched first; a host without one gets no
//! job and no request.
//!
//! One try per start: without network the doctor says why it failed, and
//! the next start or the step in Setup tries again.

use std::sync::Arc;

use podstage_core::doctor::Host;
use podstage_core::error::{Error, Result};
use podstage_core::run::Caller;
use podstage_core::setup::{fix, nvidia};
use podstage_proto::Code;
use podstage_proto::api::ROUTES;

use crate::discovery;
use crate::jobs::Spec;
use crate::server::Shared;

/// The doctor's check whose fix fetches the part.
const CHECK: &str = "nvidia-graphics";

/// Looks once and, where a fetch is due, starts it as soon as the lane is
/// free.
pub async fn run(shared: Arc<Shared>, host: Host) {
    let mut stop = shared.stop_signal();
    let (ctx, on) = (shared.ctx.clone(), host.clone());
    let look = tokio::task::spawn_blocking(move || nvidia::due(&ctx, on.root()));
    let Ok(Some(version)) = look.await else {
        return;
    };
    // Taken before the try: a job that ends right after it is seen.
    let mut jobs = shared.jobs.changes();
    loop {
        jobs.borrow_and_update();
        match start(&shared, &host) {
            Ok(job) => {
                log::info!("the NVIDIA driver is {version} now: job {job} fetches its libraries");
                return;
            }
            // Another job holds the lane; its end is a change.
            Err(e) if e.code == Code::Busy => {}
            Err(e) => {
                log::warn!("NVIDIA's graphics libraries for {version} are not fetched: {e}");
                return;
            }
        }
        tokio::select! {
            changed = jobs.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            _ = discovery::stopped(&mut stop) => return,
        }
    }
}

/// Starts the fix as a job of its route, as a press in Setup does.
fn start(shared: &Shared, host: &Host) -> Result<String> {
    let route = ROUTES
        .iter()
        .find(|r| r.id == "setup.fix")
        .ok_or_else(|| Error::new(Code::Internal, "no route setup.fix"))?;
    let (ctx, host) = (shared.ctx.clone(), host.clone());
    shared.jobs.start(
        Spec::for_route(route, None)?,
        || Ok(()),
        move |job| {
            let done = fix::run(&ctx, &host, Caller::Local, CHECK, job);
            if let Err(e) = &done {
                log::warn!("NVIDIA's graphics libraries are not fetched: {e}");
            }
            done
        },
    )
}

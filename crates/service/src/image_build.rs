//! The session image after an update (F-RUN-07): the service looks at its
//! start whether the image is of its version. Where it is not, the
//! previous image takes its place at once if that one is, as after the
//! start of the AppImage before; else the build starts by itself, as the
//! job *Build image* starts, at a low weight and once no session runs.
//!
//! One try per version: after a failed build the doctor, Setup and the
//! tray say why, and the person builds again. A host without an image
//! gets no job: the first build is the person's. With an image of this
//! version the look is two podman calls and the task ends.

use std::sync::Arc;
use std::time::Duration;

use podstage_core::doctor::{self, Host};
use podstage_core::error::{Error, Result};
use podstage_core::ops::setup;
use podstage_core::podman::renew::{self, Due};
use podstage_proto::Code;
use podstage_proto::api::{CheckStatus, ROUTES};
use serde_json::Map;

use crate::discovery;
use crate::jobs::Spec;
use crate::server::Shared;

/// The longest a build that waits for the end of a session goes without a
/// look: a session that ends on its own is no job.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

/// What a look left to do.
enum Step {
    Over,
    Later,
}

/// Looks, and again while a due build has to wait.
pub async fn run(shared: Arc<Shared>, host: Host) {
    let mut stop = shared.stop_signal();
    let mut jobs = shared.jobs.changes();
    loop {
        // Taken before the look: a job that ends during it is seen.
        jobs.borrow_and_update();
        let (on, host) = (shared.clone(), host.clone());
        match tokio::task::spawn_blocking(move || step(&on, &host)).await {
            Ok(Ok(Step::Later)) => {}
            Ok(Ok(Step::Over)) | Err(_) => return,
            Ok(Err(e)) => {
                log::warn!("the session image is not brought up to date: {e}");
                return;
            }
        }
        tokio::select! {
            changed = jobs.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            () = tokio::time::sleep(LOOK_AGAIN) => {}
            _ = discovery::stopped(&mut stop) => return,
        }
    }
}

/// One look. A session, a start, or another build or job in the way is
/// [`Step::Later`]. Blocks on podman.
fn step(shared: &Arc<Shared>, host: &Host) -> Result<Step> {
    let started = match renew::due(&shared.ctx) {
        Ok(Due::Nothing) => return Ok(Step::Over),
        Ok(Due::Swapped) => {
            log::info!("the image before fits this version: it is the session image again");
            recheck(shared);
            return Ok(Step::Over);
        }
        Ok(Due::Build) => renew::quiet(&shared.ctx).and_then(|()| start(shared, host)),
        Err(e) => Err(e),
    };
    match started {
        Ok(job) => {
            log::info!("the session image is of another version: job {job} builds it");
            Ok(Step::Over)
        }
        Err(e) if matches!(e.code, Code::Busy | Code::SessionRunning) => Ok(Step::Later),
        Err(e) => Err(e),
    }
}

/// Starts the build as a job of its route, as a press in Setup does.
fn start(shared: &Arc<Shared>, host: &Host) -> Result<String> {
    let route = ROUTES
        .iter()
        .find(|r| r.id == "setup.image_build")
        .ok_or_else(|| Error::new(Code::Internal, "no route setup.image_build"))?;
    let (on, host) = (shared.clone(), host.clone());
    shared.jobs.start(
        Spec::for_route(route, None)?,
        || Ok(()),
        move |job| {
            // What the check says of the stream holds for a build step too:
            // podman can weigh its container.
            let weighs = doctor::run_on(&on.ctx, &host, "cpu-weight")
                .is_ok_and(|row| row.status == CheckStatus::Ok);
            let done = setup::build_image_low(&on.ctx, weighs, job);
            if let Err(e) = &done {
                log::warn!("the session image is not built: {e}");
            }
            recheck(&on);
            done
        },
    )
}

/// Runs the doctor as Setup does: the tray's count and the kept report
/// name the image as it is now. A run under way stands for it.
fn recheck(shared: &Shared) {
    if let Err(e) = shared.call_local("setup.doctor_run", Vec::new(), Map::new()) {
        log::debug!("the checks are not run again: {}", e.detail);
    }
}

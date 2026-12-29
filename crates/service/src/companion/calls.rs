//! The head's calls on the subscribed connection: read on one blocking
//! thread, each answered from the blocking pool within the contract's
//! wait. A launch past the wait is answered `launch_failed` ("still
//! starting") while its start runs on; the idle stop ends that session
//! unless a launch comes. A handler that panics is answered `internal`;
//! either way the next call is served.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use podstage_core::auth::devices::{self, Device};
use podstage_core::auth::rights;
use podstage_core::config;
use podstage_core::error::Error;
use podstage_core::i18n::tr;
use podstage_core::ops::{host, play};
use podstage_core::run::{Caller, Ctx};
use podstage_core::session::apps;
use podstage_core::session::headlink::{Calls, Replier};
use podstage_proto::host::{Failure, HeadCall, HostCode, PrepareAnswer};
use podstage_proto::{Code, Sid};
use tokio::sync::mpsc;

use super::Companion;

/// How long one read of the subscribed connection waits before it looks
/// at the stop flag.
const READ_POLL: Duration = Duration::from_millis(200);

/// The answer to one call.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// `head.launch`, `head.resume`.
    Prepared(Result<PrepareAnswer, Failure>),
    /// `head.cancel`.
    Done(Result<(), Failure>),
}

impl Reply {
    fn send(self, replier: &Replier, id: u64) {
        match self {
            Reply::Prepared(answer) => replier.answer(id, answer),
            Reply::Done(done) => replier.done(id, done),
        }
    }
}

/// What answers the head's calls. Every method blocks.
pub trait Handler: Send + Sync + 'static {
    fn handle(&self, call: HeadCall) -> Reply;
    /// The answer when [`Handler::handle`] runs past the wait.
    fn late(&self, call: &HeadCall) -> Reply;
    /// The answer when [`Handler::handle`] panicked.
    fn failed(&self, call: &HeadCall) -> Reply;
}

/// Reads calls from `calls` on the calling (blocking) thread into `tx`
/// until `stop` is set, the receiver is gone, or the connection ends (its
/// error, logged by the caller).
pub fn read(mut calls: Calls, tx: &mpsc::Sender<HeadCall>, stop: &AtomicBool) -> Option<Error> {
    while !stop.load(Ordering::Acquire) {
        match calls.next(READ_POLL) {
            Ok(Some(call)) => {
                if tx.blocking_send(call).is_err() {
                    return None;
                }
            }
            Ok(None) => {}
            Err(e) => return Some(e),
        }
    }
    None
}

/// Answers `call` through `replier` within `wait`.
pub async fn answer(handler: Arc<dyn Handler>, replier: Replier, call: HeadCall, wait: Duration) {
    let id = call.id();
    let job = {
        let (handler, call) = (handler.clone(), call.clone());
        tokio::task::spawn_blocking(move || handler.handle(call))
    };
    let reply = match tokio::time::timeout(wait, job).await {
        Ok(Ok(reply)) => Some(reply),
        Ok(Err(e)) => {
            log::error!(
                "the answer to {} (id {id}) failed: {e}",
                call.call().as_str()
            );
            None
        }
        // The job runs on; its result is dropped: one answer per call.
        Err(_) => {
            log::warn!(
                "{} (id {id}) is answered late: the start runs on",
                call.call().as_str()
            );
            let late = handler.clone();
            let call = call.clone();
            let late = tokio::task::spawn_blocking(move || late.late(&call)).await;
            late.ok()
        }
    };
    let sent = tokio::task::spawn_blocking(move || {
        let reply = reply.unwrap_or_else(|| handler.failed(&call));
        reply.send(&replier, id);
    });
    if let Err(e) = sent.await {
        log::error!("the answer to id {id} was not sent: {e}");
    }
}

/// The handler of the product: the device's call through the core.
pub struct DeviceCalls {
    pub ctx: Ctx,
    pub companion: Arc<Companion>,
    /// The environment's language ([`host::language`]).
    pub lang: String,
}

impl DeviceCalls {
    fn lang(&self) -> String {
        host::language(&self.ctx, &self.lang)
    }

    /// The register's device of `sha`; `Code::Forbidden` for none (a
    /// device revoked after the head was told).
    fn device(&self, sha: &str) -> Result<Device, Error> {
        devices::by_cert(&self.ctx, sha)?
            .ok_or_else(|| Error::new(Code::Forbidden, "the device is not paired with this host"))
    }

    /// The sandbox's name for `app_id`, else `podstage`: what Moonlight
    /// lists the app as.
    fn title(&self, app_id: i32) -> String {
        self.sandbox(app_id)
            .map_or_else(|| "podstage".to_owned(), |s| s.to_string())
    }

    fn sandbox(&self, app_id: i32) -> Option<Sid> {
        let cfg = config::load(&self.ctx).ok()?;
        apps::sid_of(cfg.sandboxes.iter().map(|s| &s.name), app_id)
    }

    fn launch(&self, call: podstage_proto::host::HeadLaunch) -> Result<PrepareAnswer, Error> {
        let sandbox = self.sandbox(call.app_id);
        let device = self.device(&call.device).map_err(|e| match &sandbox {
            Some(sid) => e.with("sandbox", sid.as_str()),
            None => e,
        })?;
        // The rights before the hold: a device that may not open the
        // sandbox never holds it, so it neither blocks a permitted device
        // nor learns who streams there.
        let _hold = match sandbox {
            Some(sid) => {
                let caller = Caller::Device(device.id.clone());
                rights::require(&self.ctx, &caller, &sid)
                    .map_err(|e| e.with("sandbox", sid.as_str()))?;
                match self.companion.hold(&sid, &call.device) {
                    Ok(hold) => Some(hold),
                    Err(holder) => {
                        let name = devices::by_cert(&self.ctx, &holder)
                            .ok()
                            .flatten()
                            .map(|d| d.name);
                        return Err(play::held(&sid, name));
                    }
                }
            }
            None => None,
        };
        touch(&self.ctx, &device);
        play::device_launch(&self.ctx, &device, call)
    }
}

fn touch(ctx: &Ctx, device: &Device) {
    if let Err(e) = devices::touch(ctx, &device.id) {
        log::info!("the launch of {} is not noted: {e}", device.id);
    }
}

impl Handler for DeviceCalls {
    fn handle(&self, call: HeadCall) -> Reply {
        let lang = self.lang();
        let fail = |e: Error| {
            log::info!("{e}");
            play::failure(&e, &lang)
        };
        match call {
            HeadCall::Launch(call) => Reply::Prepared(self.launch(call).map_err(fail)),
            HeadCall::Resume(call) => {
                let sandbox = self.sandbox(call.app_id);
                let device = self.device(&call.device).map_err(|e| match &sandbox {
                    Some(sid) => e.with("sandbox", sid.as_str()),
                    None => e,
                });
                let answer = device.and_then(|device| {
                    touch(&self.ctx, &device);
                    play::device_resume(&self.ctx, &device, call)
                });
                Reply::Prepared(answer.map_err(fail))
            }
            HeadCall::Cancel(call) => {
                Reply::Done(play::device_cancel(&self.ctx, &call).map_err(fail))
            }
        }
    }

    fn late(&self, call: &HeadCall) -> Reply {
        let lang = self.lang();
        let app_id = match call {
            HeadCall::Launch(c) => Some(c.app_id),
            HeadCall::Resume(c) => Some(c.app_id),
            HeadCall::Cancel(_) => None,
        };
        let name = app_id.map_or_else(|| "podstage".to_owned(), |id| self.title(id));
        let failure = Failure {
            code: HostCode::LaunchFailed.into(),
            status: Code::NoAnswer.http_status(),
            text: play::still_starting_text(&lang, &name),
        };
        match call {
            HeadCall::Cancel(_) => Reply::Done(Err(failure)),
            _ => Reply::Prepared(Err(failure)),
        }
    }

    fn failed(&self, call: &HeadCall) -> Reply {
        let lang = self.lang();
        let text = |name: &str| tr(&lang, "The start of '{name}' failed.", &[("name", name)]);
        match call {
            HeadCall::Launch(c) => Reply::Prepared(Err(Failure::new(
                HostCode::Internal,
                text(&self.title(c.app_id)),
            ))),
            HeadCall::Resume(c) => Reply::Prepared(Err(Failure::new(
                HostCode::Internal,
                text(&self.title(c.app_id)),
            ))),
            HeadCall::Cancel(_) => Reply::Done(Err(Failure::new(
                HostCode::Internal,
                tr(&lang, "The command failed.", &[]),
            ))),
        }
    }
}

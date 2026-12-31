//! The ticket of a running session, and how the host's refusals of it and of
//! a start read to the user.

use std::thread;
use std::time::Duration;

use podstage_client::{Client, ClientError};
use podstage_proto::api::{NativeTicket, StreamKind, StreamRequest};
use podstage_proto::{ApiError, Code};

use super::{Outcome, Request, Status, Ui};

/// Extra tries of a ticket request the host does not answer.
pub const STREAM_RETRIES: u32 = 5;
/// The pause between two of them.
pub const RETRY_PAUSE: Duration = Duration::from_secs(2);
/// Fixed parts of the streamer's refusal of another dynamic range.
const RANGE_REFUSED: [&str; 2] = ["The running session streams", "and this client asks for"];

/// Refused with a code, as the API words it.
pub(super) fn refusal(e: &ClientError) -> Option<&ApiError> {
    match e {
        ClientError::Api(e) if e.code != Code::Unauthorized => Some(e),
        _ => None,
    }
}

/// Words a refusal of a job or its submit.
pub(super) fn failed_job(ui: &mut dyn Ui, e: ClientError) -> Result<Outcome, ClientError> {
    let Some(refused) = refusal(&e) else {
        return Err(e);
    };
    match refused.blockers.as_ref().and_then(|b| b.first()) {
        Some(first) => ui.status(super::blocked(first)),
        None => ui.status(Status::StartFailed(refused.detail.clone())),
    }
    Ok(Outcome::Blocked)
}

/// A ticket for the running session, or how the connect ends.
pub(super) fn ticket(
    client: &Client,
    req: &Request,
    ui: &mut dyn Ui,
    takes_millihz: bool,
) -> Result<Result<NativeTicket, Outcome>, ClientError> {
    let ask = StreamRequest {
        sandbox: req.sandbox.clone(),
        // A host that does not say so refuses the key.
        fps_millihz: req.fps_millihz.filter(|_| takes_millihz),
        kind: StreamKind::Native,
        mode: req.mode.clone(),
    };
    let mut tries = 0;
    loop {
        match client.play_stream(&ask) {
            Ok(ticket) => return Ok(Ok(ticket)),
            Err(ClientError::Down(_)) if tries < STREAM_RETRIES && !ui.cancelled() => {
                tries += 1;
                thread::sleep(req.retry_pause);
            }
            Err(e) => {
                let Some(refused) = refusal(&e) else {
                    return Err(e);
                };
                // Empty when the host does not know the holder.
                let holder = refused.extra.in_use_by.clone().filter(|n| !n.is_empty());
                let end = match (refused.code, holder) {
                    (Code::Busy, Some(name)) => {
                        ui.status(Status::InUse(name));
                        Outcome::Blocked
                    }
                    (Code::Busy, None) => {
                        ui.status(Status::Blocked(Code::Busy));
                        Outcome::Blocked
                    }
                    (Code::NotRunning, _) => {
                        ui.status(Status::SessionEnded);
                        Outcome::Ended
                    }
                    _ if RANGE_REFUSED.iter().all(|p| refused.detail.contains(p)) => {
                        ui.status(Status::ResumeRefused);
                        Outcome::Failed
                    }
                    _ => {
                        ui.status(Status::Refused(refused.detail.clone()));
                        Outcome::Failed
                    }
                };
                return Ok(Err(end));
            }
        }
    }
}

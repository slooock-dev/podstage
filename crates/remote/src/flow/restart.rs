//! A running stream this device cannot take over: its session ended and
//! started anew with what this device needs, if the user says so.

use podstage_client::{Client, ClientError};
use podstage_proto::api::State;
use podstage_proto::host::StreamPhase;
use podstage_proto::{Code, Sid};

use super::begin::begin;
use super::login::login_session;
use super::ticket::{failed_job, refusal};
use super::{Outcome, Request, Status, Ui, running_stream, stop_start};

/// Who streams the session of `sandbox` right now, and since when.
fn streams(state: &State, sandbox: &Sid) -> Option<(u64, Option<String>)> {
    running_stream(state, sandbox)
        .filter(|s| s.state.known() == Some(StreamPhase::Streaming))
        .map(|s| (s.since, s.device.clone()))
}

/// Offers the restart of the session in `state`, whose stream does not fit
/// for `why`. `Ok`: connect again, true where the start carried the game of
/// `req`; `Err`: how the connect ends. A device that may not open the
/// sandbox may not stop it either and is not asked.
pub(super) fn offer(
    client: &Client,
    req: &Request,
    ui: &mut dyn Ui,
    state: &State,
    why: Status,
) -> Result<Result<bool, Outcome>, ClientError> {
    let allowed = state
        .sandboxes
        .iter()
        .any(|s| s.name == req.sandbox && s.allowed);
    let session = state
        .sessions
        .iter()
        .find(|s| !s.foreign && s.sandbox.as_ref() == Some(&req.sandbox));
    let Some(session) = session.filter(|_| allowed) else {
        ui.status(why);
        return Ok(Err(Outcome::Failed));
    };
    let game = session.game.as_ref().map(|g| g.name.as_str());
    let yes = ui.restart(&why, game);
    if ui.cancelled() {
        return Ok(Err(Outcome::Cancelled));
    }
    if !yes {
        ui.status(why);
        return Ok(Err(Outcome::Failed));
    }
    // The question can wait for long. A device that took the stream over
    // meanwhile keeps it: the next ticket names it.
    let now = streams(&client.play_state()?, &req.sandbox);
    if now.is_some() && now != streams(state, &req.sandbox) {
        return Ok(Ok(false));
    }
    ui.status(Status::Stopping);
    // `since`: a session started anew meanwhile is left alone.
    match stop_start(client, &req.sandbox, session.since) {
        Ok(()) => {}
        Err(e) if refusal(&e).is_some_and(|r| r.code == Code::Forbidden) => {
            ui.status(why);
            return Ok(Err(Outcome::Failed));
        }
        Err(e) => return failed_job(ui, e).map(Err),
    }
    let again = Request {
        login: req.login || login_session(state, &req.sandbox),
        ..req.clone()
    };
    begin(client, &again, ui)
}

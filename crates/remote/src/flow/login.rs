//! The streamed Steam login as the connect flow sees it: the continue into
//! the library session, and the watch for the sign-in during its stream.
//! A login session is the one the state marks `login`; a regular
//! session is never asked to finish.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use podstage_client::{Client, ClientError};
use podstage_proto::api::{FinishLogin, StartRequest, State, Surface};
use podstage_proto::host::StreamPhase;
use podstage_proto::{Blocker, Code, Sid};

use super::begin::{Answers, answer};
use super::ticket::{failed_job, refusal};
use super::{Outcome, Request, Status, Ui};
use crate::play::End;

/// How long the sandbox reads signed in before a login stream is ended:
/// Steam still writes its first session files right after the sign-in.
pub const LOGIN_SETTLE: Duration = Duration::from_secs(10);
/// The pause between two looks at the sign-in of a watched stream: each one
/// asks podman on the host.
pub const LOGIN_POLL: Duration = Duration::from_secs(5);
/// How often a watched stream looks for the client leaving.
const WATCH_STEP: Duration = Duration::from_millis(20);

/// `true` while some client holds the stream of `sandbox`'s session. The
/// state names the holder only by a name two devices can share (the host
/// stores a second `steamdeck` as `steamdeck 2`), so this device's own
/// stream counts too: the ticket resumes it.
pub(super) fn stream_held(state: &State, sandbox: &Sid) -> bool {
    state
        .sessions
        .iter()
        .filter(|s| !s.foreign && s.sandbox.as_ref() == Some(sandbox))
        .filter_map(|s| s.stream.as_ref())
        .any(|stream| {
            matches!(
                stream.state.known(),
                Some(StreamPhase::Starting | StreamPhase::Streaming | StreamPhase::Grace)
            )
        })
}

/// `true` while a login session of `sandbox` runs.
pub(super) fn login_session(state: &State, sandbox: &Sid) -> bool {
    state
        .sessions
        .iter()
        .any(|s| !s.foreign && s.sandbox.as_ref() == Some(sandbox) && s.login)
}

/// What `session/finish-login` came to.
pub(super) enum Finished {
    /// The regular session runs in the login's place.
    Replaced,
    /// No login session of it runs, or another caller is at it.
    NotNeeded,
    NotSignedIn,
    /// The host refused: another device holds the login session's stream.
    /// Its name as the host knows it, empty when unknown. Only the host can
    /// tell: the client does not know its own stored name.
    Held(String),
    /// How the connect ends instead.
    End(Outcome),
}

/// Replaces the login session with the regular one, when there is one.
pub(super) fn finish_login(
    client: &Client,
    req: &Request,
    ui: &mut dyn Ui,
) -> Result<Finished, ClientError> {
    let mut answers = Answers::default();
    loop {
        let submit = client.play_finish_login(&FinishLogin {
            sandbox: req.sandbox.clone(),
            since: None,
            force: answers.force,
            close_sandbox_steam: answers.close_sandbox_steam,
            confirm_desktop_steam: answers.confirm_desktop_steam,
            always_close_desktop_steam: answers.always_close,
            leave_out_taken_over: answers.leave_out,
        });
        let result = submit.and_then(|job| {
            ui.status(Status::FinishingLogin);
            client.wait_job(&job.job, &mut |_| {})
        });
        let e = match result {
            Ok(_) => return Ok(Finished::Replaced),
            Err(e) => e,
        };
        let Some(refused) = refusal(&e) else {
            return Err(e);
        };
        // `busy` with a holder: another device's stream; without one: the
        // session lock.
        if refused.code == Code::Busy
            && let Some(holder) = refused.extra.in_use_by.clone()
        {
            return Ok(Finished::Held(holder));
        }
        let blockers = refused.blockers.clone().unwrap_or_default();
        if blockers.iter().any(|b| b.code == Code::NoLogin) {
            return Ok(Finished::NotSignedIn);
        }
        match refused.code {
            Code::NotRunning | Code::Busy => return Ok(Finished::NotNeeded),
            Code::Blocked if !blockers.is_empty() => {
                if let Err(end) = answer(ui, &req.mode, &blockers, &mut answers) {
                    return Ok(Finished::End(end));
                }
            }
            _ => return failed_job(ui, e).map(Finished::End),
        }
    }
}

/// Whether the sandbox's Steam is signed in; none while the host does not
/// say. Read off what a start on Big Picture meets: a device that only plays
/// reads no list of the sandboxes.
fn signed_in(client: &Client, sandbox: &Sid) -> Option<bool> {
    let start = StartRequest {
        sandbox: sandbox.clone(),
        resolution: None,
        surface: Some(Surface::Bigpicture),
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
        leave_out_taken_over: false,
        game: None,
    };
    let found = client.play_check(&start).ok()?.blockers;
    let missing = |b: &Blocker| matches!(b.code, Code::NoLogin | Code::NotSetUp);
    Some(!found.iter().any(missing))
}

/// Looks at the sign-in of `sandbox` every `pause` until `over`, on a thread
/// of its own that nobody waits for: a call can take as long as the client's
/// timeout.
fn watch_login(
    client: &Client,
    sandbox: &Sid,
    pause: Duration,
    over: Arc<AtomicBool>,
) -> mpsc::Receiver<bool> {
    let (tx, rx) = mpsc::channel();
    let (client, sandbox) = (client.clone(), sandbox.clone());
    let started = thread::Builder::new()
        .name("login-watch".to_owned())
        .spawn(move || {
            loop {
                let next = Instant::now() + pause;
                while Instant::now() < next {
                    if over.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(WATCH_STEP);
                }
                if let Some(login) = signed_in(&client, &sandbox)
                    && tx.send(login).is_err()
                {
                    return;
                }
            }
        });
    if let Err(e) = started {
        log::error!("the sign-in is not watched: {e}");
    }
    rx
}

/// Runs `stream` (which ends when the stream ends or its flag turns true)
/// while the sandbox has no Steam sign-in, and stops it once the sign-in
/// landed and stayed for the settle time. True beside the end: ended for
/// that.
pub(super) fn stream_until_signed_in(
    client: &Client,
    req: &Request,
    quit: &AtomicBool,
    stream: &mut dyn FnMut(&AtomicBool) -> End,
) -> (End, bool) {
    let stop = AtomicBool::new(false);
    let landed = AtomicBool::new(false);
    let over = Arc::new(AtomicBool::new(false));
    let seen = watch_login(client, &req.sandbox, req.login_poll, over.clone());
    let end = thread::scope(|scope| {
        // No call on this thread: a quit reaches the player at once.
        let (stop_it, landed_it, ended) = (&stop, &landed, &over);
        scope.spawn(move || {
            let mut since: Option<Instant> = None;
            while !ended.load(Ordering::Acquire) {
                match seen.recv_timeout(WATCH_STEP) {
                    Ok(true) => {
                        since.get_or_insert_with(Instant::now);
                    }
                    Ok(false) => since = None,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => thread::sleep(WATCH_STEP),
                }
                let landed = since.is_some_and(|at| at.elapsed() >= req.login_settle);
                if landed || quit.load(Ordering::Acquire) {
                    landed_it.store(landed, Ordering::Release);
                    stop_it.store(true, Ordering::Release);
                    return;
                }
            }
        });
        let end = stream(&stop);
        over.store(true, Ordering::Release);
        end
    });
    let ended_for_it =
        end == End::Stopped && landed.load(Ordering::Acquire) && !quit.load(Ordering::Acquire);
    (end, ended_for_it)
}

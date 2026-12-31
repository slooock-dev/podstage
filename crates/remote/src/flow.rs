//! From a sandbox to a running stream (F-CLT-06): start the session when it
//! does not run, answering what the host asks, fetch a single-use ticket and
//! run `podstage-play` with it until it ends ([`connect`]). A streamed Steam
//! login (a session the state marks `login`) is continued into the library
//! session. Runs on a worker thread and
//! reaches the user only through [`Ui`]. Call errors other than the ones it
//! words itself (`Unauthorized`, no answer) go to the caller.

use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

mod login;
mod ticket;

use podstage_client::{Client, ClientError};
use podstage_core::i18n::left_to_the_host;
use podstage_proto::api::{
    LoginRequest, SessionKind, SessionStatus, SessionStream, StartAnswer, StartRequest, State,
    StopRequest, StreamMode, Surface,
};
use podstage_proto::host::{self, StreamPhase};
use podstage_proto::{Blocker, Code, Sid};

use crate::play::{End, Event, Player};
use crate::state::Pointer;
use crate::stream::{Codec, StreamSettings, no_common_codec};
use login::{Finished, finish_login, login_session, stream_held, stream_until_signed_in};
use ticket::{failed_job, refusal, ticket};

pub use login::{LOGIN_POLL, LOGIN_SETTLE};
pub use ticket::{RETRY_PAUSE, STREAM_RETRIES};
/// How long the line about another codec shows before the stream covers
/// the screen.
pub const NOTICE: Duration = Duration::from_secs(2);
/// `podstage-play`'s detail when the host answers the handshake with 500:
/// on a resume, the running stream's format is one this client does not ask
/// (an HDR stream, say).
const RESUME_REFUSED: &str = "stage RTSP handshake failed (500)";
/// Resolutions offered for a sandbox that asks; the asked mode (the
/// device's, or the one the stream settings chose) comes first.
const RESOLUTIONS: [&str; 4] = [
    "1920x1080@60",
    "1920x1080@120",
    "2560x1440@60",
    "3840x2160@60",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Starting,
    LoggingIn,
    Connecting,
    Streaming,
    Blocked(Code),
    /// The Steam of the desktop is in the way, and closing it is not this
    /// device's to answer.
    CloseAtHost,
    /// Another device streams the session; its name when the host has one.
    InUse(String),
    StartFailed(String),
    Refused(String),
    SessionEnded,
    FinishingLogin,
    NotSignedIn,
    Stopping,
    NoPlayer,
    /// `podstage-play` decodes none of the codecs the ticket names.
    NoCodec,
    /// The running stream's codec is used instead of the chosen one.
    OtherCodec(Codec),
    /// The running stream's codec, which this device cannot decode.
    CodecLocked(Codec),
    /// The host refused the ticket for its dynamic range, or a resume's
    /// handshake ([`RESUME_REFUSED`]): the running stream does not fit.
    ResumeRefused,
    /// `podstage-play` ended with an error: exit code and its detail.
    PlayFailed {
        exit: i32,
        detail: String,
    },
}

/// What a blocker asks the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub code: Code,
    /// Going ahead is one of the answers. A device that only plays is
    /// offered no more than the start without the taken-over games.
    pub yes: bool,
    /// "Always close" is one of the answers.
    pub always: bool,
    /// "Start without the taken-over games" is one of the answers.
    pub leave_out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    No,
    Yes,
    Always,
    LeaveOut,
}

pub trait Ui {
    fn status(&mut self, status: Status);
    fn ask(&mut self, question: Question) -> Reply;
    /// One of `choices`, none to give up.
    fn pick_resolution(&mut self, choices: Vec<String>) -> Option<String>;
    /// The decode time of the last second of a stream, ms.
    fn decode_ms(&mut self, ms: f64);
    /// The host's codecs as a ticket named them (the GameStream
    /// `ServerCodecModeSupport` mask), for the codec choice of later
    /// streams.
    fn host_codecs(&mut self, _mask: u32) {}
    /// The user left: stop asking and stream nothing.
    fn cancelled(&self) -> bool;
}

#[derive(Debug, Clone)]
pub struct Request {
    pub sandbox: Sid,
    /// Steam's sign-in over the stream instead of a regular session.
    pub login: bool,
    /// The mode asked of the host.
    pub mode: StreamMode,
    /// The exact rate of `mode.fps` in thousandths of a frame per second,
    /// none for a whole one; sent only to a host that takes it.
    pub fps_millihz: Option<u32>,
    pub pointer: Pointer,
    /// The host's stream settings: `podstage-play`'s arguments.
    pub stream: StreamSettings,
    pub retry_pause: Duration,
    /// How long [`Status::OtherCodec`] shows.
    pub notice_pause: Duration,
    pub login_settle: Duration,
    pub login_poll: Duration,
}

/// How a connect ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The stream ended and the session runs on.
    Returned,
    /// The session ended on the host.
    Ended,
    /// The user ended the session.
    Stopped,
    Cancelled,
    Blocked,
    Failed,
}

/// Start fields given so far.
#[derive(Debug, Default, Clone)]
struct Answers {
    resolution: Option<String>,
    force: bool,
    close_sandbox_steam: bool,
    confirm_desktop_steam: bool,
    always_close: bool,
    leave_out: bool,
}

impl Answers {
    fn has(&self, a: StartAnswer) -> bool {
        match a {
            StartAnswer::CloseSandboxSteam => self.close_sandbox_steam,
            StartAnswer::Resolution => self.resolution.is_some(),
            StartAnswer::Force => self.force,
            StartAnswer::ConfirmDesktopSteam => self.confirm_desktop_steam,
            StartAnswer::AlwaysCloseDesktopSteam => self.always_close,
            StartAnswer::LeaveOutTakenOver => self.leave_out,
            StartAnswer::Other(_) => false,
        }
    }

    fn start(&self, sandbox: &Sid) -> StartRequest {
        StartRequest {
            sandbox: sandbox.clone(),
            resolution: self.resolution.clone(),
            surface: None,
            force: self.force,
            close_sandbox_steam: self.close_sandbox_steam,
            confirm_desktop_steam: self.confirm_desktop_steam,
            always_close_desktop_steam: self.always_close,
            leave_out_taken_over: self.leave_out,
        }
    }

    fn login(&self, sandbox: &Sid) -> LoginRequest {
        LoginRequest {
            sandbox: sandbox.clone(),
            resolution: self.resolution.clone(),
            close_sandbox_steam: self.close_sandbox_steam,
            confirm_desktop_steam: self.confirm_desktop_steam,
            always_close_desktop_steam: self.always_close,
        }
    }
}

/// `true` while the session of `sandbox` runs.
pub fn runs(state: &State, sandbox: &Sid) -> bool {
    state.sessions.iter().any(|s| {
        !s.foreign
            && s.sandbox.as_ref() == Some(sandbox)
            && s.kind != Some(SessionKind::Runtime)
            && s.status != SessionStatus::Reserved
    })
}

/// What the session of `sandbox` shows, or would.
fn surface_of(state: &State, sandbox: &Sid) -> Option<Surface> {
    let session = state
        .sessions
        .iter()
        .filter(|s| !s.foreign && s.sandbox.as_ref() == Some(sandbox))
        .find_map(|s| s.surface);
    session.or_else(|| {
        let own = state.sandboxes.iter().find(|s| s.name == *sandbox);
        own.map(|s| s.surface)
    })
}

/// The stream of `sandbox` a ticket would resume: it keeps its mode and
/// codec, and a resume asking another codec fails at the RTSP handshake.
pub fn running_stream<'a>(state: &'a State, sandbox: &Sid) -> Option<&'a SessionStream> {
    state
        .sessions
        .iter()
        .filter(|s| !s.foreign && s.sandbox.as_ref() == Some(sandbox))
        .filter_map(|s| s.stream.as_ref())
        .find(|s| {
            matches!(
                s.state.known(),
                Some(StreamPhase::Grace | StreamPhase::Streaming)
            )
        })
}

fn running_codec(state: &State, sandbox: &Sid) -> Option<Codec> {
    match running_stream(state, sandbox)?.codec.as_ref()?.known()? {
        host::Codec::H264 => Some(Codec::H264),
        host::Codec::Hevc => Some(Codec::Hevc),
        host::Codec::Av1 => Some(Codec::Av1),
        host::Codec::Pyrowave => None,
    }
}

/// The asked mode first, then the common ones.
fn resolutions(mode: &StreamMode, offered: Option<&[String]>) -> Vec<String> {
    if let Some(offered) = offered.filter(|c| !c.is_empty()) {
        return offered.to_vec();
    }
    let own = format!("{}x{}@{}", mode.width, mode.height, mode.fps);
    let mut all = vec![own.clone()];
    all.extend(
        RESOLUTIONS
            .iter()
            .filter(|r| **r != own)
            .map(|r| (*r).to_owned()),
    );
    all
}

/// How a blocker reads that ends the connect.
fn blocked(b: &Blocker) -> Status {
    if left_to_the_host(b) {
        Status::CloseAtHost
    } else {
        Status::Blocked(b.code)
    }
}

/// Asks for every answer `blockers` take. `Err` is how the connect ends
/// instead: a blocker without an answer, one answered already (asking again
/// would loop), or the user's no.
fn answer(
    ui: &mut dyn Ui,
    mode: &StreamMode,
    blockers: &[Blocker],
    answers: &mut Answers,
) -> Result<(), Outcome> {
    // One answer given of a blocker that still holds: asking again would loop.
    let stuck = |b: &&Blocker| b.answers.is_empty() || b.answers.iter().any(|a| answers.has(*a));
    if let Some(b) = blockers.iter().find(stuck) {
        ui.status(blocked(b));
        return Err(Outcome::Blocked);
    }
    for b in blockers {
        if b.answers.contains(&StartAnswer::Resolution) {
            if answers.resolution.is_none() {
                let choices = resolutions(mode, b.choices.as_deref());
                let picked = ui.pick_resolution(choices).ok_or(Outcome::Cancelled)?;
                answers.resolution = Some(picked);
            }
            continue;
        }
        let question = Question {
            code: b.code,
            yes: b.answers.iter().any(|a| {
                matches!(
                    a,
                    StartAnswer::CloseSandboxSteam
                        | StartAnswer::Force
                        | StartAnswer::ConfirmDesktopSteam
                )
            }),
            always: b.answers.contains(&StartAnswer::AlwaysCloseDesktopSteam),
            leave_out: b.answers.contains(&StartAnswer::LeaveOutTakenOver),
        };
        let reply = ui.ask(question);
        if ui.cancelled() {
            return Err(Outcome::Cancelled);
        }
        match reply {
            Reply::No => return Err(Outcome::Cancelled),
            Reply::LeaveOut => answers.leave_out = true,
            Reply::Yes | Reply::Always => {
                for a in &b.answers {
                    match a {
                        StartAnswer::CloseSandboxSteam => answers.close_sandbox_steam = true,
                        StartAnswer::Force => answers.force = true,
                        StartAnswer::ConfirmDesktopSteam => answers.confirm_desktop_steam = true,
                        _ => {}
                    }
                }
                answers.always_close |= reply == Reply::Always;
            }
        }
    }
    Ok(())
}

/// Starts the session (or the login session) of `req.sandbox` and waits for
/// the job. `Ok(None)`: it runs; else how the connect ends.
fn start(client: &Client, req: &Request, ui: &mut dyn Ui) -> Result<Option<Outcome>, ClientError> {
    let mut answers = Answers::default();
    // A login has no check route: its gates arrive as the submit's refusal.
    let mut blockers = if req.login {
        Vec::new()
    } else {
        client.play_check(&answers.start(&req.sandbox))?.blockers
    };
    loop {
        if let Err(end) = answer(ui, &req.mode, &blockers, &mut answers) {
            return Ok(Some(end));
        }
        if ui.cancelled() {
            return Ok(Some(Outcome::Cancelled));
        }
        let submit = if req.login {
            client.play_login(&answers.login(&req.sandbox))
        } else {
            client.play_start(&answers.start(&req.sandbox))
        };
        match submit {
            Ok(job) => {
                ui.status(if req.login {
                    Status::LoggingIn
                } else {
                    Status::Starting
                });
                return match client.wait_job(&job.job, &mut |_| {}) {
                    Ok(_) => Ok(None),
                    Err(e) => failed_job(ui, e).map(Some),
                };
            }
            Err(e) => match refusal(&e) {
                Some(refused) if refused.code == Code::Blocked && refused.blockers.is_some() => {
                    blockers = refused.blockers.clone().unwrap_or_default();
                }
                Some(refused) if refused.code == Code::Busy => {
                    ui.status(Status::Blocked(Code::Busy));
                    return Ok(Some(Outcome::Blocked));
                }
                _ => return failed_job(ui, e).map(Some),
            },
        }
    }
}

/// Stops the session and waits for the job.
pub fn stop(client: &Client, sandbox: &Sid) -> Result<(), ClientError> {
    let job = client.play_stop(&StopRequest {
        sandbox: sandbox.clone(),
        since: None,
    })?;
    client.wait_job(&job.job, &mut |_| {}).map(drop)
}

/// Starts `req.sandbox` when it does not run and streams it until the stream
/// ends. `quit` ends a running stream (the client leaves).
pub fn connect(
    client: &Client,
    player: &Player,
    req: &Request,
    ui: &mut dyn Ui,
    quit: &AtomicBool,
) -> Result<Outcome, ClientError> {
    if player.binary.is_none() {
        ui.status(Status::NoPlayer);
        return Ok(Outcome::Failed);
    }
    if let Some(end) = begin(client, req, ui)? {
        return Ok(end);
    }
    loop {
        if ui.cancelled() {
            return Ok(Outcome::Cancelled);
        }
        ui.status(Status::Connecting);
        // Before the ticket: these calls can take as long as their
        // timeouts, and the single-use ticket ages.
        let decoders = player.decoders();
        let state = client.play_state()?;
        let signing_in = login_session(&state, &req.sandbox);
        let surface = surface_of(&state, &req.sandbox);
        let running = running_codec(&state, &req.sandbox);
        // No decoder list: the player is left to try.
        let locked = running.filter(|c| !decoders.is_empty() && !decoders.contains(c));
        // No ticket for a stream in grace this device cannot show: it would
        // hold the session, and a device that can would be refused meanwhile.
        // While it streams, the ticket is asked: the host names another holder.
        let waits = running_stream(&state, &req.sandbox)
            .is_some_and(|s| s.state.known() == Some(StreamPhase::Grace));
        if let Some(codec) = locked
            && waits
        {
            ui.status(Status::CodecLocked(codec));
            return Ok(Outcome::Failed);
        }
        let ticket = match ticket(client, req, ui, state.host.fps_millihz)? {
            Ok(ticket) => ticket,
            Err(end) => return Ok(end),
        };
        ui.host_codecs(ticket.codecs);
        if no_common_codec(&decoders, ticket.codecs) {
            ui.status(Status::NoCodec);
            return Ok(Outcome::Failed);
        }
        // After the ticket: a stream another device holds is refused above.
        if let Some(codec) = locked {
            ui.status(Status::CodecLocked(codec));
            return Ok(Outcome::Failed);
        }
        let resumes = running_stream(&state, &req.sandbox).is_some();
        let mut stream = req.stream.clone();
        if let Some(codec) = running {
            if stream.codec != Codec::Auto && stream.codec != codec {
                ui.status(Status::OtherCodec(codec));
                thread::sleep(req.notice_pause);
            }
            stream.codec = codec;
        }
        if ui.cancelled() {
            return Ok(Outcome::Cancelled);
        }
        ui.status(Status::Streaming);
        let on_event = &mut |e| {
            if let Event::Stats { decode_ms, .. } = e {
                ui.decode_ms(decode_ms);
            }
        };
        let (end, signed_in) = if signing_in {
            stream_until_signed_in(client, req, quit, &mut |stop| {
                player.play(&ticket, req.pointer, surface, &stream, stop, on_event)
            })
        } else {
            let end = player.play(&ticket, req.pointer, surface, &stream, quit, on_event);
            (end, false)
        };
        if let End::Failed { exit, detail } = end {
            // Exit 2: no connection came.
            if resumes && exit == 2 && detail == RESUME_REFUSED {
                log::warn!("the resume was refused: {detail}");
                ui.status(Status::ResumeRefused);
            } else {
                ui.status(Status::PlayFailed { exit, detail });
            }
            return Ok(Outcome::Failed);
        }
        if let Some(outcome) = after(client, req, ui, end, signed_in)? {
            return Ok(outcome);
        }
    }
}

/// Starts the session when it does not run. A login session whose
/// sign-in landed is continued without a stream of it first;
/// a held stream is left alone: the ticket resumes it or names the
/// holder. The user asked for this continue: a device the host names as
/// the holder is shown. `Some`: how the connect ends instead.
fn begin(client: &Client, req: &Request, ui: &mut dyn Ui) -> Result<Option<Outcome>, ClientError> {
    let state = client.play_state()?;
    if !runs(&state, &req.sandbox) {
        return start(client, req, ui);
    }
    if !login_session(&state, &req.sandbox) || stream_held(&state, &req.sandbox) {
        return Ok(None);
    }
    Ok(match finish_login(client, req, ui)? {
        Finished::End(end) => Some(end),
        Finished::Held(holder) => {
            ui.status(held_status(holder));
            Some(Outcome::Blocked)
        }
        Finished::Replaced | Finished::NotNeeded | Finished::NotSignedIn => None,
    })
}

/// The line of a stream another device holds; the host's name for it,
/// empty when it does not know one.
fn held_status(holder: String) -> Status {
    if holder.is_empty() {
        Status::Blocked(Code::Busy)
    } else {
        Status::InUse(holder)
    }
}

/// What follows the end of one stream that did not fail: `None` streams
/// again (the login was continued into the library session), else how the
/// connect ends.
fn after(
    client: &Client,
    req: &Request,
    ui: &mut dyn Ui,
    end: End,
    signed_in: bool,
) -> Result<Option<Outcome>, ClientError> {
    if signed_in {
        return Ok(match finish_login(client, req, ui)? {
            Finished::Replaced => None,
            Finished::End(end) => Some(end),
            // Another surface continued it first.
            Finished::NotNeeded if runs(&client.play_state()?, &req.sandbox) => None,
            // Not asked for by the user: another device's hold says
            // nothing.
            Finished::NotNeeded | Finished::NotSignedIn | Finished::Held(_) => {
                Some(Outcome::Returned)
            }
        });
    }
    let outcome = match end {
        End::Host => {
            ui.status(Status::SessionEnded);
            Outcome::Ended
        }
        End::EndSession => {
            ui.status(Status::Stopping);
            match stop(client, &req.sandbox) {
                Ok(()) => Outcome::Stopped,
                Err(e) => failed_job(ui, e)?,
            }
        }
        // Right after this device's own stream it may still hold it
        // (streaming until the host sees it gone, then grace), or another
        // device resumed it in grace: the host tells, and a refusal for
        // another holder says nothing after this device's disconnect.
        End::Disconnected if login_session(&client.play_state()?, &req.sandbox) => {
            match finish_login(client, req, ui)? {
                Finished::End(end) => end,
                Finished::NotSignedIn => {
                    ui.status(Status::NotSignedIn);
                    Outcome::Returned
                }
                // The user left: the library session is not streamed.
                Finished::Replaced | Finished::NotNeeded | Finished::Held(_) => Outcome::Returned,
            }
        }
        End::Disconnected => Outcome::Returned,
        End::Stopped => Outcome::Cancelled,
        End::Failed { .. } => Outcome::Failed,
    };
    Ok(Some(outcome))
}

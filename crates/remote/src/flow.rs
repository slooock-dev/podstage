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

mod begin;
mod beside;
mod login;
mod restart;
mod running;
mod ticket;

use podstage_client::{Client, ClientError};
use podstage_proto::api::{StopRequest, StreamMode, StreamRequest, Surface};
use podstage_proto::host::{Sends, StreamPhase};
use podstage_proto::{Code, Sid};

use crate::play::{End, Event, Hands, Player};
use crate::stream::{Codec, StreamSettings, no_common_codec};
use begin::begin;
use login::{Finished, finish_login, login_session, stream_until_signed_in};
use running::{other_game, running_codec, surface_of};
use ticket::{NoTicket, failed_job, hdr_codecs, ticket};

pub use beside::Note;
pub use login::{LOGIN_POLL, LOGIN_SETTLE};
pub use running::{running_stream, runs};
pub use ticket::{RETRY_PAUSE, STREAM_RETRIES};
/// How long the line about another codec shows before the stream covers
/// the screen.
pub const NOTICE: Duration = Duration::from_secs(2);
/// `podstage-play`'s detail when the host answers the handshake with 500:
/// on a resume, the running stream is one this client does not ask (an HDR
/// stream, say).
const RESUME_REFUSED: &str = "stage RTSP handshake failed (500)";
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
    /// The running session streams SDR, and this device has HDR set.
    WithoutHdr,
    /// The running stream's codec, which this device cannot decode.
    CodecLocked(Codec),
    /// The host refused the ticket for its dynamic range, or a resume's
    /// handshake ([`RESUME_REFUSED`]): the running stream does not fit.
    ResumeRefused,
    /// This game runs in the session, and the chosen one is not started.
    OtherGame(String),
    /// The running session streams HDR, and this device does not ask for it.
    OtherRange,
    /// Of a stream beside the device that plays.
    Beside(Note),
    /// `podstage-play` ended with an error: exit code and its detail.
    PlayFailed {
        exit: i32,
        detail: String,
    },
}

impl Status {
    /// The running session does not fit this device, and runs on.
    pub fn unfit(&self) -> bool {
        matches!(self, Status::ResumeRefused | Status::OtherRange)
    }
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
    /// The running stream does not fit this device for `why`. True ends its
    /// session, and with it `game`, and starts it anew.
    fn restart(&mut self, _why: &Status, _game: Option<&str>) -> bool {
        false
    }
    /// The user left: stop asking and stream nothing.
    fn cancelled(&self) -> bool;
}

#[derive(Debug, Clone)]
pub struct Request {
    pub sandbox: Sid,
    /// Steam's sign-in over the stream instead of a regular session.
    pub login: bool,
    /// The game a start goes straight into: its id in the host's library,
    /// which says that it can. A running session gets it unless a game runs
    /// in it.
    pub game: Option<String>,
    /// To stream beside the device that plays the session, sending this.
    pub beside: Option<Sends>,
    /// The mode asked of the host.
    pub mode: StreamMode,
    /// The exact rate of `mode.fps` in thousandths of a frame per second,
    /// none for a whole one; sent only to a host that takes it.
    pub fps_millihz: Option<u32>,
    /// HDR is set and the window's screen has it on.
    pub hdr: bool,
    pub hands: Hands,
    /// The host's stream settings: `podstage-play`'s arguments.
    pub stream: StreamSettings,
    pub retry_pause: Duration,
    /// How long [`Status::OtherCodec`], [`Status::OtherGame`] and
    /// [`Status::WithoutHdr`] show.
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
    /// A stream beside another device's: over, or it came to none. The
    /// session is that one's.
    Beside,
}

/// Stops the session and waits for the job.
pub fn stop(client: &Client, sandbox: &Sid) -> Result<(), ClientError> {
    stop_start(client, sandbox, None)
}

/// The same for the session started at `since` alone, if that is known.
fn stop_start(client: &Client, sandbox: &Sid, since: Option<u64>) -> Result<(), ClientError> {
    let job = client.play_stop(&StopRequest {
        sandbox: sandbox.clone(),
        since,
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
    if let Some(sends) = req.beside {
        return beside::join(client, player, req, sends, ui, quit);
    }
    // The session was started here with the game.
    let mut started = match begin(client, req, ui)? {
        Ok(started) => started,
        Err(end) => return Ok(end),
    };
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
            match restart::offer(client, req, ui, &state, Status::CodecLocked(codec))? {
                Err(end) => return Ok(end),
                Ok(anew) => started |= anew,
            }
            continue;
        }
        let codec = running.unwrap_or(req.stream.codec);
        let runs = running_stream(&state, &req.sandbox);
        let hdr = hdr_codecs(player, req, &state.host, runs, codec);
        let game = req.game.as_deref();
        let game = game.filter(|_| !started && state.host.stream_game);
        let other = game.and_then(|game| other_game(&state, &req.sandbox, game));
        let ask = ticket::ask(req, &state.host, None, hdr);
        let ask = StreamRequest {
            game: game.filter(|_| other.is_none()).map(str::to_owned),
            ..ask
        };
        let ticket = match ticket(client, req, ui, &ask)? {
            Ok(ticket) => ticket,
            Err(NoTicket::End(end)) => return Ok(end),
            Err(NoTicket::Unfit(why)) => match restart::offer(client, req, ui, &state, why)? {
                Err(end) => return Ok(end),
                Ok(anew) => {
                    started |= anew;
                    continue;
                }
            },
        };
        ui.host_codecs(ticket.codecs);
        if no_common_codec(&decoders, ticket.codecs) {
            ui.status(Status::NoCodec);
            return Ok(Outcome::Failed);
        }
        // After the ticket: a stream another device holds is refused above.
        if let Some(codec) = locked {
            match restart::offer(client, req, ui, &state, Status::CodecLocked(codec))? {
                Err(end) => return Ok(end),
                Ok(anew) => started |= anew,
            }
            continue;
        }
        let resumes = runs.is_some();
        if req.hdr && state.host.hdr && runs.is_some_and(|s| !s.hdr) {
            ui.status(Status::WithoutHdr);
            thread::sleep(req.notice_pause);
        }
        if let Some(name) = other {
            ui.status(Status::OtherGame(name));
            thread::sleep(req.notice_pause);
        }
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
                player.play(&ticket, req.hands, surface, &stream, stop, on_event)
            })
        } else {
            let end = player.play(&ticket, req.hands, surface, &stream, quit, on_event);
            (end, false)
        };
        if let End::Failed { exit, detail } = end {
            // Exit 2: no connection came.
            if resumes && exit == 2 && detail == RESUME_REFUSED {
                log::warn!("the resume was refused: {detail}");
                match restart::offer(client, req, ui, &state, Status::ResumeRefused)? {
                    Err(end) => return Ok(end),
                    Ok(anew) => started |= anew,
                }
                continue;
            }
            ui.status(Status::PlayFailed { exit, detail });
            return Ok(Outcome::Failed);
        }
        // Started for one game on Steam's surface: the host ends the
        // session with the game, which is no news.
        let over = started && state.host.stream_game && surface == Some(Surface::Bigpicture);
        if over && matches!(end, End::Host) {
            return Ok(Outcome::Stopped);
        }
        if let Some(outcome) = after(client, req, ui, end, signed_in)? {
            return Ok(outcome);
        }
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

//! The connect flow on its thread, as the screens see it: its status, its
//! questions as an overlay, and its end.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use podstage_client::ClientError;
use podstage_core::i18n::{close_at_host, code_sentence};
use podstage_core::ops::play::reader::SEE_HOST;
use podstage_proto::host::Sends;
use podstage_proto::{Code, Sid};
use podstage_sdlui::tr;
use podstage_sdlui::widgets::color;

use super::ask::{Restart, replies};
use super::games::Wanted;
use super::pc::{Key, refused};
use super::session::Local;
use super::{App, Ask, Msg, Overlay};
use crate::flow::{self, Outcome, Question, Reply, Request, Status};
use crate::play::Hands;

pub enum FlowEvent {
    Status(Status),
    Ask(Question, Sender<Reply>),
    Pick(Vec<String>, Sender<Option<String>>),
    Restart(Status, Option<String>, Sender<bool>),
    DecodeMs(f64),
    /// The host's codec mask of a ticket.
    HostCodecs(u32),
    Done(Result<Outcome, ClientError>),
}

/// The running flow of this client; one at a time.
pub struct FlowHandle {
    pub host: Key,
    pub sandbox: Sid,
    /// Events of an earlier flow are dropped, and with them its questions.
    id: u64,
    /// The user left: nothing more is asked or streamed.
    cancel: Arc<AtomicBool>,
    /// The client leaves: a running stream is stopped.
    quit: Arc<AtomicBool>,
    /// The window hides while `podstage-play` shows the stream.
    streaming: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// The longest a leaving client waits for its flows: the stream client gets
/// its SIGTERM and SIGKILL within it.
const END_WAIT: Duration = Duration::from_secs(5);
/// The longest detail of `podstage-play` shown.
const DETAIL_MAX: usize = 200;

fn flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn is_set(flag: &AtomicBool) -> bool {
    flag.load(Ordering::Acquire)
}

impl FlowHandle {
    pub fn streaming(&self) -> bool {
        is_set(&self.streaming)
    }

    /// Ends the flow without waiting; a stream it just opened is stopped.
    /// The thread is returned for [`wait`].
    fn cancel(self) -> Option<JoinHandle<()>> {
        self.cancel.store(true, Ordering::Release);
        self.quit.store(true, Ordering::Release);
        self.thread
    }
}

/// Waits for the threads of left flows, together a bounded time, so none
/// leaves a ticket file or a `podstage-play` behind.
pub(super) fn wait(threads: &mut Vec<JoinHandle<()>>) {
    let end = Instant::now() + END_WAIT;
    while threads.iter().any(|t| !t.is_finished()) && Instant::now() < end {
        thread::sleep(Duration::from_millis(20));
    }
    threads.clear();
}

struct Channel {
    tx: Sender<(Key, Msg)>,
    host: Key,
    id: u64,
    cancel: Arc<AtomicBool>,
    streaming: Arc<AtomicBool>,
}

impl Channel {
    fn send(&self, event: FlowEvent) {
        let _ = self.tx.send((self.host, Msg::Flow(self.id, event)));
    }
}

impl flow::Ui for Channel {
    fn status(&mut self, status: Status) {
        self.streaming
            .store(status == Status::Streaming, Ordering::Release);
        self.send(FlowEvent::Status(status));
    }

    fn ask(&mut self, question: Question) -> Reply {
        let (tx, rx) = mpsc::channel();
        self.send(FlowEvent::Ask(question, tx));
        // A question nobody answers any more (the page is gone) is a no.
        rx.recv().unwrap_or(Reply::No)
    }

    fn pick_resolution(&mut self, choices: Vec<String>) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        self.send(FlowEvent::Pick(choices, tx));
        rx.recv().ok().flatten()
    }

    fn restart(&mut self, why: &Status, game: Option<&str>) -> bool {
        // A resume refused at the handshake was announced as a stream: the
        // question needs the window back, and its page takes no event.
        self.streaming.store(false, Ordering::Release);
        let (tx, rx) = mpsc::channel();
        let game = game.map(str::to_owned);
        self.send(FlowEvent::Restart(why.clone(), game, tx));
        rx.recv().unwrap_or(false)
    }

    fn decode_ms(&mut self, ms: f64) {
        self.send(FlowEvent::DecodeMs(ms));
    }

    fn host_codecs(&mut self, mask: u32) {
        self.send(FlowEvent::HostCodecs(mask));
    }

    fn cancelled(&self) -> bool {
        is_set(&self.cancel)
    }
}

/// `podstage-play`'s details when the stream's first connection is turned
/// away (113, no route) or gets no answer (110, timed out). The service on
/// the same PC answered just before, so its firewall does that.
const BLOCKED: [&str; 2] = [
    "stage RTSP handshake failed (113)",
    "stage RTSP handshake failed (110)",
];

/// The sentence of a flow status; empty for one without a line.
pub fn status_text(lang: &str, sandbox: &Sid, status: &Status) -> (String, color::Color) {
    let muted = color::SECONDARY;
    let error = color::DANGER;
    match status {
        Status::Starting => (tr(lang, "Starting the session ...", &[]), muted),
        Status::LoggingIn => (tr(lang, "Starting the Steam login ...", &[]), muted),
        Status::Connecting => (tr(lang, "Connecting to the stream ...", &[]), muted),
        Status::Streaming => (String::new(), muted),
        Status::Blocked(code) => (blocker_text(lang, *code, ""), color::DANGER),
        Status::CloseAtHost => (close_at_host(lang), error),
        Status::InUse(device) => (
            tr(
                lang,
                "{sandbox} is in use by {device}. Disconnect there first.",
                &[("sandbox", sandbox.as_str()), ("device", device)],
            ),
            error,
        ),
        Status::StartFailed(detail) => (
            format!(
                "{}\n{}",
                tr(lang, "The session did not start.", &[]),
                said(lang, detail)
            ),
            error,
        ),
        Status::Refused(detail) => (
            tr(
                lang,
                "The host refused: {detail}",
                &[("detail", &said(lang, detail))],
            ),
            error,
        ),
        Status::SessionEnded => (tr(lang, "The session ended on the host.", &[]), error),
        Status::FinishingLogin => (tr(lang, "Signed in? Starting your library ...", &[]), muted),
        Status::NotSignedIn => (tr(lang, "Steam is not signed in yet.", &[]), muted),
        Status::Stopping => (tr(lang, "Stopping the session ...", &[]), muted),
        Status::NoPlayer => (
            tr(
                lang,
                "{name} is missing. Put it beside the client or in PATH.",
                &[("name", crate::play::BINARY)],
            ),
            error,
        ),
        Status::NoCodec => (super::stream::no_codec_text(lang), error),
        Status::OtherCodec(codec) => (
            tr(
                lang,
                "The running stream uses {codec}: connecting with it.",
                &[("codec", codec.label())],
            ),
            muted,
        ),
        Status::OtherGame(name) => (
            tr(lang, "{name} is running.", &[("name", name.as_str())]),
            muted,
        ),
        Status::WithoutHdr => (
            tr(
                lang,
                "The running session streams without HDR: connecting without it.",
                &[],
            ),
            muted,
        ),
        Status::CodecLocked(codec) => (
            tr(
                lang,
                "This device cannot decode the running {codec} stream. End the session to change the codec.",
                &[("codec", codec.label())],
            ),
            error,
        ),
        Status::ResumeRefused => (
            tr(
                lang,
                "The running stream does not fit this client. End the session and connect again.",
                &[],
            ),
            error,
        ),
        Status::OtherRange => (
            tr(
                lang,
                "The running session streams HDR, which this device does not show or has off. End the session and connect again.",
                &[],
            ),
            error,
        ),
        Status::Beside(note) => super::session::beside::text(lang, sandbox, note),
        Status::PlayFailed { exit, detail } => {
            let mut text = format!(
                "{} ({exit})",
                tr(lang, "The stream ended with an error.", &[])
            );
            // Exit 2 names why no connection came; the other details are
            // for the log.
            if *exit == 2 {
                text = format!("{text}\n{}", clean(detail));
                if BLOCKED.contains(&detail.as_str()) {
                    let why = tr(
                        lang,
                        "The firewall of the PC keeps the stream out. Setup on that PC opens the ports.",
                        &[],
                    );
                    text = format!("{text}\n{why}");
                }
            } else if *exit == crate::play::UNSEALED {
                let why = tr(
                    lang,
                    "The stream came without the encryption the host promised: something in the network between the two changed it. Try another network.",
                    &[],
                );
                text = format!("{text}\n{why}");
            } else if *exit == crate::play::NO_HDR {
                let why = tr(
                    lang,
                    "HDR does not reach this screen. Set HDR to Off under Stream and connect again.",
                    &[],
                );
                text = format!("{text}\n{why}");
            }
            (text, error)
        }
    }
}

/// Another program's text as it may be shown: no control characters, at most
/// [`DETAIL_MAX`] characters.
fn clean(detail: &str) -> String {
    detail
        .chars()
        .filter(|c| !c.is_control())
        .take(DETAIL_MAX)
        .collect()
}

/// The catalog sentence of `code`, else the host's detail or the code.
/// The host's detail as it is, but its stand-in for one a device that only
/// plays does not read in the page's language.
fn said(lang: &str, detail: &str) -> String {
    if detail == SEE_HOST {
        tr(lang, "The log on the host names the reason.", &[])
    } else {
        detail.to_owned()
    }
}

pub(super) fn blocker_text(lang: &str, code: Code, detail: &str) -> String {
    code_sentence(lang, code).unwrap_or_else(|| {
        if detail.is_empty() {
            code.as_str().to_owned()
        } else {
            detail.to_owned()
        }
    })
}

impl App {
    /// A flow of this client runs for `sandbox` of `host`.
    pub(super) fn busy_with(&self, host: Key, sandbox: &Sid) -> bool {
        self.busy_on(host) == Some(sandbox)
    }

    /// The sandbox of `host` a flow of this client runs for.
    pub(super) fn busy_on(&self, host: Key) -> Option<&Sid> {
        let flow = self.flow.as_ref().filter(|f| f.host == host);
        flow.map(|f| &f.sandbox)
    }

    /// Runs the connect flow of `sandbox` on a thread, for `game` if it was
    /// pressed; its host is the one used last. Nothing while one runs.
    pub(super) fn connect(&mut self, host: Key, sandbox: Sid, login: bool, game: Option<Wanted>) {
        self.run_flow(host, sandbox, login, game, None);
    }

    /// The same with `beside` for a stream beside the device that plays,
    /// sending that.
    pub(super) fn run_flow(
        &mut self,
        host: Key,
        sandbox: Sid,
        login: bool,
        game: Option<Wanted>,
        beside: Option<Sends>,
    ) {
        let Some(pc) = self.pc(host) else { return };
        let (base, client) = (pc.base.clone(), pc.client.clone());
        let Some(client) = client.filter(|_| self.flow.is_none()) else {
            return;
        };
        self.used(host);
        let stream = self.state.stream_of(&base);
        let request = Request {
            sandbox: sandbox.clone(),
            login,
            game: game.as_ref().and_then(|g| g.id.clone()),
            beside,
            mode: stream.mode(&self.env.mode),
            fps_millihz: stream.fps_millihz(self.env.fps_millihz),
            hdr: stream.hdr && self.env.hdr,
            hands: Hands {
                pointer: self.state.pointer,
                steam: self.state.steam_button.0,
                controller: self.state.controller,
            },
            stream,
            retry_pause: flow::RETRY_PAUSE.min(self.env.pause * 4),
            notice_pause: flow::NOTICE.min(self.env.pause * 20),
            login_settle: flow::LOGIN_SETTLE.min(self.env.pause * 20),
            login_poll: flow::LOGIN_POLL.min(self.env.pause * 10),
        };
        if let Some(pc) = self.pc_mut(host) {
            let local = Local {
                login,
                game,
                ..Local::default()
            };
            pc.local.insert(sandbox.clone(), local);
        }
        let (cancel, quit, streaming) = (flag(), flag(), flag());
        let mut player = self.env.player.clone();
        player.lang = self.pc(host).map(|pc| self.lang_of(pc).to_owned());
        self.flows += 1;
        let id = self.flows;
        let mut ui = Channel {
            tx: self.tx.clone(),
            host,
            id,
            cancel: cancel.clone(),
            streaming: streaming.clone(),
        };
        let stop = quit.clone();
        let thread = thread::Builder::new()
            .name("connect".to_owned())
            .spawn(move || {
                let end = flow::connect(&client, &player, &request, &mut ui, &stop);
                ui.streaming.store(false, Ordering::Release);
                ui.send(FlowEvent::Done(end));
            });
        match thread {
            Ok(thread) => {
                self.flow = Some(FlowHandle {
                    host,
                    sandbox,
                    id,
                    cancel,
                    quit,
                    streaming,
                    thread: Some(thread),
                });
            }
            Err(e) => log::error!("no thread to connect with: {e}"),
        }
    }

    /// The user left the flow: the screens are free for the next one at
    /// once, whatever call it still waits on.
    pub(super) fn cancel_flow(&mut self) {
        if let Some(flow) = self.flow.take() {
            if let Some(pc) = self.pc_mut(flow.host) {
                pc.local.entry(flow.sandbox.clone()).or_default().status = None;
                pc.polled_ms = None;
            }
            self.left.retain(|t| !t.is_finished());
            self.left.extend(flow.cancel());
        }
    }

    pub(super) fn flow_event(&mut self, host: Key, id: u64, event: FlowEvent) {
        let current = self.flow.as_ref().filter(|f| f.id == id);
        let Some(sandbox) = current.map(|f| f.sandbox.clone()) else {
            return;
        };
        let Some(pc) = self.pc_mut(host) else { return };
        match event {
            FlowEvent::Status(status) => {
                if let Status::PlayFailed { exit, detail } = &status {
                    log::warn!("podstage-play ended with {exit}: {}", clean(detail));
                }
                pc.set_status(&sandbox, status);
                pc.polled_ms = None;
            }
            FlowEvent::Ask(question, reply) => self.open(Overlay::Ask(Ask::Blocker {
                // A question starts on No: its yes closes a Steam or forces
                // a start.
                focus: replies(&question).len() - 1,
                question,
                reply,
            })),
            FlowEvent::Pick(choices, reply) => self.open(Overlay::Ask(Ask::Resolution {
                choices,
                reply,
                focus: 0,
            })),
            FlowEvent::Restart(why, game, reply) => {
                let ask = Ask::Restart(Restart::new(why, game, reply));
                self.open(Overlay::Ask(ask));
            }
            FlowEvent::DecodeMs(ms) => {
                pc.local.entry(sandbox).or_default().decode_ms = Some(ms);
            }
            FlowEvent::HostCodecs(mask) => {
                let base = pc.base.clone();
                let stream = self.state.stream_mut(&base);
                if stream.host_codecs != mask {
                    stream.host_codecs = mask;
                    self.save();
                }
            }
            FlowEvent::Done(end) => self.flow_done(host, &sandbox, end),
        }
    }

    fn flow_done(&mut self, host: Key, sandbox: &Sid, end: Result<Outcome, ClientError>) {
        self.flow = None;
        if matches!(self.overlay, Some(Overlay::Ask(_))) {
            self.close_overlay();
        }
        let over = matches!(
            end,
            Ok(Outcome::Returned | Outcome::Ended | Outcome::Stopped)
        );
        let text = match &end {
            Err(e @ (ClientError::OtherCert(_) | ClientError::NoTls(_))) => refused(self.lang(), e),
            Err(e) => e.to_string(),
            Ok(_) => String::new(),
        };
        let Some(pc) = self.pc_mut(host) else { return };
        pc.polled_ms = None;
        let local = pc.local.entry(sandbox.clone()).or_default();
        match end {
            Ok(outcome) => {
                local.returned = outcome == Outcome::Returned;
                // A session that does not fit this client runs on: no failed
                // start.
                local.failed = matches!(outcome, Outcome::Failed | Outcome::Blocked)
                    && !local.status.as_ref().is_some_and(Status::unfit);
                if matches!(outcome, Outcome::Stopped | Outcome::Cancelled) {
                    local.status = None;
                }
                // A regular session needed no continue after all.
                if outcome == Outcome::Returned && local.status == Some(Status::FinishingLogin) {
                    local.status = None;
                }
            }
            Err(e) => {
                local.failed = true;
                local.status = Some(Status::Refused(text));
                // The sandbox has lost the game: the next try is without it.
                if matches!(&e, ClientError::Api(e) if e.code == Code::Invalid) {
                    local.game = None;
                }
                self.failed(host, &e);
            }
        }
        // An offer waits for the end of a flow.
        self.check_version();
        if over {
            self.back_to_games(host, sandbox);
        }
    }
}

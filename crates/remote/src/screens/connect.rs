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
use podstage_proto::{Code, Sid};
use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, Bind, Frame, Hints, tr};

use super::{App, Ask, Msg, Overlay, dialog, step};
use crate::flow::{self, Outcome, Question, Reply, Request, Status};

pub enum FlowEvent {
    Status(Status),
    Ask(Question, Sender<Reply>),
    Pick(Vec<String>, Sender<Option<String>>),
    DecodeMs(f64),
    /// The host's codec mask of a ticket.
    HostCodecs(u32),
    Done(Result<Outcome, ClientError>),
}

/// The running flow of this client; one at a time.
pub struct FlowHandle {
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

    pub(super) fn sandbox(&self) -> &Sid {
        &self.sandbox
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
    tx: Sender<(u64, Msg)>,
    epoch: u64,
    id: u64,
    cancel: Arc<AtomicBool>,
    streaming: Arc<AtomicBool>,
}

impl Channel {
    fn send(&self, event: FlowEvent) {
        let _ = self.tx.send((self.epoch, Msg::Flow(self.id, event)));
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
        Status::PlayFailed { exit, detail } => {
            let mut text = format!(
                "{} ({exit})",
                tr(lang, "The stream ended with an error.", &[])
            );
            // Exit 2 names why no connection came; the other details are
            // for the log.
            if *exit == 2 {
                text = format!("{text}\n{}", clean(detail));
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
    /// A flow of this client runs for `sandbox`.
    pub(super) fn busy_with(&self, sandbox: &Sid) -> bool {
        self.flow.as_ref().is_some_and(|f| &f.sandbox == sandbox)
    }

    /// Runs the connect flow of `sandbox` on a thread. Nothing while one
    /// runs.
    pub(super) fn connect(&mut self, sandbox: Sid, login: bool) {
        let Some(client) = self.client() else { return };
        if self.flow.is_some() {
            return;
        }
        let stream = self.state.stream_of(&self.state.host);
        let request = Request {
            sandbox: sandbox.clone(),
            login,
            mode: stream.mode(&self.env.mode),
            fps_millihz: stream.fps_millihz(self.env.fps_millihz),
            pointer: self.state.pointer_of(sandbox.as_str()),
            stream,
            retry_pause: flow::RETRY_PAUSE.min(self.env.pause * 4),
            notice_pause: flow::NOTICE.min(self.env.pause * 20),
            login_settle: flow::LOGIN_SETTLE.min(self.env.pause * 20),
            login_poll: flow::LOGIN_POLL.min(self.env.pause * 10),
        };
        let local = self.local.entry(sandbox.clone()).or_default();
        local.status = None;
        local.failed = false;
        local.returned = false;
        local.gone = false;
        local.login = login;
        local.decode_ms = None;
        let (cancel, quit, streaming) = (flag(), flag(), flag());
        let player = self.env.player.clone();
        let (tx, epoch) = (self.tx.clone(), self.epoch);
        self.flows += 1;
        let id = self.flows;
        let mut ui = Channel {
            tx,
            epoch,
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
            self.local.entry(flow.sandbox.clone()).or_default().status = None;
            self.polled_ms = None;
            self.left.retain(|t| !t.is_finished());
            self.left.extend(flow.cancel());
        }
    }

    pub(super) fn set_status(&mut self, sandbox: &Sid, status: Status) {
        self.local.entry(sandbox.clone()).or_default().status = Some(status);
    }

    pub(super) fn flow_event(&mut self, id: u64, event: FlowEvent) {
        let current = self.flow.as_ref().filter(|f| f.id == id);
        let Some(sandbox) = current.map(|f| f.sandbox.clone()) else {
            return;
        };
        match event {
            FlowEvent::Status(status) => {
                if let Status::PlayFailed { exit, detail } = &status {
                    log::warn!("podstage-play ended with {exit}: {}", clean(detail));
                }
                self.set_status(&sandbox, status);
                self.polled_ms = None;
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
            FlowEvent::DecodeMs(ms) => {
                self.local.entry(sandbox).or_default().decode_ms = Some(ms);
            }
            FlowEvent::HostCodecs(mask) => {
                let host = self.state.host.clone();
                let stream = self.state.stream_mut(&host);
                if stream.host_codecs != mask {
                    stream.host_codecs = mask;
                    self.save();
                }
            }
            FlowEvent::Done(end) => self.flow_done(&sandbox, end),
        }
    }

    fn flow_done(&mut self, sandbox: &Sid, end: Result<Outcome, ClientError>) {
        self.flow = None;
        if matches!(self.overlay, Some(Overlay::Ask(_))) {
            self.close_overlay();
        }
        self.polled_ms = None;
        let local = self.local.entry(sandbox.clone()).or_default();
        match end {
            Ok(outcome) => {
                local.returned = outcome == Outcome::Returned;
                // A session that does not fit this client runs on: no failed
                // start.
                local.failed = matches!(outcome, Outcome::Failed | Outcome::Blocked)
                    && local.status != Some(Status::ResumeRefused);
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
                local.status = Some(Status::Refused(e.to_string()));
                self.failed(&e);
            }
        }
        // An offer waits for the end of a flow.
        self.check_version();
    }

    pub(super) fn on_ask(&mut self, a: &Action) {
        let Some(Overlay::Ask(ask)) = &mut self.overlay else {
            return;
        };
        match ask {
            Ask::Blocker {
                question,
                reply,
                focus,
            } => {
                let answers = replies(question);
                step(focus, answers.len(), a);
                let picked = match a {
                    Action::Confirm => answers.get(*focus).copied(),
                    Action::Back => Some(Reply::No),
                    _ => None,
                };
                if let Some(picked) = picked {
                    let _ = reply.send(picked);
                    self.close_overlay();
                }
            }
            Ask::Resolution {
                choices,
                reply,
                focus,
            } => {
                step(focus, choices.len() + 1, a);
                let picked = match a {
                    Action::Confirm => Some(choices.get(*focus).cloned()),
                    Action::Back => Some(None),
                    _ => None,
                };
                if let Some(picked) = picked {
                    let _ = reply.send(picked);
                    self.close_overlay();
                }
            }
        }
    }

    pub(super) fn view_ask(&self, ask: &Ask, f: &mut Frame) {
        let lang = self.lang();
        let (title, text, labels, focus) = match ask {
            Ask::Blocker {
                question, focus, ..
            } => {
                let title = match question.code {
                    Code::DesktopSteam | Code::DesktopSteamAccount if question.yes => {
                        tr(lang, "Close desktop Steam?", &[])
                    }
                    _ => tr(lang, "Start anyway?", &[]),
                };
                let labels = replies(question)
                    .iter()
                    .map(|r| match r {
                        Reply::Yes => tr(lang, "Yes", &[]),
                        Reply::Always => tr(lang, "Always close", &[]),
                        Reply::LeaveOut => tr(lang, "Start without the taken-over games", &[]),
                        Reply::No => tr(lang, "No", &[]),
                    })
                    .collect::<Vec<_>>();
                let text = if question.yes {
                    blocker_text(lang, question.code, "")
                } else {
                    close_at_host(lang)
                };
                (title, text, labels, *focus)
            }
            Ask::Resolution { choices, focus, .. } => {
                let mut labels = choices.clone();
                labels.push(tr(lang, "Cancel", &[]));
                (
                    tr(lang, "Resolution", &[]),
                    blocker_text(lang, Code::ResolutionNeeded, ""),
                    labels,
                    *focus,
                )
            }
        };
        dialog(f, &title, &[(text, color::TEXT)], &labels, focus, false);
    }

    /// Back answers no, or cancels the resolution.
    pub(super) fn ask_hints(&self, ask: &Ask, h: Hints) -> Hints {
        let lang = self.lang();
        let back = match ask {
            Ask::Blocker { .. } => tr(lang, "No", &[]),
            Ask::Resolution { .. } => tr(lang, "Cancel", &[]),
        };
        h.on(Bind::Confirm, tr(lang, "Select", &[]))
            .on(Bind::Back, back)
    }
}

/// The answers a question offers, in the order shown; no is last.
fn replies(question: &Question) -> Vec<Reply> {
    let mut all = Vec::new();
    if question.yes {
        all.push(Reply::Yes);
    }
    if question.always {
        all.push(Reply::Always);
    }
    if question.leave_out {
        all.push(Reply::LeaveOut);
    }
    all.push(Reply::No);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_question_offers_no_last() {
        let mut q = Question {
            code: Code::DesktopSteamAccount,
            yes: true,
            always: false,
            leave_out: true,
        };
        assert_eq!(replies(&q), vec![Reply::Yes, Reply::LeaveOut, Reply::No]);
        q.yes = false;
        assert_eq!(replies(&q), vec![Reply::LeaveOut, Reply::No]);
    }
}

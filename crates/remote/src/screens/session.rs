//! The session screen of one sandbox (F-CLT-05): one main action per state,
//! the preview, the surface switch, Stop on a hold, and what
//! runs beside the session.

use podstage_core::i18n::blocker_sentence;
use podstage_proto::api::{
    GameNotice, Hint, JobKind, JobState, PlaySandbox, SandboxPatch, SessionEntry, State, Surface,
};
use podstage_proto::host::Sends;
use podstage_proto::{Code, Sid};
use podstage_sdlui::input::Button as Pad;
use podstage_sdlui::widgets::{Image, color};
use podstage_sdlui::{Action, tr};

use super::connect::{blocker_text, status_text};
use super::games::{Games, Wanted};
use super::pc::Key;
use super::{App, Msg, Page, step};
use crate::flow::{self, Status};

pub(super) mod beside;
mod view;

/// Blockers a streamed login cannot clear.
const LOGIN_GATES: [Code; 4] = [
    Code::ImageMissing,
    Code::OtherSession,
    Code::MaxSessions,
    Code::Busy,
];

/// What this client knows of a sandbox beside the host's state.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Local {
    pub status: Option<Status>,
    /// The last own flow failed.
    pub failed: bool,
    /// Came back from a stream; the session runs on.
    pub returned: bool,
    /// The session was seen ended with `status` still shown; while a flow
    /// of this client runs, in the last state it saw.
    pub gone: bool,
    /// The flow is Steam's sign-in.
    pub login: bool,
    /// The game the flow was pressed for in the list of games.
    pub game: Option<Wanted>,
    /// The decode time of the last second streamed, ms.
    pub decode_ms: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A flow of this client runs.
    Busy,
    /// Another surface starts it.
    Starting,
    Running,
    Returned,
    Error,
    Blocked,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Start,
    Connect,
    Retry,
    CheckAgain,
    Login,
    ViewOther(Sid),
    Cancel,
}

/// A start or login job of `sandbox` runs, or its session is reserved.
pub(super) fn starting(state: &State, sandbox: &Sid) -> bool {
    let job = state.jobs.iter().any(|j| {
        j.sandbox.as_ref() == Some(sandbox)
            && j.state == JobState::Running
            && matches!(j.kind, JobKind::PlayStart | JobKind::PlayLogin)
    });
    job || state.sessions.iter().any(|s| {
        s.sandbox.as_ref() == Some(sandbox)
            && s.status == podstage_proto::api::SessionStatus::Reserved
    })
}

/// The state of the session screen and its main action. A blocker that
/// takes answers is asked at the start and does not block.
pub fn screen_for(
    state: &State,
    sandbox: &PlaySandbox,
    local: &Local,
    busy: bool,
) -> (Kind, Option<Do>) {
    let name = &sandbox.name;
    if busy {
        return (Kind::Busy, Some(Do::Cancel));
    }
    if starting(state, name) {
        return (Kind::Starting, None);
    }
    if flow::runs(state, name) {
        return match (local.failed, local.returned) {
            (true, _) => (Kind::Error, Some(Do::Retry)),
            (false, true) => (Kind::Returned, Some(Do::Connect)),
            (false, false) => (Kind::Running, Some(Do::Connect)),
        };
    }
    if local.failed {
        return (Kind::Error, Some(Do::Retry));
    }
    let blocked: Vec<Code> = sandbox
        .blockers
        .iter()
        .filter(|b| b.answers.is_empty())
        .map(|b| b.code)
        .collect();
    if blocked.is_empty() {
        return (Kind::Ready, Some(Do::Start));
    }
    let login = blocked
        .iter()
        .any(|c| matches!(c, Code::NoLogin | Code::NotSetUp));
    if login && !blocked.iter().any(|c| LOGIN_GATES.contains(c)) {
        return (Kind::Blocked, Some(Do::Login));
    }
    let full = blocked
        .iter()
        .any(|c| matches!(c, Code::OtherSession | Code::MaxSessions));
    let other = state
        .sessions
        .iter()
        .filter_map(|s| s.sandbox.as_ref())
        .find(|s| *s != name && state.sandboxes.iter().any(|b| &b.name == *s && b.allowed));
    match other.filter(|_| full) {
        Some(other) => (Kind::Blocked, Some(Do::ViewOther(other.clone()))),
        None => (Kind::Blocked, Some(Do::CheckAgain)),
    }
}

/// A button of the session screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Main(Do),
    /// Streams beside the device that plays, once its player agrees.
    Beside(Sends),
    Surface,
    Back,
}

pub struct Session {
    pub host: Key,
    pub sandbox: Sid,
    pub focus: usize,
    pub preview: Option<Image>,
    /// The list of games it was opened from: Back and the end of a stream
    /// lead there.
    pub(super) games: Option<Box<Games>>,
}

impl Session {
    pub fn new(host: Key, sandbox: Sid) -> Session {
        Session {
            host,
            sandbox,
            focus: 0,
            preview: None,
            games: None,
        }
    }
}

/// One line per refused game, per game whose saves sync elsewhere, and for
/// a LAN the session could not join.
pub fn notices(lang: &str, entry: &SessionEntry) -> Vec<String> {
    let line = |key_refused: bool, n: &GameNotice| {
        let holder = n
            .holder
            .as_ref()
            .map_or_else(|| tr(lang, "another session", &[]), Sid::to_string);
        let args = [("name", n.name.as_str()), ("holder", holder.as_str())];
        if key_refused {
            tr(
                lang,
                "{name} not started: its prefix is in use by {holder}.",
                &args,
            )
        } else {
            tr(
                lang,
                "{name} runs without save sync: its saves sync in {holder}.",
                &args,
            )
        }
    };
    // None: it was not to join a LAN, which is no fault.
    let lan = (entry.lan == Some(false)).then(|| {
        tr(
            lang,
            "LAN games do not find this session. The host's log names the cause.",
            &[],
        )
    });
    entry
        .refused
        .iter()
        .map(|n| line(true, n))
        .chain(entry.saves_elsewhere.iter().map(|n| line(false, n)))
        .chain(lan)
        .collect()
}

/// The stream's figures and the one hint that names the part that falls
/// behind: the host's, else this device's (decode time over the frame time).
pub fn quality_lines(
    lang: &str,
    entry: &SessionEntry,
    decode_ms: Option<f64>,
    fps: u32,
) -> Vec<String> {
    let mut lines = Vec::new();
    let one = |v: Option<f64>| v.map_or_else(|| "-".to_owned(), |v| format!("{v:.0}"));
    if let Some(q) = &entry.quality {
        lines.push(tr(
            lang,
            "{fps} fps, {mbit} Mbit/s, round trip {rtt} ms, loss {loss} %",
            &[
                ("fps", &format!("{:.0}", q.fps)),
                ("mbit", &format!("{:.1}", q.bitrate_kbps / 1000.0)),
                ("rtt", &one(q.round_trip_ms)),
                ("loss", &one(q.loss_percent)),
            ],
        ));
    }
    let host = entry.quality.as_ref().and_then(|q| q.hint);
    match host {
        Some(Hint::Host) => lines.push(tr(lang, "The host GPU cannot keep up.", &[])),
        _ if decode_ms.is_some_and(|ms| ms > 1000.0 / f64::from(fps.max(1))) => {
            lines.push(tr(lang, "This device decodes too slowly.", &[]));
        }
        _ => {}
    }
    lines
}

/// What runs on the desktop beside the session.
fn desktop_lines(lang: &str, entry: &SessionEntry) -> Vec<String> {
    let mut lines = Vec::new();
    if entry.desktop_steam {
        lines.push(tr(
            lang,
            "Desktop Steam uses the same account: restart it after the session.",
            &[],
        ));
    }
    for name in &entry.desktop_games {
        lines.push(tr(
            lang,
            "{name} also runs on the desktop. Quit one side.",
            &[("name", name)],
        ));
    }
    lines
}

impl App {
    pub(super) fn sandbox(&self, sid: &Sid) -> Option<&PlaySandbox> {
        self.host()
            .state
            .as_ref()?
            .sandboxes
            .iter()
            .find(|s| &s.name == sid && s.allowed)
    }

    fn entry_of(&self, sid: &Sid) -> Option<&SessionEntry> {
        self.host()
            .state
            .as_ref()?
            .sessions
            .iter()
            .find(|s| !s.foreign && s.sandbox.as_ref() == Some(sid))
    }

    /// The buttons of the session screen, top to bottom.
    pub fn rows(&self, sid: &Sid) -> Vec<Row> {
        let mut rows = Vec::new();
        let pc = self.host();
        if let (Some(state), Some(sandbox)) = (&pc.state, self.sandbox(sid)) {
            let local = pc.local.get(sid).cloned().unwrap_or_default();
            let (_, main) = screen_for(state, sandbox, &local, self.busy_with(pc.key, sid));
            rows.extend(main.map(Row::Main));
            if self.joins(sid).is_some() {
                rows.extend([Sends::Watch, Sends::Pads].map(Row::Beside));
            }
            // A setting of the sandbox: a device that only plays starts it
            // as it is.
            if sandbox.steam && self.manages() {
                rows.push(Row::Surface);
            }
        }
        rows.push(Row::Back);
        rows
    }

    /// The session runs and no flow of this client does: Stop is offered.
    pub(super) fn stoppable(&self, sid: &Sid) -> bool {
        let pc = self.host();
        !self.busy_with(pc.key, sid) && pc.runs(sid)
    }

    /// Whether `row` takes a press: the surface switch not while locked.
    pub fn row_enabled(&self, sid: &Sid, row: &Row) -> bool {
        match row {
            Row::Surface => !self.surface_locked(sid),
            Row::Main(_) | Row::Beside(_) | Row::Back => true,
        }
    }

    /// Whether mouse and keyboard pass now and from the next start. Now is
    /// the running session's own value, which its streamer read at the
    /// start, else the host's; the next start takes the host's
    /// `host.mouse_keyboard`. None before the first state.
    fn mouse_keyboard(&self, sid: &Sid) -> Option<(bool, bool)> {
        let next = self.host().state.as_ref()?.host.mouse_keyboard;
        let now = self.entry_of(sid).and_then(|e| e.mouse_keyboard);
        Some((now.unwrap_or(next), next))
    }

    /// The surface switch is read at the next start: locked while the
    /// session runs or starts.
    pub(super) fn surface_locked(&self, sid: &Sid) -> bool {
        let pc = self.host();
        self.busy_with(pc.key, sid)
            || pc
                .state
                .as_ref()
                .is_none_or(|s| flow::runs(s, sid) || starting(s, sid))
    }

    pub(super) fn on_session(&mut self, a: &Action) {
        let Page::Session(page) = &self.page else {
            return;
        };
        let (host, sid, mut focus) = (page.host, page.sandbox.clone(), page.focus);
        let rows = self.rows(&sid);
        focus = focus.min(rows.len() - 1);
        step(&mut focus, rows.len(), a);
        if let Page::Session(page) = &mut self.page {
            page.focus = focus;
        }
        match a {
            Action::Confirm => {
                if let Some(row) = rows.get(focus) {
                    self.press(host, &sid, row.clone());
                }
            }
            Action::Back => self.leave_session(),
            Action::Hold(Pad::Y) if self.stoppable(&sid) => self.stop(host, &sid),
            _ => {}
        }
    }

    /// Leaves the session page for the one it was opened from; a flow runs
    /// for its session only.
    pub(super) fn leave_session(&mut self) {
        self.cancel_flow();
        let games = match &mut self.page {
            Page::Session(page) => page.games.take(),
            _ => None,
        };
        match games {
            Some(games) => self.open_games(*games),
            None => self.show_tiles(),
        }
    }

    /// A stream of `sandbox` ended: one started from the list leads back to
    /// it. What kept one from starting is on the page of the session.
    pub(super) fn back_to_games(&mut self, host: Key, sandbox: &Sid) {
        if let Page::Session(page) = &self.page
            && (page.host, &page.sandbox) == (host, sandbox)
            && page.games.is_some()
        {
            self.leave_session();
        }
    }

    fn press(&mut self, host: Key, sid: &Sid, row: Row) {
        match row {
            Row::Back => self.leave_session(),
            Row::Surface => self.switch_surface(host, sid),
            Row::Beside(sends) => self.run_flow(host, sid.clone(), false, None, Some(sends)),
            Row::Main(action) => match action {
                Do::Start | Do::Connect => self.connect(host, sid.clone(), false, None),
                Do::Retry => {
                    let last = self.host().local.get(sid).cloned().unwrap_or_default();
                    self.connect(host, sid.clone(), last.login, last.game);
                }
                Do::Login => self.connect(host, sid.clone(), true, None),
                Do::CheckAgain => self.poll_soon(host),
                Do::ViewOther(other) => self.go(Page::Session(Session::new(host, other))),
                Do::Cancel => self.cancel_flow(),
            },
        }
    }

    fn switch_surface(&mut self, host: Key, sid: &Sid) {
        let client = self.host().client.clone();
        let (Some(client), Some(sandbox)) = (client, self.sandbox(sid)) else {
            return;
        };
        if self.surface_locked(sid) {
            return;
        }
        let surface = match sandbox.surface {
            Surface::Podstage => Surface::Bigpicture,
            _ => Surface::Podstage,
        };
        let (sid, patch) = (
            sid.clone(),
            SandboxPatch {
                surface: Some(surface),
                ..SandboxPatch::default()
            },
        );
        self.ask(host, move || {
            let done = client.sandboxes_patch(sid.as_str(), &patch).map(drop);
            Msg::Patched(sid, done)
        });
    }

    fn stop(&mut self, host: Key, sid: &Sid) {
        let Some(pc) = self.pc_mut(host) else { return };
        let Some(client) = pc.client.clone() else {
            return;
        };
        pc.set_status(sid, Status::Stopping);
        let sid = sid.clone();
        self.ask(host, move || {
            let done = flow::stop(&client, &sid);
            Msg::Stopped(sid, done)
        });
    }

    pub(super) fn stopped(
        &mut self,
        host: Key,
        sid: &Sid,
        result: Result<(), podstage_client::ClientError>,
    ) {
        let Some(pc) = self.pc_mut(host) else { return };
        pc.polled_ms = None;
        let local = pc.local.entry(sid.clone()).or_default();
        local.returned = false;
        match result {
            Ok(()) => local.status = None,
            Err(e) => {
                local.status = Some(Status::Refused(e.to_string()));
                self.failed(host, &e);
            }
        }
    }

    /// The lines below the title, each with its ink, what needs an answer
    /// first: the flow's status (a failure's reason), what blocks the
    /// start, the warnings, that mouse and keyboard are off, then the game
    /// and the figures. The column cuts at its bottom, so the order decides
    /// what stays.
    pub fn session_lines(&self, sid: &Sid) -> Vec<(String, color::Color)> {
        let lang = self.lang();
        let mut lines = Vec::new();
        let pc = self.host();
        let local = pc.local.get(sid).cloned().unwrap_or_default();
        let status = local.status.as_ref();
        if let Some(status) = status.filter(|s| !self.plays_again(sid, s)) {
            let (text, ink) = status_text(lang, sid, status);
            lines.extend(text.lines().map(|l| (l.to_owned(), ink)));
        }
        // A sandbox this device may not open any more keeps the line that
        // says so.
        let (Some(state), Some(sandbox)) = (&pc.state, self.sandbox(sid)) else {
            return lines;
        };
        let (kind, _) = screen_for(state, sandbox, &local, self.busy_with(pc.key, sid));
        lines.extend(self.joins_line(sid, local.status.as_ref()));
        if kind == Kind::Busy {
            let line = local.game.and_then(|game| game.line);
            lines.extend(line.map(|l| (l, color::TEXT)));
        }
        if kind == Kind::Blocked {
            lines.extend(
                sandbox
                    .blockers
                    .iter()
                    .filter(|b| b.answers.is_empty())
                    .map(|b| {
                        let text = blocker_sentence(lang, b)
                            .unwrap_or_else(|| blocker_text(lang, b.code, &b.detail));
                        (text, color::WARNING)
                    }),
            );
        }
        let entry = self.entry_of(sid);
        if let Some(entry) = entry {
            let warnings = desktop_lines(lang, entry)
                .into_iter()
                .chain(notices(lang, entry));
            lines.extend(warnings.map(|l| (l, color::DANGER)));
        }
        if let Some(line) = self
            .mouse_keyboard(sid)
            .and_then(|(now, next)| mouse_keyboard_line(lang, now, next))
        {
            lines.push((line, color::SECONDARY));
        }
        if kind == Kind::Returned {
            lines.push((
                tr(lang, "The session keeps running.", &[]),
                color::SECONDARY,
            ));
        }
        match entry {
            Some(entry) => {
                let game = entry
                    .game
                    .as_ref()
                    .map_or_else(|| tr(lang, "No game running", &[]), |g| g.name.clone());
                lines.push((game, color::TEXT));
                let quality = quality_lines(lang, entry, local.decode_ms, self.env.mode.fps);
                lines.extend(quality.into_iter().map(|l| (l, color::SECONDARY)));
            }
            None => lines.push((
                tr(
                    lang,
                    "Resolution: {value}",
                    &[("value", &resolution(sandbox))],
                ),
                color::SECONDARY,
            )),
        }
        lines
    }

    /// The picture of `page`'s session: its own, else the one its tile
    /// showed.
    pub fn session_preview<'a>(&'a self, page: &'a Session) -> Option<&'a Image> {
        page.preview
            .as_ref()
            .or_else(|| self.host().previews.get(&page.sandbox))
    }
}

/// That mouse and keyboard are off, or turn off: `now` whether they pass in
/// the session, `next` from its next start.
fn mouse_keyboard_line(lang: &str, now: bool, next: bool) -> Option<String> {
    Some(match (now, next) {
        (false, false) => tr(lang, "Mouse and keyboard are off on the host.", &[]),
        (false, true) => tr(
            lang,
            "Mouse and keyboard are off until the session restarts.",
            &[],
        ),
        (true, false) => tr(
            lang,
            "Mouse and keyboard turn off when the session restarts.",
            &[],
        ),
        (true, true) => return None,
    })
}

/// The resolution of a sandbox as its tile page names it; one that follows
/// its client is `Auto`.
fn resolution(sandbox: &PlaySandbox) -> String {
    if sandbox.dynamic_resolution {
        "Auto".to_owned()
    } else {
        sandbox.resolution.clone()
    }
}

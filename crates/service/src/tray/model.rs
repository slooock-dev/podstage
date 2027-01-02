//! The tray's picture of one `State`: icon state, tooltip and menu. A pure
//! function of its inputs; nothing here talks to D-Bus or to the core.
//!
//! An entry that needs an answer from the person (a start gate, the
//! sandboxes of a device to allow, a name for a new device, Quit while
//! something runs) opens the web UI on its page as a local session; it never
//! asks inside the menu. Start, Stop, Quit, the login switch and the allow
//! of a device while there is one sandbox to give are routes of the contract: the model
//! names the route and its body, and the one way into the route table runs
//! it (`Shared::call_local`). No entry starts a program other than the
//! browser.

use podstage_core::i18n::tr;
use podstage_proto::Sid;
use podstage_proto::api::{
    JobState, PendingPairing, PlayStatus, SessionEntry, SessionStatus, State, Surface, WebPage,
};
use podstage_proto::host::StreamPhase;
use serde_json::{Value, json};

use super::events::Streams;
use super::{ALLOW, INVITE, LOGIN_START, OPEN, PAIR, QUIT, SESSION, SHOW_PROBLEMS, START, STOP};

/// The mark's state: a shape at the bottom right of the icon. Attention
/// outranks running. Whether the host is asked to draw attention to the
/// item is [`TrayModel::urgent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconState {
    Idle,
    Running,
    Attention,
}

/// The line of a Moonlight pairing that waits, address first (the name is
/// the client's choice): tooltip and notice.
pub(super) fn pairing_line(p: &PendingPairing, lang: &str) -> String {
    tr(
        lang,
        "{address} (name: {name}): Moonlight device waiting for a PIN",
        &[("name", &pairing_name(p, lang)), ("address", &p.address)],
    )
}

fn pairing_name(p: &PendingPairing, lang: &str) -> String {
    if p.name.is_empty() {
        tr(lang, "Unnamed device", &[])
    } else {
        format!("\"{}\"", p.name)
    }
}

/// What an entry does when it is chosen.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// The route `route` of the contract, as the local caller, with `body`.
    Call { route: &'static str, body: Value },
    /// The access request of this id let in by `devices.allow`, to play in
    /// this sandbox.
    Allow { request: String, sandbox: Sid },
    /// The web UI in the browser as a local session, on the page (the
    /// first page for None).
    Open(Option<WebPage>),
    /// The Sessions page on the tab of this sandbox.
    Session(Sid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Item,
    /// A disabled line of text.
    Status,
    Separator,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    /// Stable across states: the action id, with its argument after a
    /// colon. A click names the entry by it, so a click on a menu built
    /// from an older state still reaches the entry it was made on.
    pub key: String,
    pub label: String,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub action: Option<Action>,
    pub children: Vec<Entry>,
}

impl Entry {
    fn item(key: impl Into<String>, label: String, action: Option<Action>) -> Entry {
        Entry {
            kind: Kind::Item,
            key: key.into(),
            label,
            enabled: action.is_some(),
            checked: None,
            action,
            children: Vec::new(),
        }
    }

    fn status(key: String, label: String) -> Entry {
        Entry {
            kind: Kind::Status,
            enabled: false,
            ..Entry::item(key, label, None)
        }
    }

    fn separator(key: &str) -> Entry {
        Entry {
            kind: Kind::Separator,
            ..Entry::item(key, String::new(), None)
        }
    }

    /// The entry with `key` in this entry's tree.
    pub fn find(&self, key: &str) -> Option<&Entry> {
        if self.key == key {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(key))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrayModel {
    pub icon: IconState,
    /// Something waits for a reaction now (a device asking, a pairing):
    /// the item is `NeedsAttention`, which hosts animate until it ends.
    pub urgent: bool,
    pub tooltip: String,
    pub entries: Vec<Entry>,
}

impl TrayModel {
    /// The entry with `key`, submenus included.
    pub fn find(&self, key: &str) -> Option<&Entry> {
        self.entries.iter().find_map(|e| e.find(key))
    }
}

/// What the tray reads besides `State`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extras {
    /// Checks of the last doctor run that fail.
    pub fails: u32,
    /// Checks of the last doctor run that warn.
    pub warns: u32,
    /// Devices waiting for an answer.
    pub requests: Vec<PendingDevice>,
    /// The Moonlight pairings that wait for a PIN.
    pub pairing: Vec<PendingPairing>,
    /// The head waits for the session image to be built.
    pub no_image: bool,
    /// The last build of this version's session image failed.
    pub image_failed: bool,
    /// Login start is `tray`.
    pub login_tray: bool,
    /// The status lines carry fps and Mbit/s, and a line the host's CPU,
    /// GPU and VRAM (`app.tray_load`).
    pub load: bool,
    /// The unasked notices are off (`app.notifications`).
    pub quiet: bool,
    /// The streams of the running sessions, None before the companion's
    /// first look; for the notices.
    pub streams: Option<Streams>,
    /// The head serves.
    pub head_up: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDevice {
    pub id: String,
    pub name: String,
    pub address: String,
    /// The number the device shows, for the person to compare.
    pub check: u32,
    /// It is another podstage that asks for the devices of this one.
    pub handover: bool,
}

/// A session or a job runs: Quit then opens the quit dialog instead of
/// stopping the service.
pub fn busy(state: &State) -> bool {
    !state.sessions.is_empty() || state.jobs.iter().any(|j| j.state == JobState::Running)
}

/// The sessions of this version with their sandbox, running or reserved.
fn live(state: &State) -> impl Iterator<Item = (&Sid, &SessionEntry)> {
    state
        .sessions
        .iter()
        .filter(|s| !s.foreign)
        .filter_map(|s| s.sandbox.as_ref().map(|sid| (sid, s)))
}

/// A job holds the sandbox's lane: a start or a stop is under way.
fn lane_busy(state: &State, sid: &Sid) -> bool {
    state
        .jobs
        .iter()
        .any(|j| j.state == JobState::Running && j.sandbox.as_ref() == Some(sid))
}

/// A session of an older version runs: every start is refused, and it is
/// never stopped from here.
fn foreign(state: &State) -> bool {
    state.sessions.iter().any(|s| s.foreign)
}

/// The name of the device that holds a stream of `s`, while one connects
/// or streams: in the grace nobody is connected.
fn streaming_device(s: &SessionEntry) -> Option<&str> {
    let stream = s.stream.as_ref()?;
    matches!(
        stream.state.known(),
        Some(StreamPhase::Starting | StreamPhase::Streaming)
    )
    .then_some(stream.device.as_deref())
    .flatten()
}

/// The line of a session: its sandbox, the podstage surface (Big Picture is
/// the default and stays unnamed), the streaming device, its game, then
/// with `load` the stream's fps (else the game's) and Mbit/s.
fn session_line(sid: &Sid, s: &SessionEntry, load: bool, lang: &str) -> String {
    if s.status == SessionStatus::Reserved {
        return tr(lang, "Starting {name} …", &[("name", sid.as_str())]);
    }
    let mut parts = vec![sid.to_string()];
    if s.surface == Some(Surface::Podstage) {
        parts.push(tr(lang, "podstage (without Steam)", &[]));
    }
    parts.push(
        streaming_device(s)
            .map(str::to_owned)
            .unwrap_or_else(|| tr(lang, "no device", &[])),
    );
    parts.extend(s.game.as_ref().map(|g| g.name.clone()));
    if load {
        let quality = s.quality.as_ref();
        let fps = quality
            .map(|q| q.fps)
            .or_else(|| s.perf.as_ref().and_then(|p| p.fps));
        parts.extend(fps.map(|f| format!("{f:.0} fps")));
        parts.extend(quality.map(|q| format!("{:.1} Mbit/s", q.bitrate_kbps / 1000.0)));
    }
    parts.retain(|p| !p.is_empty());
    format!("● {}", parts.join(" · "))
}

/// The host's load, sampled while a session runs: CPU, GPU and VRAM.
fn load_line(state: &State) -> Option<String> {
    let host = state.host.load.as_ref()?;
    let gpu = host.gpu.as_ref();
    let mut parts = Vec::new();
    parts.extend(host.cpu_percent.map(|c| format!("CPU {c:.0} %")));
    parts.extend(gpu.and_then(|g| g.percent).map(|g| format!("GPU {g:.0} %")));
    if let Some((used, total)) = gpu.and_then(|g| g.vram_used_mb.zip(g.vram_total_mb)) {
        let gb = |mb: u64| mb as f64 / 1024.0;
        parts.push(format!("VRAM {:.1}/{:.1} GB", gb(used), gb(total)));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The top entries: one per session of this version, which opens its tab,
/// one for any session of an older version, `○ stopped` when none runs,
/// then with `load` the host's load.
fn status_entries(state: &State, load: bool, lang: &str) -> Vec<Entry> {
    let mut lines: Vec<Entry> = live(state)
        .map(|(sid, s)| {
            Entry::item(
                format!("{SESSION}:{sid}"),
                session_line(sid, s, load, lang),
                Some(Action::Session(sid.clone())),
            )
        })
        .collect();
    if foreign(state) {
        let text = tr(lang, "A session of an older version is running", &[]);
        lines.push(Entry::status(
            "status:foreign".to_owned(),
            format!("● {text}"),
        ));
    }
    if lines.is_empty() {
        lines.push(Entry::status(
            "status:0".to_owned(),
            tr(lang, "○ stopped", &[]),
        ));
    }
    if let Some(line) = load.then(|| load_line(state)).flatten() {
        lines.push(Entry::status("load".to_owned(), line));
    }
    lines
}

/// The line for a session image whose build failed.
pub fn image_failed(lang: &str) -> String {
    tr(lang, "Setup needed: building the session image failed", &[])
}

pub fn model(state: &State, extras: &Extras, lang: &str) -> TrayModel {
    let problems = tr(
        lang,
        "Setup: {n} problem(s)",
        &[("n", &(extras.fails + extras.warns).to_string())],
    );
    // A missing image and a failed build stand for their failed check: the
    // line says what to do.
    let setup = if extras.image_failed {
        Some(image_failed(lang))
    } else {
        extras.no_image.then(|| {
            tr(
                lang,
                "Setup needed: the session image is missing or outdated",
                &[],
            )
        })
    };
    // Why the icon shows the attention mark, in the order of priority: a
    // device asking, a pairing waiting, the missing image, then failed
    // checks. Warnings only show the Setup entry.
    let attention = if let Some(first) = extras.requests.first() {
        let name = [("name", first.name.as_str())];
        Some(if first.handover {
            tr(
                lang,
                "podstage on '{name}' asks for the devices of this PC.",
                &name,
            )
        } else {
            tr(lang, "Device '{name}' asks for access.", &name)
        })
    } else if let Some(first) = extras.pairing.first() {
        Some(pairing_line(first, lang))
    } else if setup.is_some() {
        setup.clone()
    } else if extras.fails > 0 {
        Some(problems.clone())
    } else {
        None
    };
    let urgent = !extras.requests.is_empty() || !extras.pairing.is_empty();
    let icon = if attention.is_some() {
        IconState::Attention
    } else if state.sessions.is_empty() {
        IconState::Idle
    } else {
        IconState::Running
    };

    let mut entries = status_entries(state, extras.load, lang);
    let mut tip = vec![tr(lang, "podstage", &[])];
    tip.extend(entries.iter().map(|e| e.label.clone()));
    tip.extend(attention);

    if setup.is_some() || extras.fails + extras.warns > 0 {
        entries.push(Entry::item(
            SHOW_PROBLEMS,
            setup.unwrap_or(problems),
            Some(Action::Open(Some(WebPage::Setup))),
        ));
    }
    entries.push(Entry::separator("sep:1"));
    let asked = entries.len();
    for r in &extras.requests {
        entries.push(allow_entry(state, r, lang));
    }
    for p in &extras.pairing {
        entries.push(Entry::item(
            format!("{PAIR}:{}", p.request),
            tr(
                lang,
                "{address} (name: {name}): enter pairing PIN …",
                &[("name", &pairing_name(p, lang)), ("address", &p.address)],
            ),
            Some(Action::Open(Some(WebPage::Devices))),
        ));
    }
    if entries.len() > asked {
        entries.push(Entry::separator("sep:requests"));
    }
    entries.push(start_entry(state, lang));
    for (sid, _) in live(state) {
        let mut stop = Entry::item(
            format!("{STOP}:{sid}"),
            tr(lang, "Stop {name}", &[("name", sid.as_str())]),
            Some(Action::Call {
                route: "play.stop",
                body: json!({ "sandbox": sid.as_str() }),
            }),
        );
        stop.enabled = !lane_busy(state, sid);
        entries.push(stop);
    }
    entries.push(Entry::separator("sep:2"));
    entries.push(Entry::item(
        OPEN,
        tr(lang, "Open podstage", &[]),
        Some(Action::Open(None)),
    ));
    entries.push(Entry::item(
        INVITE,
        tr(lang, "Add device …", &[]),
        Some(Action::Open(Some(WebPage::Devices))),
    ));
    let mut login = Entry::item(
        LOGIN_START,
        tr(lang, "Start at login", &[]),
        Some(Action::Call {
            route: "settings.patch",
            body: json!({ "app": { "login_start": if extras.login_tray { "off" } else { "tray" } } }),
        }),
    );
    login.checked = Some(extras.login_tray);
    entries.push(login);
    entries.push(Entry::separator("sep:3"));
    entries.push(Entry::item(QUIT, tr(lang, "Quit", &[]), Some(quit(state))));
    TrayModel {
        icon,
        urgent,
        tooltip: tip.join("\n"),
        entries,
    }
}

/// Quit stops the service through `settings.quit` while nothing runs;
/// otherwise it opens the quit dialog. The route decides again at the
/// moment of the call: a session that started since this state was read
/// is refused there, and the dialog opens then.
pub fn quit(state: &State) -> Action {
    if busy(state) {
        Action::Open(Some(WebPage::Quit))
    } else {
        Action::Call {
            route: "settings.quit",
            body: json!({}),
        }
    }
}

/// The entry of a device that asks for access. With exactly one sandbox a
/// click lets it in to play there, so the label carries the number to
/// compare; otherwise the sandboxes are a question for the Devices page. The
/// key names the request, never the device: two may ask under one name, and
/// a click on an older menu must not let the other one in. Another podstage
/// is always a question for the Devices page, which says what it gets.
fn allow_entry(state: &State, r: &PendingDevice, lang: &str) -> Entry {
    let key = format!("{ALLOW}:{}", r.id);
    if r.handover {
        return Entry::item(
            key,
            tr(
                lang,
                "Hand the devices over to '{name}' …",
                &[("name", &r.name)],
            ),
            Some(Action::Open(Some(WebPage::Devices))),
        );
    }
    match state.sandboxes.as_slice() {
        [only] => Entry::item(
            key,
            tr(
                lang,
                "Allow device '{name}' if it shows {check}",
                &[("name", &r.name), ("check", &r.check.to_string())],
            ),
            Some(Action::Allow {
                request: r.id.clone(),
                sandbox: only.name.clone(),
            }),
        ),
        _ => Entry::item(
            key,
            tr(lang, "Allow device '{name}' …", &[("name", &r.name)]),
            Some(Action::Open(Some(WebPage::Devices))),
        ),
    }
}

/// The submenu of the sandboxes that do not run. A sandbox whose start gate
/// holds a blocker needs an answer: its entry opens the Sessions page. So
/// does every entry while a session of an older version runs; that page says
/// how to stop it.
fn start_entry(state: &State, lang: &str) -> Entry {
    let children: Vec<Entry> = state
        .sandboxes
        .iter()
        .filter(|s| matches!(s.status, PlayStatus::Ready | PlayStatus::Blocked))
        .map(|s| {
            let action = if s.blockers.is_empty() && !foreign(state) {
                Action::Call {
                    route: "play.start",
                    body: json!({ "sandbox": s.name.as_str() }),
                }
            } else {
                Action::Open(Some(WebPage::Session))
            };
            let mut e = Entry::item(
                format!("{START}:{}", s.name),
                s.name.to_string(),
                Some(action),
            );
            e.enabled = !lane_busy(state, &s.name);
            e
        })
        .collect();
    let mut start = Entry::item(START, tr(lang, "Start", &[]), None);
    start.enabled = children.iter().any(|c| c.enabled);
    start.children = children;
    start
}

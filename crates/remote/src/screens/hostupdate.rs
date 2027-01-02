//! *Update this PC* (F-CLT-15): the host looks for a release, installs it
//! and restarts, all by itself; this screen asks, shows its job and waits
//! until it answers again. Only for a device that manages the PC, and only
//! after a press: nothing here looks by itself. The PC's own way back is its
//! own too: leaving the screen stops nothing.

use std::time::{Duration, Instant};

use podstage_client::{Client, ClientError};
use podstage_proto::Code;
use podstage_proto::api::{UpdateFailed, UpdateInfo, UpdateInstall};
use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, Bind, Frame, Hints, Id, tr};

use super::pc::{Key, Pc, refused};
use super::{App, Msg, Overlay, dialog, step};

/// How long the PC is waited for after it handed over: its watcher gives
/// the new version two minutes and then starts the old one again.
const WAIT: Duration = Duration::from_secs(240);
/// How long one look may take.
const LOOK: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Looking,
    /// What the release server said, and the question if it can be
    /// installed.
    Found(UpdateInfo),
    /// The PC's job, in its words.
    Working(String),
    /// It restarts.
    Waiting,
    /// It answers as this version.
    Done(String),
    Failed(String),
}

pub struct HostUpdate {
    pub(super) host: Key,
    pub phase: Phase,
    pub focus: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Update,
    Close,
}

impl HostUpdate {
    pub fn new(host: Key, phase: Phase) -> HostUpdate {
        HostUpdate {
            host,
            phase,
            focus: 0,
        }
    }

    fn choices(&self) -> Vec<Choice> {
        match &self.phase {
            Phase::Found(info) if info.install => vec![Choice::Update, Choice::Close],
            _ => vec![Choice::Close],
        }
    }

    pub(super) fn point(&mut self, id: Id) {
        self.focus = id.min(self.choices().len() - 1);
    }
}

/// How it ended.
pub(crate) enum End {
    /// The PC answers as this version.
    Runs(String),
    /// It went back to the version before.
    Back(UpdateFailed),
    /// It was not heard of again.
    Silent,
    Refused(ClientError),
}

pub(crate) enum Event {
    Found(Result<UpdateInfo, ClientError>),
    Step(String),
    Restarts,
    Ended(End),
}

impl App {
    /// `pc` may be updated from here, as far as this device knows.
    pub(super) fn can_update(&self, pc: &Pc) -> bool {
        pc.manages() && pc.fits() && !pc.silent && pc.client.is_some()
    }

    /// Asks host `key` whether there is a newer release.
    pub(super) fn open_host_update(&mut self, key: Key) {
        let Some(client) = self.pc(key).and_then(|pc| pc.client.clone()) else {
            return;
        };
        self.open(Overlay::HostUpdate(HostUpdate::new(key, Phase::Looking)));
        self.ask(key, move || {
            Msg::HostUpdate(Event::Found(client.setup_update()))
        });
    }

    /// The person said yes to `version`.
    fn start_host_update(&mut self, version: String) {
        let Some(Overlay::HostUpdate(page)) = &mut self.overlay else {
            return;
        };
        page.phase = Phase::Working(String::new());
        page.focus = 0;
        let key = page.host;
        self.generation += 1;
        let Some(client) = self.pc(key).and_then(|pc| pc.client.clone()) else {
            return;
        };
        let pause = self.env.pause;
        self.spawn(key, move |tx, tag| {
            let send = |event| {
                let _ = tx.send((tag, Msg::HostUpdate(event)));
            };
            let end = run(&client, version, pause, &send);
            send(Event::Ended(end));
        });
    }

    pub(super) fn host_update_event(&mut self, from: Key, event: Event) {
        let lang = self.lang().to_owned();
        let Some(Overlay::HostUpdate(page)) = &mut self.overlay else {
            return;
        };
        if page.host != from {
            return;
        }
        page.phase = match event {
            Event::Found(Ok(info)) => Phase::Found(info),
            Event::Found(Err(e)) | Event::Ended(End::Refused(e)) => {
                Phase::Failed(no_update(&lang, &e))
            }
            Event::Step(text) => Phase::Working(text),
            Event::Restarts => Phase::Waiting,
            Event::Ended(End::Runs(version)) => Phase::Done(version),
            Event::Ended(End::Back(failed)) => {
                let what = tr(
                    &lang,
                    "podstage did not change to version {version}.",
                    &[("version", &failed.version)],
                );
                Phase::Failed(format!("{what} {}", tr(&lang, &failed.why, &[])))
            }
            Event::Ended(End::Silent) => Phase::Failed(tr(
                &lang,
                "The PC does not answer. Look at it there: the version before starts again by itself if the new one does not.",
                &[],
            )),
        };
        page.focus = 0;
        let ended = matches!(page.phase, Phase::Done(_) | Phase::Failed(_));
        self.generation += 1;
        if ended {
            // Its version, which may be another than this client's now.
            self.ask_hello(from);
            self.poll_soon(from);
        }
    }

    pub(super) fn on_host_update(&mut self, a: &Action) {
        let Some(Overlay::HostUpdate(page)) = &mut self.overlay else {
            return;
        };
        let choices = page.choices();
        step(&mut page.focus, choices.len(), a);
        let picked = match a {
            Action::Confirm => choices.get(page.focus).copied(),
            Action::Back => Some(Choice::Close),
            _ => None,
        };
        match (picked, &page.phase) {
            (Some(Choice::Update), Phase::Found(info)) => {
                let version = info.latest.clone();
                self.start_host_update(version);
            }
            (Some(Choice::Close), _) => {
                self.close_overlay();
                self.check_version();
            }
            _ => {}
        }
    }

    pub(super) fn host_update_hints(&self, page: &HostUpdate, h: Hints) -> Hints {
        let lang = self.lang();
        let back = match page.phase {
            Phase::Found(ref info) if info.install => tr(lang, "Cancel", &[]),
            _ => tr(lang, "Close", &[]),
        };
        h.on(Bind::Confirm, tr(lang, "Select", &[]))
            .on(Bind::Back, back)
    }

    pub(super) fn view_host_update(&self, page: &HostUpdate, f: &mut Frame) {
        let lang = self.lang();
        let Some(pc) = self.pc(page.host) else { return };
        let name = self.pc_name(pc);
        let plain = |text: String| vec![(text, color::TEXT)];
        let lines = match &page.phase {
            Phase::Looking => plain(tr(lang, "Looking for a new version ...", &[])),
            Phase::Found(info) => found_lines(lang, info),
            Phase::Working(step) => vec![
                (
                    tr(lang, "The PC fetches the new version.", &[]),
                    color::TEXT,
                ),
                (tr(lang, step, &[]), color::SECONDARY),
            ],
            Phase::Waiting => vec![
                (tr(lang, "The PC restarts podstage.", &[]), color::TEXT),
                (
                    tr(
                        lang,
                        "If the new version does not start, the one before comes back by itself within a few minutes.",
                        &[],
                    ),
                    color::SECONDARY,
                ),
            ],
            Phase::Done(version) => plain(tr(
                lang,
                "{host} runs podstage {version} now.",
                &[("host", &name), ("version", version)],
            )),
            Phase::Failed(text) => vec![(text.clone(), color::DANGER)],
        };
        let labels: Vec<String> = page
            .choices()
            .iter()
            .map(|c| match c {
                Choice::Update => tr(lang, "Update now", &[]),
                Choice::Close if page.choices().len() > 1 => tr(lang, "Cancel", &[]),
                Choice::Close => tr(lang, "Close", &[]),
            })
            .collect();
        let title = tr(lang, "Update {host}", &[("host", &name)]);
        dialog(f, &title, &lines, &labels, page.focus, true);
    }
}

/// The PC's job and its restart, on a thread.
fn run(client: &Client, version: String, pause: Duration, send: &dyn Fn(Event)) -> End {
    let started = client.setup_update_install(&UpdateInstall {
        version: version.clone(),
    });
    let job = match started {
        Ok(job) => job,
        Err(e) => return End::Refused(e),
    };
    let mut shown = String::new();
    let done = client.wait_job(&job.job, &mut |job| {
        let text = job.progress.as_ref().map(|p| p.text.as_str());
        if let Some(text) = text.filter(|t| *t != shown) {
            shown = text.to_owned();
            send(Event::Step(shown.clone()));
        }
    });
    match done {
        // The service may be gone before the job's end was read, and the
        // one that answers then does not know the job.
        Ok(_) | Err(ClientError::Down(_)) => {}
        Err(ClientError::Api(e)) if e.code == Code::NotFound => {}
        Err(e) => return End::Refused(e),
    }
    send(Event::Restarts);
    let client = client.clone().with_timeout(LOOK);
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        if let Ok(now) = client.settings_service() {
            let update = now.update.unwrap_or_default();
            // Until then the PC may still go back.
            if now.version == version && update.running.is_none() {
                return End::Runs(version);
            }
            if let (None, Some(failed)) = (update.running, update.failed)
                && failed.version == version
            {
                return End::Back(failed);
            }
        }
        std::thread::sleep(pause);
    }
    End::Silent
}

/// Why the PC did not do it.
fn no_update(lang: &str, e: &ClientError) -> String {
    match e {
        ClientError::Api(e) if matches!(e.code, Code::UpdateBlocked | Code::UpdateFailed) => {
            tr(lang, &e.detail, &[])
        }
        e => refused(lang, e),
    }
}

fn found_lines(lang: &str, info: &UpdateInfo) -> Vec<(String, color::Color)> {
    let versions = [
        ("latest", info.latest.as_str()),
        ("current", info.current.as_str()),
    ];
    if !info.newer {
        let text = tr(lang, "podstage {current} is up to date.", &versions);
        return vec![(text, color::TEXT)];
    }
    let mut lines = vec![(
        tr(
            lang,
            "Version {latest} is available (installed: {current}).",
            &versions,
        ),
        color::TEXT,
    )];
    let more = if info.install {
        tr(
            lang,
            "The PC fetches it, checks it and restarts podstage. No session may run meanwhile.",
            &[],
        )
    } else {
        // An older PC gives no reason.
        let why = info.why.as_deref().map(|why| tr(lang, why, &[]) + " ");
        let by_hand = tr(lang, "Install the update by hand.", &[]);
        why.unwrap_or_default() + &by_hand
    };
    lines.push((more, color::SECONDARY));
    if info.install && info.image_rebuild {
        let text = tr(lang, "The update needs a new image build.", &[]);
        lines.push((text, color::SECONDARY));
    }
    lines
}

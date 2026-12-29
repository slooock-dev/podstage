//! The update offer (F-UPD-02, F-UPD-03): the host runs another version.
//! An offer may be postponed until the client restarts; a required update
//! (another API level) leaves only Update or Quit. Never while a flow runs:
//! the offer waits for its end.

use std::path::PathBuf;

use podstage_proto::api::API_LEVEL;
use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, Bind, Frame, Hints, Id, tr};

use super::{App, Msg, Overlay, Page, dialog, step};
use crate::state::ClientState;
use crate::update::{self, Decision, Install, UpdateError};

pub const OWN_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Ask,
    /// Downloading: percent once the size is known.
    Working(Option<u64>),
    Failed(String),
}

pub struct Prompt {
    pub version: String,
    pub required: bool,
    pub phase: Phase,
    pub focus: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Update,
    Later,
    Quit,
}

impl Prompt {
    fn choices(&self) -> Vec<Choice> {
        match self.phase {
            Phase::Working(_) => Vec::new(),
            _ if self.required => vec![Choice::Update, Choice::Quit],
            _ => vec![Choice::Update, Choice::Later],
        }
    }

    pub(super) fn point(&mut self, id: Id) {
        self.focus = id.min(self.choices().len().saturating_sub(1));
    }
}

pub(crate) enum UpdateEvent {
    Progress(u64, u64),
    /// The state as the install left it, and where `launch.sh` is.
    Done(Box<ClientState>, Result<PathBuf, UpdateError>),
}

impl App {
    /// What the host's hello means for this client.
    pub fn update_decision(&self) -> Decision {
        let Some(hello) = &self.hello else {
            return Decision::None;
        };
        match update::decide(OWN_VERSION, API_LEVEL, hello, &self.state) {
            Decision::Offer if self.postponed.as_deref() == Some(hello.version.as_str()) => {
                Decision::None
            }
            other => other,
        }
    }

    /// Opens the offer when there is one and nothing else is in the way:
    /// on the host's pages only, without a flow or another overlay.
    pub(super) fn check_version(&mut self) {
        let on_host = matches!(self.page, Page::Tiles(_) | Page::Session(_));
        if !on_host || self.flow.is_some() || self.overlay.is_some() {
            return;
        }
        let required = match self.update_decision() {
            Decision::None => return,
            Decision::Offer => false,
            Decision::Required => true,
        };
        self.open_update(required);
    }

    pub(super) fn open_update(&mut self, required: bool) {
        let Some(hello) = &self.hello else { return };
        let prompt = Prompt {
            version: hello.version.clone(),
            required,
            phase: Phase::Ask,
            focus: 0,
        };
        self.open(Overlay::Update(prompt));
    }

    /// The first hello call ended, answered or not: the client came up, so
    /// a fresh update stays. A host that does not answer must not roll back
    /// a working update.
    pub(super) fn confirm_update(&mut self) {
        if self.confirmed {
            return;
        }
        self.confirmed = true;
        update::confirm_started(
            &mut self.state,
            &self.env.dirs.state_file(),
            &self.env.dirs.data,
        );
    }

    fn run_update(&mut self) {
        let (Some(hello), Some(Overlay::Update(prompt))) = (self.hello.clone(), &mut self.overlay)
        else {
            return;
        };
        prompt.phase = Phase::Working(None);
        self.generation += 1;
        let state = self.state.clone();
        let base = self.state.host.clone();
        let runner = self.env.runner.clone();
        let (dir, state_path) = (self.env.dirs.data.clone(), self.env.dirs.state_file());
        self.spawn(move |tx, epoch| {
            let mut state = state;
            let send = |event| {
                let _ = tx.send((epoch, Msg::Update(event)));
            };
            let install = Install {
                dir: &dir,
                state_path: &state_path,
                runner: runner.as_ref(),
                link: update::hard_link,
            };
            let mut shown = None;
            let size = hello.client.as_ref().map_or(0, |c| c.size);
            let done = update::apply(&install, &hello, &mut state, &mut |new| {
                update::download(&base, new, size, &mut |done, total| {
                    let pct = (done * 100).checked_div(total);
                    if pct != shown {
                        shown = pct;
                        send(UpdateEvent::Progress(done, total));
                    }
                })
            });
            send(UpdateEvent::Done(Box::new(state), done));
        });
    }

    pub(super) fn update_event(&mut self, event: UpdateEvent) {
        let lang = self.lang().to_owned();
        match event {
            UpdateEvent::Progress(done, total) => {
                if let Some(Overlay::Update(prompt)) = &mut self.overlay {
                    prompt.phase = Phase::Working((done * 100).checked_div(total));
                }
            }
            UpdateEvent::Done(state, result) => {
                self.state.declined_versions = state.declined_versions;
                self.state.pending_version = state.pending_version;
                let text = match result {
                    Ok(launcher) => {
                        // `main` runs it once the window is gone.
                        self.exec = Some(launcher);
                        self.quit = true;
                        return;
                    }
                    Err(UpdateError::NoLauncher(path)) => {
                        log::warn!("{} is missing", path.display());
                        tr(
                            &lang,
                            "The update failed: launch.sh is missing. Start the downloaded client once.",
                            &[],
                        )
                    }
                    Err(e) => tr(
                        &lang,
                        "The update failed: {error}",
                        &[("error", &e.to_string())],
                    ),
                };
                if let Some(Overlay::Update(prompt)) = &mut self.overlay {
                    prompt.phase = Phase::Failed(text);
                    prompt.focus = 0;
                }
                self.generation += 1;
            }
        }
    }

    pub(super) fn on_update(&mut self, a: &Action) {
        let Some(Overlay::Update(prompt)) = &mut self.overlay else {
            return;
        };
        let choices = prompt.choices();
        step(&mut prompt.focus, choices.len(), a);
        let picked = match a {
            Action::Confirm => choices.get(prompt.focus).copied(),
            Action::Back => choices.last().copied(),
            _ => None,
        };
        match picked {
            Some(Choice::Update) => self.run_update(),
            Some(Choice::Later) => {
                self.postponed = Some(prompt.version.clone());
                self.close_overlay();
            }
            Some(Choice::Quit) => self.quit = true,
            None => {}
        }
    }

    fn choice_label(&self, prompt: &Prompt, choice: Choice) -> String {
        let lang = self.lang();
        match choice {
            Choice::Update if matches!(prompt.phase, Phase::Failed(_)) => {
                tr(lang, "Try again", &[])
            }
            Choice::Update => tr(lang, "Update now", &[]),
            Choice::Later => tr(lang, "Later", &[]),
            Choice::Quit => tr(lang, "Quit", &[]),
        }
    }

    /// Back picks the last choice; a running download takes neither.
    pub(super) fn update_hints(&self, prompt: &Prompt, h: Hints) -> Hints {
        match prompt.choices().last() {
            Some(last) => h
                .on(Bind::Confirm, tr(self.lang(), "Select", &[]))
                .on(Bind::Back, self.choice_label(prompt, *last)),
            None => h,
        }
    }

    pub(super) fn view_update(&self, prompt: &Prompt, f: &mut Frame) {
        let lang = self.lang();
        let version = prompt.version.as_str();
        let text = if prompt.required {
            tr(
                lang,
                "The host runs podstage {version}; this client ({own}) cannot work with it.",
                &[("version", version), ("own", OWN_VERSION)],
            )
        } else {
            tr(
                lang,
                "The host runs podstage {version}; this client is {own}.",
                &[("version", version), ("own", OWN_VERSION)],
            )
        };
        let line = match &prompt.phase {
            Phase::Ask => (String::new(), color::SECONDARY),
            Phase::Working(Some(pct)) => (
                tr(
                    lang,
                    "Downloading the update ... {pct} %",
                    &[("pct", &pct.to_string())],
                ),
                color::SECONDARY,
            ),
            Phase::Working(None) => (
                tr(lang, "Downloading the update ...", &[]),
                color::SECONDARY,
            ),
            Phase::Failed(text) => (text.clone(), color::DANGER),
        };
        let labels: Vec<String> = prompt
            .choices()
            .into_iter()
            .map(|c| self.choice_label(prompt, c))
            .collect();
        let title = tr(lang, "Update to {version}", &[("version", version)]);
        let lines = [(text, color::TEXT), line];
        dialog(f, &title, &lines, &labels, prompt.focus, true);
    }
}

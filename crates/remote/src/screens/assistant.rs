//! The first-run assistant (F-CLT-03): place the client, sign in (the
//! sign-in page), create the Steam shortcut. It makes no sandbox: its end
//! offers those of the host, or says that a device that only plays has none
//! yet. A client Steam started never shows it
//! ([`crate::args::start_mode`]): its shortcut step closes Steam.

mod answers;

use podstage_sdlui::theme::{CAPTION, S8, S12, S16, S24};
use podstage_sdlui::widgets::{Button as Widget, Text, color};
use podstage_sdlui::{Action, Bind, Frame, Hints, Id, Rect, line_height, tr};

use super::inbox::asked_state;
use super::{App, Msg, Page, actions, column, heading_at, left, page, paragraph, step};
use crate::setup::{self, PlaceError, Shortcut, ShortcutError, ShortcutJob};
use crate::{launchsh, shortcut};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Place,
    Host,
    Shortcut,
    Done,
}

const STEPS: [Step; 4] = [Step::Place, Step::Host, Step::Shortcut, Step::Done];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Retry,
    Create,
    Skip,
    StartSteam,
    Continue,
    Quit,
}

/// How the assistant ends, for the finish's sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Finish {
    #[default]
    Shortcut,
    Fallback,
    Skipped,
}

pub struct Assistant {
    pub step: Step,
    /// Finished steps and their line.
    pub lines: Vec<(Step, String)>,
    /// What the current step does or why it stopped.
    pub text: String,
    pub failed: bool,
    /// Details below the text: accounts left untouched.
    pub detail: Vec<String>,
    pub buttons: Vec<Button>,
    pub focus: usize,
    /// Host and code the sign-in step opens with.
    prefill: (String, String),
    /// Steam was closed for the shortcut: it is offered to start again.
    steam_closed: bool,
    finish: Finish,
}

pub(crate) enum SetupEvent {
    Placed(Result<setup::Placed, PlaceError>),
    /// The outcome and whether Steam ran before.
    Shortcut(Result<Shortcut, ShortcutError>, bool),
}

impl Assistant {
    fn set(&mut self, text: String, failed: bool, buttons: Vec<Button>) {
        self.text = text;
        self.failed = failed;
        self.buttons = buttons;
        self.focus = 0;
    }

    pub(super) fn point(&mut self, id: Id) {
        self.focus = id.min(self.buttons.len().saturating_sub(1));
    }
}

impl App {
    /// The assistant from its first step; `host` and `code` prefill the
    /// sign-in. A saved sign-in is kept unless either is given.
    pub(crate) fn open_assistant(&mut self, host: &str, code: &str) {
        let page = Assistant {
            step: Step::Place,
            lines: Vec::new(),
            text: String::new(),
            failed: false,
            detail: Vec::new(),
            buttons: Vec::new(),
            focus: 0,
            prefill: (host.to_owned(), code.to_owned()),
            steam_closed: false,
            finish: Finish::default(),
        };
        self.go(Page::Assistant(page));
        self.run_place();
    }

    fn assistant(&mut self) -> Option<&mut Assistant> {
        match &mut self.page {
            Page::Assistant(a) => Some(a),
            _ => None,
        }
    }

    /// Changes the buttons: a press on the old ones must not land on the
    /// new.
    fn assistant_set(&mut self, text: String, failed: bool, buttons: Vec<Button>) {
        if let Some(a) = self.assistant() {
            a.set(text, failed, buttons);
            a.detail.clear();
        }
        self.generation += 1;
    }

    fn step_done(&mut self, line: String) {
        let next = match self.assistant() {
            Some(a) => {
                a.lines.push((a.step, line));
                STEPS
                    .iter()
                    .skip_while(|s| **s != a.step)
                    .nth(1)
                    .copied()
                    .unwrap_or(Step::Done)
            }
            None => return,
        };
        self.enter(next);
    }

    fn enter(&mut self, step: Step) {
        if let Some(a) = self.assistant() {
            a.step = step;
        }
        match step {
            Step::Place => self.run_place(),
            Step::Host => self.run_host(),
            Step::Shortcut => self.offer_shortcut(),
            Step::Done => self.run_done(),
        }
    }

    fn run_place(&mut self) {
        let lang = self.lang().to_owned();
        self.assistant_set(tr(&lang, "Placing the client ...", &[]), false, Vec::new());
        let appimage = self.env.appimage.clone();
        let data = self.env.dirs.data.clone();
        let applications = self.env.applications.clone();
        self.call(move || {
            let placed = setup::place(appimage.as_deref(), &data, applications.as_deref());
            Msg::Setup(SetupEvent::Placed(placed))
        });
    }

    fn run_host(&mut self) {
        let lang = self.lang().to_owned();
        let Some(a) = self.assistant() else { return };
        let (host, code) = a.prefill.clone();
        if self.pcs[0].client.is_some() && host.is_empty() && code.is_empty() {
            let host = self.state.host.trim_start_matches("http://").to_owned();
            return self.step_done(tr(&lang, "Signed in to {host}", &[("host", &host)]));
        }
        if let Page::Assistant(a) = std::mem::replace(&mut self.page, Page::Missing(Vec::new())) {
            self.setup = Some(a);
        }
        self.open_host(&host, &code);
        if let Page::Host(page) = &mut self.page {
            page.can_leave = false;
        }
    }

    /// The sign-in of the assistant's host step landed.
    pub(super) fn resume_assistant(&mut self) -> bool {
        let Some(a) = self.setup.take() else {
            return false;
        };
        let lang = self.lang().to_owned();
        let host = self.state.host.trim_start_matches("http://").to_owned();
        self.go(Page::Assistant(a));
        self.step_done(tr(&lang, "Signed in to {host}", &[("host", &host)]));
        true
    }

    fn offer_shortcut(&mut self) {
        let lang = self.lang().to_owned();
        if !setup::placed(&self.env.dirs.data) {
            if let Some(a) = self.assistant() {
                a.finish = Finish::Skipped;
            }
            let line = tr(
                &lang,
                "Steam shortcut skipped: the client is not placed",
                &[],
            );
            return self.step_done(line);
        }
        let text = tr(&lang, "Steam is closed briefly for this.", &[]);
        self.assistant_set(
            text,
            false,
            vec![Button::Create, Button::Skip, Button::Quit],
        );
    }

    fn create_shortcut(&mut self) {
        let lang = self.lang().to_owned();
        let text = tr(&lang, "Closing Steam and writing the shortcut ...", &[]);
        self.assistant_set(text, false, Vec::new());
        let runner = self.env.runner.clone();
        let home = self.env.home.clone();
        let launcher = self.env.dirs.data.join(launchsh::NAME);
        let by_steam = self.env.by_steam;
        self.call(move || {
            let was_running = setup::steam_running(runner.as_ref());
            let job = ShortcutJob {
                runner: runner.as_ref(),
                home: &home,
                launcher: &launcher,
                by_steam,
                wait: setup::STEAM_WAIT,
                pause: std::time::Duration::from_millis(500),
            };
            // The press on Create is the consent: its text says Steam closes.
            let done = setup::create_shortcut(&job, &mut || true);
            Msg::Setup(SetupEvent::Shortcut(done, was_running))
        });
    }

    fn run_done(&mut self) {
        let lang = self.lang().to_owned();
        let Some(a) = self.assistant() else { return };
        let (finish, steam_closed) = (a.finish, a.steam_closed);
        let name = shortcut::NAME;
        let menu = self.env.applications.is_some();
        let text = match finish {
            Finish::Skipped if menu => tr(
                &lang,
                "Start podstage client from the application menu.",
                &[],
            ),
            Finish::Skipped => String::new(),
            Finish::Fallback => tr(
                &lang,
                "{name} is in Steam's library under Non-Steam.",
                &[("name", name)],
            ),
            Finish::Shortcut if menu => tr(
                &lang,
                "{name} is in Steam's library and the application menu.",
                &[("name", name)],
            ),
            Finish::Shortcut => tr(
                &lang,
                "Switch to Gaming Mode and start {name} from the library.",
                &[("name", name)],
            ),
        };
        let mut buttons = Vec::new();
        let last = &self.pcs[0];
        if let Some(client) = last.client.clone() {
            buttons.push(Button::Continue);
            // Whether there is a sandbox to play in, see `no_sandbox`.
            self.ask(last.key, move || asked_state(&client));
        }
        if steam_closed {
            buttons.push(Button::StartSteam);
        }
        buttons.push(Button::Quit);
        self.assistant_set(text, false, buttons);
    }

    pub(super) fn on_assistant(&mut self, act: &Action) {
        let Some(a) = self.assistant() else { return };
        step(&mut a.focus, a.buttons.len(), act);
        let pressed = match act {
            Action::Confirm => a.buttons.get(a.focus).copied(),
            _ => None,
        };
        let Some(button) = pressed else { return };
        let current = a.step;
        match button {
            Button::Retry => self.enter(current),
            Button::Create => self.create_shortcut(),
            Button::Skip => {
                if current == Step::Shortcut
                    && let Some(a) = self.assistant()
                {
                    a.finish = Finish::Skipped;
                }
                let next = STEPS
                    .iter()
                    .skip_while(|s| **s != current)
                    .nth(1)
                    .copied()
                    .unwrap_or(Step::Done);
                self.enter(next);
            }
            Button::StartSteam => {
                setup::start_steam(self.env.runner.as_ref());
                let lang = self.lang().to_owned();
                if let Some(a) = self.assistant() {
                    a.steam_closed = false;
                    a.buttons.retain(|b| *b != Button::StartSteam);
                    a.focus = 0;
                    a.detail = vec![tr(&lang, "Steam is starting.", &[])];
                }
                self.generation += 1;
            }
            Button::Continue => self.show_tiles(),
            Button::Quit => self.quit = true,
        }
    }

    pub(super) fn assistant_hints(&self, a: &Assistant, h: Hints) -> Hints {
        let lang = self.lang();
        if a.buttons.is_empty() {
            h
        } else {
            h.on(Bind::Confirm, tr(lang, "Select", &[]))
        }
    }

    /// One step per screen: the dots and its number, its title, what it
    /// does or why it stopped, its actions; the finished steps on the last.
    pub(super) fn view_assistant(&self, a: &Assistant, f: &mut Frame) {
        page(f, |f, top| self.assistant_column(a, f, top));
    }

    fn assistant_column(&self, a: &Assistant, f: &mut Frame, top: f32) -> f32 {
        let lang = self.lang();
        let at = STEPS.iter().position(|s| *s == a.step).unwrap_or(0);
        let caption = Text::caption(tr(
            lang,
            "Step {n} of {m}",
            &[
                ("n", &(at + 1).to_string()),
                ("m", &STEPS.len().to_string()),
            ],
        ));
        let (x, width) = (left(f), column(f));
        let row = line_height(CAPTION);
        let dots = f.step_dots(x, top + row / 2.0, STEPS.len(), at);
        f.text(Rect::new(x + dots + S12, top, 240.0, row), &caption);
        let title = match a.step {
            Step::Place => tr(lang, "Place the client", &[]),
            Step::Host => tr(lang, "Find the host and sign in", &[]),
            Step::Shortcut => tr(lang, "Create the Steam shortcut", &[]),
            Step::Done => tr(lang, "Done", &[]),
        };
        let mut y = heading_at(f, top + row + S16, &title);
        if a.step == Step::Place {
            // Where the client goes matters, but as a faint line.
            let dir = self.env.dirs.data.display().to_string();
            let line = Text::caption(dir).color(color::FAINT);
            f.text(Rect::new(x, y, width, row), &line);
            y += row + S8;
        }
        if a.step == Step::Done {
            for (_, line) in &a.lines {
                y = paragraph(f, y, line, color::SECONDARY);
            }
            if let Some(line) = self.no_sandbox() {
                y = paragraph(f, y, &line, color::WARNING);
            }
        }
        if a.failed {
            y += S8;
            y += f.notice(x, y, width, &a.text, color::DANGER) + S16;
        } else {
            y = paragraph(f, y, &a.text, color::TEXT);
        }
        for line in &a.detail {
            f.text(Rect::new(x, y, width, row), &Text::caption(line.clone()));
            y += row + S8 / 2.0;
        }
        let working = a.buttons.is_empty();
        if working {
            // The step works: a spinner until it ends.
            f.spinner(x + 20.0, y + S24, 20.0);
            y += 2.0 * S24 + S16;
        }
        // The first step forward is the primary; Skip and Quit are never
        // one.
        let primary = a
            .buttons
            .iter()
            .position(|b| !matches!(b, Button::Skip | Button::Quit));
        let buttons: Vec<Widget> = a
            .buttons
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let label = match b {
                    Button::Retry => tr(lang, "Try again", &[]),
                    Button::Create => tr(lang, "Create", &[]),
                    Button::Skip => tr(lang, "Skip", &[]),
                    Button::StartSteam => tr(lang, "Start Steam again", &[]),
                    Button::Continue => tr(lang, "Open the sandboxes", &[]),
                    Button::Quit => tr(lang, "Quit", &[]),
                };
                let w = Widget::new(label).focused(i == a.focus);
                if primary == Some(i) { w.primary() } else { w }
            })
            .collect();
        actions(f, y + S8, &buttons)
    }
}

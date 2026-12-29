//! The host does not answer (F-CLT-08): retries after 2, 4, 8, 8 ... s,
//! "Try now" at once, "Other host" leaves for the sign-in.

use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, Dir, Frame, Id, tr};

use super::{App, Overlay, dialog};

const RETRY_S: [u64; 4] = [2, 4, 8, 8];

pub enum Step {
    Retry,
    /// The countdown shows another number.
    Counted,
    Waiting,
}

pub struct Unreachable {
    pub focus: usize,
    attempt: usize,
    /// When the next try is due; none while one runs.
    due_ms: Option<u64>,
    shown_s: u64,
}

impl Unreachable {
    pub(super) fn new(now_ms: u64) -> Unreachable {
        let mut all = Unreachable {
            focus: 0,
            attempt: 0,
            due_ms: None,
            shown_s: 0,
        };
        all.failed(now_ms);
        all
    }

    /// The last try got no answer: count down to the next.
    pub(super) fn failed(&mut self, now_ms: u64) {
        let wait = RETRY_S[self.attempt.min(RETRY_S.len() - 1)];
        self.attempt += 1;
        self.due_ms = Some(now_ms + wait * 1000);
        self.shown_s = wait;
    }

    /// Seconds until the next try; none while one runs.
    pub fn seconds(&self) -> Option<u64> {
        self.due_ms.map(|_| self.shown_s)
    }

    pub(super) fn tick(&mut self, now_ms: u64) -> Step {
        let Some(due) = self.due_ms else {
            return Step::Waiting;
        };
        if now_ms >= due {
            self.due_ms = None;
            return Step::Retry;
        }
        let left = (due - now_ms).div_ceil(1000);
        if left == self.shown_s {
            return Step::Waiting;
        }
        self.shown_s = left;
        Step::Counted
    }

    pub(super) fn point(&mut self, id: Id) {
        self.focus = id.min(1);
    }
}

impl App {
    pub(super) fn on_unreachable(&mut self, a: &Action) {
        let Some(Overlay::Unreachable(page)) = &mut self.overlay else {
            return;
        };
        match a {
            Action::Move(Dir::Up) => page.focus = 0,
            Action::Move(Dir::Down) => page.focus = 1,
            Action::Confirm if page.focus == 1 => self.other_host(),
            // "Try now" while a try runs does nothing.
            Action::Confirm if page.due_ms.take().is_some() => self.ask_retry(),
            _ => {}
        }
    }

    pub(super) fn view_unreachable(&self, page: &Unreachable, f: &mut Frame) {
        let lang = self.lang();
        let host = self
            .hello
            .as_ref()
            .map_or(self.state.host.as_str(), |h| h.host.as_str());
        let text = match page.seconds() {
            Some(s) => tr(
                lang,
                "{host}, next try in {s} s",
                &[("host", host), ("s", &s.to_string())],
            ),
            None => tr(lang, "Trying ...", &[]),
        };
        let labels = [tr(lang, "Try now", &[]), tr(lang, "Other host", &[])];
        let title = tr(lang, "Host unreachable", &[]);
        dialog(f, &title, &[(text, color::TEXT)], &labels, page.focus, true);
    }
}

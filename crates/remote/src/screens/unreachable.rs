//! The host does not answer (F-CLT-08): retries after 2, 4, 8, 8 ... s,
//! "Try now" at once, "Other host" leaves for the sign-in, and "Wake up" is
//! there for a PC this device knows how to wake. With several hosts it
//! covers the pages of this one only, and "Back" leaves for the page of
//! all. A host that answers, but not as the one whose certificate is known,
//! waits here too, with a line that says so.

use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, Frame, Id, tr};

use super::{App, Overlay, dialog, step};

const RETRY_S: [u64; 4] = [2, 4, 8, 8];

pub enum Step {
    Retry,
    /// The countdown shows another number.
    Counted,
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Try,
    Wake,
    Leave,
}

pub struct Unreachable {
    pub focus: usize,
    picks: Vec<Pick>,
    attempt: usize,
    /// When the next try is due; none while one runs.
    due_ms: Option<u64>,
    shown_s: u64,
}

impl Unreachable {
    /// `wakes`: the host can be woken.
    pub(super) fn new(now_ms: u64, wakes: bool) -> Unreachable {
        let mut all = Unreachable {
            focus: 0,
            picks: Vec::new(),
            attempt: 0,
            due_ms: None,
            shown_s: 0,
        };
        all.failed(now_ms, wakes);
        all
    }

    /// The last try got no answer: count down to the next. The focus stays
    /// on its button.
    pub(super) fn failed(&mut self, now_ms: u64, wakes: bool) {
        let on = self.picks.get(self.focus).copied();
        self.picks = vec![Pick::Try, Pick::Leave];
        if wakes {
            self.picks.insert(1, Pick::Wake);
        }
        let at = self.picks.iter().position(|p| Some(*p) == on);
        self.focus = at.unwrap_or(0);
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
        self.focus = id.min(self.picks.len() - 1);
    }
}

impl App {
    pub(super) fn on_unreachable(&mut self, a: &Action) {
        let Some(Overlay::Unreachable(page)) = &mut self.overlay else {
            return;
        };
        step(&mut page.focus, page.picks.len(), a);
        if *a != Action::Confirm {
            return;
        }
        let pick = page.picks[page.focus];
        match pick {
            // "Try now" while a try runs does nothing.
            Pick::Try => {
                if page.due_ms.take().is_some() {
                    // Another certificate is asked about again.
                    self.host_mut().asked = None;
                    self.ask_hello(self.host().key);
                }
            }
            Pick::Wake => self.wake(self.host().key),
            Pick::Leave if self.several() => self.leave_session(),
            Pick::Leave => self.other_host(true),
        }
    }

    pub(super) fn view_unreachable(&self, page: &Unreachable, f: &mut Frame) {
        let lang = self.lang();
        let pc = self.host();
        let host = pc.hello.as_ref().map_or(pc.shown_base(), |h| &h.host);
        let why = pc.why_silent(lang).or_else(|| self.unwoken_line(pc));
        let why = why.unwrap_or_default();
        let text = match page.seconds() {
            Some(s) => tr(
                lang,
                "{host}, next try in {s} s",
                &[("host", host), ("s", &s.to_string())],
            ),
            None => tr(lang, "Trying ...", &[]),
        };
        let leave = || {
            if self.several() {
                tr(lang, "Back", &[])
            } else if pc.plain {
                tr(lang, "Sign in", &[])
            } else {
                tr(lang, "Other host", &[])
            }
        };
        let label = |pick: &Pick| match pick {
            Pick::Try => tr(lang, "Try now", &[]),
            Pick::Wake => tr(lang, "Wake up", &[]),
            Pick::Leave => leave(),
        };
        let labels: Vec<String> = page.picks.iter().map(label).collect();
        let title = tr(lang, "Host unreachable", &[]);
        let lines = [(why, color::WARNING), (text, color::TEXT)];
        dialog(f, &title, &lines, &labels, page.focus, true);
    }
}

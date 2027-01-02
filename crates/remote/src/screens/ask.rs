//! The questions of the running connect flow: what it asks before a start,
//! and before it restarts a session whose stream does not fit this device.

use std::sync::mpsc::Sender;

use podstage_core::i18n::close_at_host;
use podstage_proto::Code;
use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, Bind, Frame, Hints, tr};

use super::connect::blocker_text;
use super::{App, Ask, Overlay, dialog, step};
use crate::flow::{Question, Reply, Status};

impl App {
    pub(super) fn on_ask(&mut self, a: &Action) {
        let Some(Overlay::Ask(ask)) = &mut self.overlay else {
            return;
        };
        match ask {
            Ask::Restart(question) => {
                if question.on(a) {
                    self.close_overlay();
                }
            }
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
            Ask::Restart(question) => return question.view(lang, f),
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
            Ask::Resolution { .. } | Ask::Restart(_) => tr(lang, "Cancel", &[]),
        };
        h.on(Bind::Confirm, tr(lang, "Select", &[]))
            .on(Bind::Back, back)
    }
}

/// The buttons; the question starts on the last one.
const RESTART: usize = 0;
const CANCEL: usize = 1;

pub struct Restart {
    /// What does not fit.
    why: Status,
    /// The game a restart ends, if the host names one.
    game: Option<String>,
    reply: Sender<bool>,
    focus: usize,
}

impl Restart {
    pub fn new(why: Status, game: Option<String>, reply: Sender<bool>) -> Restart {
        Restart {
            why,
            game,
            reply,
            focus: CANCEL,
        }
    }

    /// True: answered.
    pub(super) fn on(&mut self, a: &Action) -> bool {
        step(&mut self.focus, CANCEL + 1, a);
        let yes = match a {
            Action::Confirm => self.focus == RESTART,
            Action::Back => false,
            _ => return false,
        };
        // A flow that is gone asks no more.
        let _ = self.reply.send(yes);
        true
    }

    pub(super) fn point(&mut self, id: usize) {
        self.focus = id;
    }

    pub(super) fn view(&self, lang: &str, f: &mut Frame) {
        let why = match &self.why {
            Status::CodecLocked(codec) => tr(
                lang,
                "This device cannot decode the running {codec} stream.",
                &[("codec", codec.label())],
            ),
            Status::OtherRange => tr(
                lang,
                "The running session streams HDR, which this device does not show or has off.",
                &[],
            ),
            _ => tr(
                lang,
                "The running stream has other settings than this device asks for, HDR or sound for example.",
                &[],
            ),
        };
        let ends = match &self.game {
            Some(game) => tr(
                lang,
                "A restart ends {game}. Progress it has not saved is lost.",
                &[("game", game)],
            ),
            None => tr(
                lang,
                "A restart ends an open game. Progress it has not saved is lost.",
                &[],
            ),
        };
        let labels = [
            tr(lang, "Restart the session", &[]),
            tr(lang, "Cancel", &[]),
        ];
        dialog(
            f,
            &tr(lang, "Restart the session?", &[]),
            &[(why, color::TEXT), (ends, color::TEXT)],
            &labels,
            self.focus,
            false,
        );
    }
}

/// The answers a question offers, in the order shown; no is last.
pub(super) fn replies(question: &Question) -> Vec<Reply> {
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

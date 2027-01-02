//! A question with what each answer does: where a game goes, whether an
//! order ends, which saves go. Its words are of the moment it opened; what
//! no longer fits then is the host's to refuse.

use std::cell::Cell;

use podstage_proto::Sid;
use podstage_proto::api::SteamOrderRequest;
use podstage_sdlui::widgets::{Button, Kind, color};
use podstage_sdlui::{Action, Frame, Id, tr};

use super::pc::Key;
use super::{App, Overlay, layout, step};

/// The buttons that fit on the screen below two sentences.
const SHOWN: usize = 6;

/// What a button of the question does.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// Nothing: the question closes.
    Close,
    Order(Key, SteamOrderRequest),
    /// Takes the order of this app from the host's list.
    Cancel(Key, u32),
    /// Opens the page of this app.
    Page(Key, u32),
    /// The open page's game starts with the sandbox's session, or no more.
    StartWith(Sid, bool),
}

#[derive(Debug, Clone)]
pub struct Answer {
    label: String,
    act: Act,
    enabled: bool,
    kind: Kind,
}

impl Answer {
    pub(super) fn new(label: String, act: Act) -> Answer {
        Answer {
            label,
            act,
            enabled: true,
            kind: Kind::Secondary,
        }
    }

    pub(super) fn enabled(mut self, enabled: bool) -> Answer {
        self.enabled = enabled;
        self
    }

    /// It deletes something.
    pub(super) fn deletes(mut self) -> Answer {
        self.kind = Kind::Destructive;
        self
    }
}

pub struct Choice {
    title: String,
    lines: Vec<(String, color::Color)>,
    answers: Vec<Answer>,
    pub focus: usize,
    top: Cell<usize>,
}

impl Choice {
    /// The last answer changes nothing. The focus starts on the first that
    /// can be taken, and where one deletes something on the last.
    pub(super) fn new(
        title: String,
        lines: Vec<(String, color::Color)>,
        answers: Vec<Answer>,
    ) -> Choice {
        let last = answers.len().saturating_sub(1);
        let deletes = answers.iter().any(|a| a.kind == Kind::Destructive);
        let first = answers.iter().position(|a| a.enabled);
        Choice {
            title,
            lines,
            answers,
            focus: first.filter(|_| !deletes).unwrap_or(last),
            top: Cell::new(0),
        }
    }

    pub(super) fn point(&mut self, id: Id) {
        if self.answers.get(id).is_some_and(|a| a.enabled) {
            self.focus = id;
        }
    }

    /// A move passes an answer that cannot be taken.
    fn step(&mut self, a: &Action) {
        let mut to = self.focus;
        loop {
            let from = to;
            step(&mut to, self.answers.len(), a);
            if to == from {
                return;
            }
            if self.answers[to].enabled {
                self.focus = to;
                return;
            }
        }
    }
}

impl App {
    pub(super) fn on_choice(&mut self, a: &Action) {
        let Some(Overlay::Choice(question)) = &mut self.overlay else {
            return;
        };
        question.step(a);
        let act = match a {
            Action::Back => Act::Close,
            Action::Confirm => question.answers[question.focus].act.clone(),
            _ => return,
        };
        self.close_overlay();
        match act {
            Act::Close => {}
            Act::Order(host, request) => self.order(host, request),
            Act::Cancel(host, appid) => self.cancel_order(host, appid),
            Act::Page(host, appid) => self.open_one(host, appid),
            Act::StartWith(sandbox, on) => self.start_with(&sandbox, on),
        }
    }

    pub(super) fn view_choice(&self, question: &Choice, f: &mut Frame) {
        let answers = question.answers.iter().enumerate();
        let buttons: Vec<Button> = answers
            .map(|(i, answer)| {
                Button::new(answer.label.as_str())
                    .focused(i == question.focus)
                    .enabled(answer.enabled)
                    .kind(answer.kind)
            })
            .collect();
        let asked = layout::Question {
            title: &question.title,
            caption: "",
            lines: &question.lines,
            buttons: &buttons,
            shown: SHOWN,
        };
        layout::question(f, &asked, question.focus, &question.top);
    }

    /// The last answer of a question: it changes nothing.
    pub(super) fn leave(&self) -> Answer {
        Answer::new(tr(self.lang(), "Cancel", &[]), Act::Close)
    }
}

//! The question in which sandbox a game is to be played, when several
//! contain it. Its places stay where they are while it is open; one whose
//! host or game goes takes no press any more.

use std::cell::Cell;

use podstage_proto::Sid;
use podstage_sdlui::widgets::{Button, color};
use podstage_sdlui::{Action, Dir, Frame, Id, tr};

use super::merge::{Game, Place};
use crate::screens::layout::{self, Question};
use crate::screens::pc::Key;
use crate::screens::{App, Overlay};

/// The buttons that fit on the screen, Cancel among them.
const SHOWN: usize = 7;

pub struct Places {
    game: Game,
    /// Which of the game's places are still there.
    there: Vec<bool>,
    /// The place the focus is on; past them it is on Cancel.
    pub focus: usize,
    /// The first button drawn last.
    top: Cell<usize>,
}

impl Places {
    /// The focus is on the first place: its host is the one used last.
    pub(super) fn new(game: Game) -> Places {
        Places {
            there: vec![true; game.places.len()],
            game,
            focus: 0,
            top: Cell::new(0),
        }
    }

    fn cancel(&self) -> usize {
        self.there.len()
    }

    /// Button `at` takes a press.
    fn takes(&self, at: usize) -> bool {
        self.there.get(at).copied().unwrap_or(at == self.cancel())
    }

    /// The view lists `games` now. A focus whose place went is on Cancel:
    /// a press meant for it starts nothing.
    pub(super) fn keep_to(&mut self, games: &[Game]) {
        let game = games.iter().find(|g| g.key == self.game.key);
        let now: &[Place] = game.map_or(&[], |g| &g.places);
        for (place, there) in self.game.places.iter_mut().zip(&mut self.there) {
            let same = |p: &&Place| p.host == place.host && p.sandbox == place.sandbox;
            let found = now.iter().find(same);
            *there = found.is_some();
            if let Some(found) = found {
                place.direct.clone_from(&found.direct);
            }
        }
        if !self.takes(self.focus) {
            self.focus = self.cancel();
        }
    }

    pub(in crate::screens) fn point(&mut self, id: Id) {
        self.focus = if self.takes(id) { id } else { self.cancel() };
    }

    fn step(&mut self, dir: Dir) {
        let to = match dir {
            Dir::Up => (0..self.focus).rev().find(|at| self.takes(*at)),
            Dir::Down => (self.focus + 1..=self.cancel()).find(|at| self.takes(*at)),
            _ => None,
        };
        self.focus = to.unwrap_or(self.focus);
    }
}

impl App {
    /// A sandbox by its name, with its host where there are several.
    pub(super) fn place_name(&self, host: Key, sandbox: &Sid) -> String {
        let Some(pc) = self.pc(host).filter(|_| self.several()) else {
            return sandbox.to_string();
        };
        let names = [("sandbox", sandbox.as_str()), ("host", &self.pc_name(pc))];
        tr(self.lang(), "{sandbox} on {host}", &names)
    }

    pub(in crate::screens) fn on_places(&mut self, a: &Action) {
        let Some(Overlay::Places(question)) = &mut self.overlay else {
            return;
        };
        match a {
            Action::Move(dir) => question.step(*dir),
            Action::Back => self.close_overlay(),
            Action::Confirm => match question.game.places.get(question.focus).cloned() {
                Some(place) => {
                    let game = question.game.clone();
                    self.play(&game, &place);
                }
                None => self.close_overlay(),
            },
            _ => {}
        }
    }

    pub(in crate::screens) fn view_places(&self, question: &Places, f: &mut Frame) {
        let lang = self.lang();
        let label = |place: &Place| self.place_name(place.host, &place.sandbox);
        let labels = question.game.places.iter().map(label);
        let labels = labels.chain([tr(lang, "Cancel", &[])]);
        let buttons: Vec<Button> = labels
            .enumerate()
            .map(|(i, label)| {
                Button::new(label)
                    .focused(i == question.focus)
                    .enabled(question.takes(i))
            })
            .collect();
        let lines = [(tr(lang, "In which sandbox?", &[]), color::TEXT)];
        let mut hosts = question.game.places.iter().map(|p| p.host);
        let first_host = hosts.next();
        let caption = if hosts.any(|host| Some(host) != first_host) {
            tr(
                lang,
                "Saves stay on each PC; only Steam Cloud syncs them.",
                &[],
            )
        } else {
            String::new()
        };
        let asked = Question {
            title: &question.game.name,
            caption: &caption,
            lines: &lines,
            buttons: &buttons,
            shown: SHOWN,
        };
        layout::question(f, &asked, question.focus, &question.top);
    }
}

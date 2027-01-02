//! Which way the mouse goes to the session: as movement with the pointer
//! captured, what games expect, or as positions with the session's cursor
//! as this client's own pointer. [`Mode::Automatic`] follows the session's
//! cursor: what it shows is pointed at, what hides it is looked around in.
//!
//! The client has the cursor only while its own mouse moves it. It asks for
//! it at the first movement, and gives it back when something else moves it
//! (a finger, the session's Steam with a trackpad, the game): a pointer SDL
//! shows follows the hand alone, the one in the video follows the session.
//! A device without a mouse never asks, and its stream is the one of
//! [`Mode::Games`]. So is one of a host that does not hand the cursor over.

use std::collections::VecDeque;

use crate::cursor::{ASK, Image, LEAVE, Look, Message, State};

mod show;

pub use show::Shown;

/// A cursor hidden for less than this is still pointed with: a game that
/// hides it for a moment would make the picture jump. Longer than a round
/// trip, see [`Hand::Resting`].
pub const SETTLE_MS: u64 = 150;
/// A host that lists the request answers it at once.
pub const ANSWER_MS: u64 = 2000;
/// A cursor hidden after this long without the mouse is hidden for the rest
/// (podstage's host does it after 3 s), and the next movement shows it.
const REST_MS: u64 = 2500;
/// The cursor moves this long after the mouse did: something else moves it.
const OURS_MS: u64 = 250;
/// The images a host takes as known, by use.
const IMAGES: usize = 32;

/// The setting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// Movement, the pointer captured.
    #[default]
    Games,
    /// Positions, the pointer free.
    Desktop,
    Automatic,
}

/// The way of the mouse while the client has the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hand {
    /// Movement.
    Captured,
    /// Positions.
    Free,
    /// Positions still, hidden since.
    Hiding(u64),
    /// Positions, hidden while the mouse lay still: whether the host hid it
    /// for that shows at the next movement.
    Resting,
}

impl Hand {
    /// The rule. `shown`: the session shows a cursor that can be moved;
    /// `still_ms`: how long the mouse lies still.
    pub fn next(self, shown: bool, now_ms: u64, still_ms: u64) -> Hand {
        match self {
            _ if shown => Hand::Free,
            Hand::Free if still_ms >= REST_MS => Hand::Resting,
            Hand::Free => Hand::Hiding(now_ms),
            Hand::Hiding(since) if now_ms.saturating_sub(since) >= SETTLE_MS => Hand::Captured,
            Hand::Resting if still_ms == 0 => Hand::Hiding(now_ms),
            same => same,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The cursor is in the video.
    Video,
    /// Asked for at this time, not all of the answer is here.
    Asked(u64),
    Ours,
    /// The host does not hand it over.
    Never,
}

/// What SDL's pointer looks like while it is free.
#[derive(Debug, PartialEq, Eq)]
pub enum Shows<'a> {
    Arrow,
    Nothing,
    Image(&'a Image),
}

#[derive(Debug)]
pub struct Pointer {
    mode: Mode,
    stage: Stage,
    hand: Hand,
    /// The last use at the end.
    images: VecDeque<Image>,
    look: Option<Look>,
    state: Option<State>,
    /// Of the newest state, this session's or one before.
    sequence: Option<u32>,
    /// The mouse was last used.
    used_ms: Option<u64>,
    request: Option<[u8; 5]>,
}

impl Pointer {
    /// `mouse`: the session takes one.
    pub fn new(mode: Mode, mouse: bool) -> Pointer {
        Pointer {
            mode,
            stage: if mode == Mode::Automatic && mouse {
                Stage::Video
            } else {
                Stage::Never
            },
            hand: Hand::Captured,
            images: VecDeque::new(),
            look: None,
            state: None,
            sequence: None,
            used_ms: None,
            request: None,
        }
    }

    /// Movement goes to the host as positions.
    pub fn free(&self) -> bool {
        self.mode == Mode::Desktop || (self.stage == Stage::Ours && self.hand != Hand::Captured)
    }

    /// This client's mouse moved, or a button of it was pressed.
    pub fn used(&mut self, moved: bool, now_ms: u64) {
        self.used_ms = Some(now_ms);
        if moved && self.stage == Stage::Video {
            (self.look, self.state) = (None, None);
            (self.stage, self.hand) = (Stage::Asked(now_ms), Hand::Captured);
            self.request = Some(ASK);
        }
        self.turn(now_ms);
    }

    /// A message of the host.
    pub fn heard(&mut self, message: Message, now_ms: u64) {
        match message {
            Message::Look(look) => self.look = Some(self.known(look)),
            Message::State(state) => {
                let newer = |last: u32| state.sequence.wrapping_sub(last) as i32 > 0;
                if !self.sequence.is_none_or(newer) {
                    return;
                }
                self.sequence = Some(state.sequence);
                let before = self.state.replace(state);
                let moved = before.is_some_and(|b| b.at != state.at);
                if self.stage == Stage::Ours
                    && self.hand != Hand::Captured
                    && moved
                    && self.still_ms(now_ms) >= OURS_MS
                {
                    self.leave(Stage::Video);
                }
            }
        }
        if matches!(self.stage, Stage::Asked(_)) && self.look.is_some() && self.state.is_some() {
            self.stage = Stage::Ours;
        }
        self.turn(now_ms);
    }

    /// The look with its image in the list: one the host names and this
    /// client does not have is a pointer all the same.
    fn known(&mut self, look: Look) -> Look {
        let (id, new) = match look {
            Look::Image(image) => (image.id, Some(image)),
            Look::Again(id) => (id, None),
            other => return other,
        };
        let at = self.images.iter().position(|i| i.id == id);
        let old = at.and_then(|at| self.images.remove(at));
        let Some(image) = new.or(old) else {
            return Look::Default;
        };
        if self.images.len() == IMAGES {
            self.images.pop_front();
        }
        self.images.push_back(image);
        Look::Again(id)
    }

    fn still_ms(&self, now_ms: u64) -> u64 {
        self.used_ms
            .map_or(u64::MAX, |at| now_ms.saturating_sub(at))
    }

    fn leave(&mut self, stage: Stage) {
        (self.stage, self.hand) = (stage, Hand::Captured);
        self.request = Some(LEAVE);
    }

    /// Every turn of the main loop: what comes with time.
    pub fn turn(&mut self, now_ms: u64) {
        match self.stage {
            Stage::Asked(at) if now_ms.saturating_sub(at) >= ANSWER_MS => {
                self.leave(Stage::Never);
            }
            Stage::Ours => {
                let shown = self.state.is_some_and(|s| s.visible && !s.locked());
                self.hand = self.hand.next(shown, now_ms, self.still_ms(now_ms));
            }
            _ => {}
        }
    }

    /// The body of a request to send now, once; [`Pointer::sent`] takes what
    /// became of it.
    pub fn request(&mut self) -> Option<[u8; 5]> {
        self.request.take()
    }

    /// `Some(false)`: the host does not list the request. `None`: it was not
    /// sent.
    pub fn sent(&mut self, took: Option<bool>) {
        if matches!(self.stage, Stage::Asked(_)) {
            match took {
                Some(true) => {}
                Some(false) => self.stage = Stage::Never,
                None => self.stage = Stage::Video,
            }
        }
    }

    /// The pointer cannot be shown here: the cursor goes back into the
    /// video for good.
    pub fn give_up(&mut self) {
        if matches!(self.stage, Stage::Asked(_) | Stage::Ours) {
            self.leave(Stage::Never);
        }
    }

    /// The pointer's look. An arrow while the client does not have the
    /// cursor: SDL shows it over the overlay.
    pub fn shows(&self) -> Shows<'_> {
        if self.stage != Stage::Ours || self.hand == Hand::Captured {
            return Shows::Arrow;
        }
        match &self.look {
            _ if !self.state.is_some_and(|s| s.visible) => Shows::Nothing,
            Some(Look::Again(id)) => self
                .images
                .iter()
                .find(|i| i.id == *id)
                .map_or(Shows::Arrow, Shows::Image),
            Some(Look::Hidden) => Shows::Nothing,
            _ => Shows::Arrow,
        }
    }

    /// Where the session's cursor is, from 0 to 1 across the picture, while
    /// the client has it.
    pub fn place(&self) -> Option<(f32, f32)> {
        let state = self.state.filter(|_| self.stage == Stage::Ours)?;
        let part = |at: u16| f32::from(at) / f32::from(u16::MAX);
        Some((part(state.at.0), part(state.at.1)))
    }
}

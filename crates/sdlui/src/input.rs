//! Pad, keyboard and touch to [`Action`]s, without SDL. Time is passed in as
//! milliseconds of any clock that does not go back.
//!
//! A hold is the guard of destructive actions: it fires once, after
//! [`HOLD_MS`] without a break, from the source that began it.

use crate::focus::Dir;

pub const HOLD_MS: u64 = 1000;
/// A held direction moves again this often.
const REPEAT_MS: u64 = 250;
/// A stick past this is a direction; it ends below half of it, so a stick
/// resting near the threshold does not press again and again.
const THRESHOLD: i16 = 16000;

/// The buttons a [`Action::Hold`] or [`Action::Press`] can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Y,
}

/// What a screen is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Pad A, Return, a click or tap.
    Confirm,
    /// Pad B, Escape, Backspace outside text entry.
    Back,
    /// Pad Start, the Menu key.
    Menu,
    /// Pad Y, the y key or a press on a hold button, for [`HOLD_MS`].
    Hold(Button),
    /// Pad Y, the y key, as soon as it is down: for a screen without a hold.
    Press(Button),
    /// Pad X, the x key: what else the screen does with the focus.
    Extra,
    /// The shoulder buttons, Page Up and Page Down: far up or down a list.
    Jump(Dir),
    /// D-pad, left stick, arrow keys.
    Move(Dir),
    /// Only for a screen that takes text: typed or pasted characters,
    /// `"\n"` for Return, `"\u{8}"` for Backspace. See
    /// [`Entry`](crate::Entry).
    Text(String),
}

/// Pad buttons by position: South is A on an Xbox pad and the Deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadButton {
    South,
    East,
    North,
    West,
    Start,
    LeftShoulder,
    RightShoulder,
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickAxis {
    X,
    Y,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Backspace,
    Menu,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    X,
    Y,
}

/// An input event of the SDL layer or of a test.
#[derive(Debug, Clone, PartialEq)]
pub enum Raw {
    Pad {
        pad: u32,
        button: PadButton,
        down: bool,
    },
    Stick {
        pad: u32,
        axis: StickAxis,
        value: i16,
    },
    PadGone {
        pad: u32,
    },
    Key {
        key: Key,
        down: bool,
        repeat: bool,
    },
    Text(String),
    /// Mouse or touch, logical units; [`Router`](crate::Router) reads these.
    PointerDown {
        x: f32,
        y: f32,
    },
    PointerUp {
        x: f32,
        y: f32,
    },
    PointerMove {
        x: f32,
        y: f32,
    },
    /// Wheel notches, fractions from a touchpad; positive scrolls up.
    Wheel {
        y: f32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoldSource {
    Pad(u32),
    Key,
    Pointer,
}

#[derive(Debug)]
struct Hold {
    source: HoldSource,
    since: u64,
    fired: bool,
}

/// One held direction of a pad's D-pad or stick.
#[derive(Debug)]
struct Held {
    pad: u32,
    /// The stick's axis, `None` for the D-pad.
    axis: Option<StickAxis>,
    dir: Dir,
    next: u64,
}

#[derive(Debug, Default)]
pub struct Mapper {
    hold: Option<Hold>,
    held: Vec<Held>,
}

impl Mapper {
    pub fn new() -> Mapper {
        Mapper::default()
    }

    /// The actions of one event. `text`: the screen takes text.
    pub fn feed(&mut self, raw: Raw, now: u64, text: bool) -> Vec<Action> {
        let action = match raw {
            Raw::Pad { pad, button, down } => self.pad(pad, button, down, now),
            Raw::Stick { pad, axis, value } => self.stick(pad, axis, value, now),
            Raw::PadGone { pad } => {
                self.held.retain(|h| h.pad != pad);
                self.end_hold(HoldSource::Pad(pad));
                None
            }
            Raw::Key { key, down, repeat } => self.key(key, down, repeat, now, text),
            Raw::Text(s) => (text && !s.is_empty()).then_some(Action::Text(s)),
            Raw::PointerDown { .. }
            | Raw::PointerUp { .. }
            | Raw::PointerMove { .. }
            | Raw::Wheel { .. } => None,
        };
        action.into_iter().collect()
    }

    fn pad(&mut self, pad: u32, button: PadButton, down: bool, now: u64) -> Option<Action> {
        let dir = match button {
            PadButton::Up => Dir::Up,
            PadButton::Down => Dir::Down,
            PadButton::Left => Dir::Left,
            PadButton::Right => Dir::Right,
            PadButton::North => {
                if down {
                    self.begin_hold(HoldSource::Pad(pad), now);
                } else {
                    self.end_hold(HoldSource::Pad(pad));
                }
                return down.then_some(Action::Press(Button::Y));
            }
            PadButton::South => return down.then_some(Action::Confirm),
            PadButton::East => return down.then_some(Action::Back),
            PadButton::West => return down.then_some(Action::Extra),
            PadButton::Start => return down.then_some(Action::Menu),
            PadButton::LeftShoulder => return down.then_some(Action::Jump(Dir::Up)),
            PadButton::RightShoulder => return down.then_some(Action::Jump(Dir::Down)),
        };
        self.held
            .retain(|h| !(h.pad == pad && h.axis.is_none() && h.dir == dir));
        if !down {
            return None;
        }
        self.press(pad, None, dir, now)
    }

    fn stick(&mut self, pad: u32, axis: StickAxis, value: i16, now: u64) -> Option<Action> {
        let at = self
            .held
            .iter()
            .position(|h| h.pad == pad && h.axis == Some(axis));
        let old = at.map(|i| self.held[i].dir);
        let limit = if old.is_some() {
            THRESHOLD / 2
        } else {
            THRESHOLD
        };
        let (low, high) = match axis {
            StickAxis::X => (Dir::Left, Dir::Right),
            StickAxis::Y => (Dir::Up, Dir::Down),
        };
        let new = if value < -limit {
            Some(low)
        } else if value > limit {
            Some(high)
        } else {
            None
        };
        if new == old {
            return None;
        }
        if let Some(i) = at {
            self.held.remove(i);
        }
        self.press(pad, Some(axis), new?, now)
    }

    fn press(&mut self, pad: u32, axis: Option<StickAxis>, dir: Dir, now: u64) -> Option<Action> {
        self.held.push(Held {
            pad,
            axis,
            dir,
            next: now + REPEAT_MS,
        });
        Some(Action::Move(dir))
    }

    fn key(&mut self, key: Key, down: bool, repeat: bool, now: u64, text: bool) -> Option<Action> {
        if key == Key::Y {
            if !down {
                self.end_hold(HoldSource::Key);
            } else if !repeat && !text {
                self.begin_hold(HoldSource::Key, now);
                return Some(Action::Press(Button::Y));
            }
            return None;
        }
        if !down {
            return None;
        }
        // A held key moves and erases again, it never confirms or leaves
        // again.
        match key {
            Key::Up => Some(Action::Move(Dir::Up)),
            Key::Down => Some(Action::Move(Dir::Down)),
            Key::Left => Some(Action::Move(Dir::Left)),
            Key::Right => Some(Action::Move(Dir::Right)),
            Key::PageUp => Some(Action::Jump(Dir::Up)),
            Key::PageDown => Some(Action::Jump(Dir::Down)),
            Key::Backspace if text => Some(Action::Text("\u{8}".to_owned())),
            _ if repeat => None,
            Key::Enter if text => Some(Action::Text("\n".to_owned())),
            Key::Enter => Some(Action::Confirm),
            Key::Escape | Key::Backspace => Some(Action::Back),
            Key::Menu => Some(Action::Menu),
            Key::X if !text => Some(Action::Extra),
            Key::X | Key::Y => None,
        }
    }

    /// The hold and the repeats due at `now`.
    pub fn tick(&mut self, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some(h) = &mut self.hold
            && !h.fired
            && now.saturating_sub(h.since) >= HOLD_MS
        {
            h.fired = true;
            out.push(Action::Hold(Button::Y));
        }
        for h in &mut self.held {
            if now >= h.next {
                out.push(Action::Move(h.dir));
                h.next = now + REPEAT_MS;
            }
        }
        out
    }

    /// A hold runs and has not fired.
    pub fn holding(&self) -> bool {
        self.hold.as_ref().is_some_and(|h| !h.fired)
    }

    /// How much of the running hold is done, 0 to 1; 0 without one.
    pub fn hold_progress(&self, now: u64) -> f32 {
        match &self.hold {
            Some(h) if !h.fired => (now.saturating_sub(h.since) as f32 / HOLD_MS as f32).min(1.0),
            _ => 0.0,
        }
    }

    /// A press on a hold button.
    pub fn pointer_hold(&mut self, down: bool, now: u64) {
        if down {
            self.begin_hold(HoldSource::Pointer, now);
        } else {
            self.end_hold(HoldSource::Pointer);
        }
    }

    fn begin_hold(&mut self, source: HoldSource, now: u64) {
        if self.hold.is_none() {
            self.hold = Some(Hold {
                source,
                since: now,
                fired: false,
            });
        }
    }

    fn end_hold(&mut self, source: HoldSource) {
        if self.hold.as_ref().is_some_and(|h| h.source == source) {
            self.hold = None;
        }
    }

    /// Ends a running hold: what it was held for is gone.
    pub fn cancel_hold(&mut self) {
        self.hold = None;
    }

    /// Forgets everything held; releases that happen unseen (focus lost)
    /// would else leave a direction repeating.
    pub fn reset(&mut self) {
        self.hold = None;
        self.held.clear();
    }
}

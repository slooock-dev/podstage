//! What the buttons do on a screen. One [`Hints`] per screen feeds its hint
//! bar and the [`Router`](crate::Router), which drops a bound action the
//! list lacks: the screen cannot answer a button the bar does not name.
//! That a label says what the handler does stays the screen's to keep:
//! nothing here can check it.

use crate::input::{Action, Button};
use crate::tr;

/// An action a hint names; moves, jumps and typed text are never bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bind {
    Confirm,
    Back,
    Menu,
    /// Y held for [`HOLD_MS`](crate::input::HOLD_MS).
    Hold,
    /// Y pressed, on a screen without a hold.
    Press,
    Extra,
}

impl Bind {
    /// The bind of `action`; none for moves, jumps and text.
    pub fn of(action: &Action) -> Option<Bind> {
        match action {
            Action::Confirm => Some(Bind::Confirm),
            Action::Back => Some(Bind::Back),
            Action::Menu => Some(Bind::Menu),
            Action::Hold(Button::Y) => Some(Bind::Hold),
            Action::Press(Button::Y) => Some(Bind::Press),
            Action::Extra => Some(Bind::Extra),
            Action::Move(_) | Action::Jump(_) | Action::Text(_) => None,
        }
    }
}

/// Where the last input came from: the badges show its buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    #[default]
    Pad,
    Keyboard,
}

/// The picture of a button in a hint or on a hold button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// A pad button: a filled circle with its letter.
    Pad(char),
    /// The pad's Menu (Start) button: a circle with three bars.
    PadMenu,
    /// A key cap with the key's name.
    Key(&'static str),
}

impl Glyph {
    /// The button of `bind` on `source`, as [`input`](crate::input) maps
    /// them: South is A, East is B, North is Y, West is X; Return, Escape, F10,
    /// y and x.
    pub fn of(bind: Bind, source: Source) -> Glyph {
        match (source, bind) {
            (Source::Pad, Bind::Confirm) => Glyph::Pad('A'),
            (Source::Pad, Bind::Back) => Glyph::Pad('B'),
            (Source::Pad, Bind::Hold | Bind::Press) => Glyph::Pad('Y'),
            (Source::Pad, Bind::Extra) => Glyph::Pad('X'),
            (Source::Pad, Bind::Menu) => Glyph::PadMenu,
            (Source::Keyboard, Bind::Confirm) => Glyph::Key("Enter"),
            (Source::Keyboard, Bind::Back) => Glyph::Key("Esc"),
            (Source::Keyboard, Bind::Hold | Bind::Press) => Glyph::Key("Y"),
            (Source::Keyboard, Bind::Extra) => Glyph::Key("X"),
            (Source::Keyboard, Bind::Menu) => Glyph::Key("F10"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hint {
    pub bind: Bind,
    /// None: bound, not shown.
    pub label: Option<String>,
    /// The label while the last input came from a keyboard, where its key
    /// does something else than the pad's button; None: the same.
    pub keys: Option<String>,
}

impl Hint {
    /// The label shown for input from `source`.
    pub fn label_for(&self, source: Source) -> Option<&str> {
        match source {
            Source::Keyboard => self.keys.as_deref().or(self.label.as_deref()),
            Source::Pad => self.label.as_deref(),
        }
    }
}

/// The binds of a screen, in the order the bar shows them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hints {
    pub items: Vec<Hint>,
    /// A line at the bar's left for what no bind covers.
    pub note: String,
    /// The note says what went wrong: drawn in the danger colour.
    pub alert: bool,
    /// The word after the badge of a hold.
    pub hold: String,
}

impl Hints {
    pub fn new(lang: &str) -> Hints {
        Hints {
            items: Vec::new(),
            note: String::new(),
            alert: false,
            hold: tr(lang, "hold", &[]),
        }
    }

    /// `bind` does what `label` says.
    pub fn on(mut self, bind: Bind, label: impl Into<String>) -> Hints {
        self.items.push(Hint {
            bind,
            label: Some(label.into()),
            keys: None,
        });
        self
    }

    /// The keyboard's key of `bind` does what `label` says: Return submits
    /// a text field wherever the pad's focus is.
    pub fn keys(mut self, bind: Bind, label: impl Into<String>) -> Hints {
        if let Some(h) = self.items.iter_mut().rev().find(|h| h.bind == bind) {
            h.keys = Some(label.into());
        }
        self
    }

    /// `bind` acts but is not shown: an action with a side effect only, or
    /// one a button of the screen already names.
    pub fn hidden(mut self, bind: Bind) -> Hints {
        self.items.push(Hint {
            bind,
            label: None,
            keys: None,
        });
        self
    }

    pub fn note(mut self, note: impl Into<String>) -> Hints {
        self.note = note.into();
        self
    }

    /// A note of what went wrong.
    pub fn alert(mut self, note: impl Into<String>) -> Hints {
        self.note = note.into();
        self.alert = true;
        self
    }

    pub fn has(&self, bind: Bind) -> bool {
        self.items.iter().any(|h| h.bind == bind)
    }

    /// The screen takes `action`: a move, a jump, text, or a listed bind.
    pub fn allows(&self, action: &Action) -> bool {
        Bind::of(action).is_none_or(|b| self.has(b))
    }

    /// The shown hints for input from `source`: each bind and its label.
    pub fn shown(&self, source: Source) -> impl Iterator<Item = (Bind, &str)> {
        self.items
            .iter()
            .filter_map(move |h| Some((h.bind, h.label_for(source)?)))
    }
}

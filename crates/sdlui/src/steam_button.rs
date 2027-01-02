//! The pad buttons this device opens the session's Steam with: the client
//! keeps the choice, the player acts on it.

use std::fmt;
use std::ops::RangeInclusive;
use std::str::FromStr;

use sdl3::gamepad::Button;

use crate::tr;

/// The most buttons of a choice.
pub const MOST: usize = 4;
/// How long a held choice may ask for, and in which steps.
pub const HOLD_MS: RangeInclusive<u32> = 500..=5000;
pub const HOLD_STEP_MS: u32 = 500;
const OFF: &str = "off";

/// The buttons a choice can have: SDL's, the name in files and arguments,
/// the one printed on it, the same in every language (none on the D-pad).
/// Missing are Guide, which is Steam already, and a
/// touchpad's click, which on a Steam pad is a trackpad's.
const NAMES: [(Button, &str, &str); 19] = [
    (Button::Back, "select", "Select"),
    (Button::Start, "start", "Start"),
    (Button::LeftShoulder, "l1", "L1"),
    (Button::RightShoulder, "r1", "R1"),
    (Button::LeftStick, "l3", "L3"),
    (Button::RightStick, "r3", "R3"),
    (Button::LeftPaddle1, "l4", "L4"),
    (Button::RightPaddle1, "r4", "R4"),
    (Button::LeftPaddle2, "l5", "L5"),
    (Button::RightPaddle2, "r5", "R5"),
    (Button::South, "a", "A"),
    (Button::East, "b", "B"),
    (Button::West, "x", "X"),
    (Button::North, "y", "Y"),
    (Button::DPadUp, "up", ""),
    (Button::DPadDown, "down", ""),
    (Button::DPadLeft, "left", ""),
    (Button::DPadRight, "right", ""),
    (Button::Misc1, "share", "Share"),
];

/// Some of the buttons a choice can have, a bit each in the order of
/// [`NAMES`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Buttons(u32);

impl Buttons {
    fn bit(b: Button) -> u32 {
        let at = NAMES.iter().position(|(one, _, _)| *one == b);
        at.map_or(0, |at| 1 << at)
    }

    /// The overlay's combination of the player.
    fn overlay() -> Buttons {
        [
            Button::Back,
            Button::Start,
            Button::LeftShoulder,
            Button::RightShoulder,
        ]
        .into_iter()
        .fold(Buttons::default(), Buttons::with)
    }

    /// Whether a choice can have `b`.
    pub fn takes(b: Button) -> bool {
        Buttons::bit(b) != 0
    }

    /// These and `b`, unchanged for one no choice can have.
    pub fn with(self, b: Button) -> Buttons {
        Buttons(self.0 | Buttons::bit(b))
    }

    pub fn without(self, b: Button) -> Buttons {
        Buttons(self.0 & !Buttons::bit(b))
    }

    pub fn count(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Pressed together they open the player's overlay.
    pub fn open_the_overlay(self) -> bool {
        let overlay = Buttons::overlay().0;
        self.0 & overlay == overlay
    }

    pub fn each(self) -> impl Iterator<Item = Button> {
        self.rows().map(|(b, _, _)| *b)
    }

    /// The names in files and arguments.
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        self.rows().map(|(_, name, _)| *name)
    }

    /// The buttons of `names`; `None` with one that is not known.
    pub fn of_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Buttons> {
        names.into_iter().try_fold(Buttons::default(), |all, name| {
            let (b, _, _) = NAMES.iter().find(|(_, one, _)| *one == name)?;
            Some(all.with(*b))
        })
    }

    /// As a user reads them, `Select + L1`.
    pub fn shown(self, lang: &str) -> String {
        let word = |(b, _, printed): &(Button, &str, &str)| match b {
            Button::DPadUp => tr(lang, "D-pad up", &[]),
            Button::DPadDown => tr(lang, "D-pad down", &[]),
            Button::DPadLeft => tr(lang, "D-pad left", &[]),
            Button::DPadRight => tr(lang, "D-pad right", &[]),
            _ => (*printed).to_owned(),
        };
        self.rows().map(word).collect::<Vec<_>>().join(" + ")
    }

    fn rows(self) -> impl Iterator<Item = &'static (Button, &'static str, &'static str)> {
        let set = self.0;
        let rows = NAMES.iter().enumerate();
        rows.filter(move |(at, _)| set & 1 << at != 0)
            .map(|(_, row)| row)
    }
}

/// When the buttons mean Steam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Press,
    /// Held this many milliseconds, one of [`HOLD_MS`] in its steps.
    Hold(u32),
    /// Pressed twice in a row.
    Twice,
}

/// The buttons and when they mean Steam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    buttons: Buttons,
    how: How,
}

impl Choice {
    /// `None`: no button, more than [`MOST`], the overlay's combination, or
    /// a hold outside [`HOLD_MS`].
    pub fn new(buttons: Buttons, how: How) -> Option<Choice> {
        let held = match how {
            How::Hold(ms) => HOLD_MS.contains(&ms) && ms.is_multiple_of(HOLD_STEP_MS),
            How::Press | How::Twice => true,
        };
        let fits = (1..=MOST).contains(&buttons.count()) && !buttons.open_the_overlay();
        (held && fits).then_some(Choice { buttons, how })
    }

    pub fn buttons(&self) -> Buttons {
        self.buttons
    }

    pub fn how(&self) -> How {
        self.how
    }

    /// What opens Steam, as a user reads it.
    pub fn says(&self, lang: &str) -> String {
        let buttons = self.buttons.shown(lang);
        match self.how {
            How::Press => tr(lang, "Steam: press {buttons}", &[("buttons", &buttons)]),
            How::Twice => tr(
                lang,
                "Steam: press {buttons} twice",
                &[("buttons", &buttons)],
            ),
            How::Hold(ms) => tr(
                lang,
                "Steam: hold {buttons} for {time}",
                &[("buttons", &buttons), ("time", &seconds(ms, lang))],
            ),
        }
    }
}

/// Select held for two seconds, what a host does for other clients.
impl Default for Choice {
    fn default() -> Choice {
        Choice {
            buttons: Buttons::default().with(Button::Back),
            how: How::Hold(2000),
        }
    }
}

/// What a device keeps: its choice, or `None` where no button opens Steam. In
/// a file `off` or the choice as the player takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting(pub Option<Choice>);

impl Default for Setting {
    fn default() -> Setting {
        Setting(Some(Choice::default()))
    }
}

impl Setting {
    pub fn is_default(&self) -> bool {
        *self == Setting::default()
    }
}

impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(choice) => choice.fmt(f),
            None => f.write_str(OFF),
        }
    }
}

impl FromStr for Setting {
    type Err = ();

    fn from_str(text: &str) -> Result<Setting, ()> {
        if text == OFF {
            return Ok(Setting(None));
        }
        text.parse().map(|choice| Setting(Some(choice)))
    }
}

/// `ms` in seconds, `1 s` or `1.5 s`.
pub fn seconds(ms: u32, lang: &str) -> String {
    let (whole, tenth) = (ms / 1000, ms % 1000 / 100);
    match (tenth, lang) {
        (0, _) => format!("{whole} s"),
        (_, "de") => format!("{whole},{tenth} s"),
        _ => format!("{whole}.{tenth} s"),
    }
}

/// The player's argument: `l4+r4:press`, `select:hold=1500`, `r4:twice`.
impl fmt::Display for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.buttons.names().collect();
        f.write_str(&names.join("+"))?;
        match self.how {
            How::Press => f.write_str(":press"),
            How::Hold(ms) => write!(f, ":hold={ms}"),
            How::Twice => f.write_str(":twice"),
        }
    }
}

impl FromStr for Choice {
    type Err = ();

    fn from_str(text: &str) -> Result<Choice, ()> {
        let (names, how) = text.split_once(':').ok_or(())?;
        let how = match (how, how.strip_prefix("hold=")) {
            ("press", _) => How::Press,
            ("twice", _) => How::Twice,
            (_, Some(ms)) => How::Hold(ms.parse().map_err(|_| ())?),
            _ => return Err(()),
        };
        let buttons = Buttons::of_names(names.split('+')).ok_or(())?;
        Choice::new(buttons, how).ok_or(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_reads_as_it_was_written() {
        podstage_testkit::covers!("F-PLY-14");
        for text in [
            "l4:press",
            "select+l1:hold=500",
            "start+l3+r3+a:hold=5000",
            "up+share:twice",
        ] {
            let read: Choice = text.parse().expect(text);
            assert_eq!(read.to_string(), text);
        }
        let all = NAMES.iter().map(|(b, _, _)| *b);
        for b in all {
            let one = Buttons::default().with(b);
            assert_eq!(Buttons::of_names(one.names()), Some(one));
            assert_eq!(one.each().collect::<Vec<_>>(), [b]);
            assert_eq!(one.without(b), Buttons::default());
            assert!(!one.shown("de").is_empty());
        }
    }

    /// A client without a word about it opens Steam as a host does for others.
    #[test]
    fn select_held_is_the_default_and_off_is_no_button() {
        podstage_testkit::covers!("F-PLY-14");
        assert_eq!(Setting::default().to_string(), "select:hold=2000");
        for text in ["off", "select:hold=2000", "l4+r4:press"] {
            assert_eq!(text.parse::<Setting>().expect(text).to_string(), text);
        }
        assert_eq!("off".parse(), Ok(Setting(None)));
        assert_eq!("".parse::<Setting>(), Err(()));
        assert_eq!("off".parse::<Choice>(), Err(()));
    }

    #[test]
    fn what_cannot_be_a_choice_is_none() {
        podstage_testkit::covers!("F-PLY-14");
        for text in [
            "",
            "select",
            ":press",
            "select:",
            "select:hold",
            "select:hold=",
            "select:hold=0",
            "select:hold=400",
            "select:hold=750",
            "select:hold=5500",
            "select:hold=99999999999",
            "select:hold=-500",
            "select:Press",
            "guide:press",
            "touchpad:press",
            "select+:press",
            "select+start+l1+r1:press",
            "select+start+l1+r1:hold=5000",
            "a+b+x+y+l1:press",
        ] {
            assert_eq!(text.parse::<Choice>(), Err(()), "{text:?}");
        }
        assert!("select+start+l1:press".parse::<Choice>().is_ok());
        for b in [Button::Guide, Button::Touchpad, Button::Misc2] {
            assert!(!Buttons::takes(b));
            assert_eq!(Buttons::default().with(b), Buttons::default());
        }
    }

    #[test]
    fn buttons_are_shown_by_the_words_on_them() {
        podstage_testkit::covers!("F-PLY-14");
        let b = Buttons::of_names(["l1", "select", "up"]).unwrap();
        assert_eq!(b.shown("en"), "Select + L1 + D-pad up");
        assert_eq!(b.shown("de"), "Select + L1 + Steuerkreuz hoch");
        let says = |text: &str, lang| text.parse::<Choice>().unwrap().says(lang);
        assert_eq!(says("l4:press", "en"), "Steam: press L4");
        assert_eq!(
            says("select:hold=1500", "en"),
            "Steam: hold Select for 1.5 s"
        );
        assert_eq!(
            says("select:hold=1500", "de"),
            "Steam: Select 1,5 s lang halten"
        );
        assert_eq!(
            says("l4+r4:hold=2000", "de"),
            "Steam: L4 + R4 2 s lang halten"
        );
        assert_eq!(says("a:twice", "de"), "Steam: A zweimal drücken");
    }
}

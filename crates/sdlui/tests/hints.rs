//! The hint bar: one list per screen for the bar and the bindings, and its
//! badges following the last input.

use std::cell::RefCell;
use std::rc::Rc;

use podstage_sdlui::hints::Glyph;
use podstage_sdlui::input::{Button, Key, PadButton, Raw, StickAxis};
use podstage_sdlui::widgets::{Frame, Part};
use podstage_sdlui::{Action, Bind, Dir, Hints, Next, Router, Screen, Source};

/// A screen that binds Confirm and the hold, and Menu without showing it.
struct Bound(Rc<RefCell<Vec<Action>>>);

impl Bound {
    fn hints() -> Hints {
        Hints::new("en")
            .on(Bind::Confirm, "Open")
            .hidden(Bind::Menu)
            .on(Bind::Hold, "End session")
    }
}

impl Screen for Bound {
    fn view(&self, f: &mut Frame) {
        f.hint_bar(&Bound::hints());
    }

    fn on(&mut self, a: Action) -> Next {
        self.0.borrow_mut().push(a);
        Next::Stay
    }

    fn hints(&self) -> Option<Hints> {
        Some(Bound::hints())
    }
}

fn labels(parts: &[Part]) -> Vec<String> {
    parts
        .iter()
        .filter_map(|p| match p {
            Part::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect()
}

fn glyphs(parts: &[Part]) -> Vec<Glyph> {
    parts
        .iter()
        .filter_map(|p| match p {
            Part::Glyph { glyph, .. } => Some(*glyph),
            _ => None,
        })
        .collect()
}

#[test]
fn the_bar_and_the_bindings_come_from_one_list() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut r = Router::new(Box::new(Bound(seen.clone())));
    let hints = Bound::hints();
    let frame = r.frame(1280.0, 0);
    // The bar shows the shown binds, a hold with its word.
    assert_eq!(
        labels(&frame.hint_parts(&hints)),
        ["Open", "hold", "End session"]
    );
    for a in [
        Action::Confirm,
        Action::Back,
        Action::Menu,
        Action::Hold(Button::Y),
        Action::Move(Dir::Down),
    ] {
        r.act(a);
    }
    // Back is in no hint: it never reaches the screen. Menu is bound but
    // hidden; moves pass always.
    assert_eq!(
        *seen.borrow(),
        [
            Action::Confirm,
            Action::Menu,
            Action::Hold(Button::Y),
            Action::Move(Dir::Down)
        ]
    );
    assert!(hints.allows(&Action::Text("a".into())));
    // A jump is a move; the X button is a bind like the others.
    assert!(hints.allows(&Action::Jump(Dir::Up)));
    assert!(!hints.allows(&Action::Extra));
    assert!(hints.on(Bind::Extra, "Games").allows(&Action::Extra));
    assert!(!Bound::hints().allows(&Action::Back));
}

#[test]
fn the_badges_follow_the_last_input() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut r = Router::new(Box::new(Bound(seen)));
    let hints = Bound::hints();
    assert_eq!(r.source(), Source::Pad, "a console starts with the pad");
    let pad = glyphs(&r.frame(1280.0, 0).hint_parts(&hints));
    assert_eq!(pad, [Glyph::Pad('A'), Glyph::Pad('Y')]);

    let key = Raw::Key {
        key: Key::Down,
        down: true,
        repeat: false,
    };
    r.input(key, 100);
    assert_eq!(r.source(), Source::Keyboard);
    assert!(r.redraw_due(200), "the badges change");
    let keys = glyphs(&r.frame(1280.0, 200).hint_parts(&hints));
    assert_eq!(keys, [Glyph::Key("Enter"), Glyph::Key("Y")]);

    // A stick resting near its middle is no input; one pushed is.
    let stick = |value| Raw::Stick {
        pad: 1,
        axis: StickAxis::Y,
        value,
    };
    r.input(stick(900), 300);
    assert_eq!(r.source(), Source::Keyboard);
    r.input(stick(30_000), 400);
    assert_eq!(r.source(), Source::Pad);
    r.input(Raw::Text("a".into()), 500);
    assert_eq!(r.source(), Source::Keyboard);
    let button = Raw::Pad {
        pad: 1,
        button: PadButton::East,
        down: true,
    };
    r.input(button, 600);
    assert_eq!(r.source(), Source::Pad);
    assert_eq!(Glyph::of(Bind::Menu, Source::Pad), Glyph::PadMenu);
    assert_eq!(Glyph::of(Bind::Back, Source::Keyboard), Glyph::Key("Esc"));
    assert_eq!(Glyph::of(Bind::Extra, Source::Pad), Glyph::Pad('X'));
}

/// Delete under the pad's focus, OK for Return: the keyboard's hint names
/// what its key does.
#[test]
fn a_hint_reads_per_input() {
    let hints = Hints::new("en")
        .on(Bind::Confirm, "Delete")
        .keys(Bind::Confirm, "OK");
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut r = Router::new(Box::new(Bound(seen)));
    assert_eq!(labels(&r.frame(1280.0, 0).hint_parts(&hints)), ["Delete"]);
    let key = Raw::Key {
        key: Key::Down,
        down: true,
        repeat: false,
    };
    r.input(key, 100);
    assert_eq!(labels(&r.frame(1280.0, 200).hint_parts(&hints)), ["OK"]);
}

/// A screen without a hold: a hold that fills and fires is dropped, and
/// its last picture with the ring nearly full is drawn again.
struct NoHold;

impl Screen for NoHold {
    fn view(&self, f: &mut Frame) {
        f.hold_button(podstage_sdlui::Rect::new(0.0, 0.0, 200.0, 64.0), "End");
    }

    fn on(&mut self, _: Action) -> Next {
        Next::Stay
    }

    fn hints(&self) -> Option<Hints> {
        Some(Hints::new("en").on(Bind::Confirm, "Open"))
    }
}

#[test]
fn a_dropped_hold_draws_its_end() {
    let mut r = Router::new(Box::new(NoHold));
    r.frame(1280.0, 0);
    let pad = |down| Raw::Pad {
        pad: 1,
        button: PadButton::North,
        down,
    };
    r.input(pad(true), 100);
    r.frame(1280.0, 1060);
    r.tick(100 + podstage_sdlui::input::HOLD_MS);
    assert!(r.redraw_due(1200), "the ring's end is drawn");
}

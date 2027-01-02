//! Focus, input, layout and catalog of the widgets, without a window.

use podstage_sdlui::input::{Button, Key, Mapper, PadButton, Raw, StickAxis};
use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, CODE_ROWS, Dir, Entry, Grid, List, Picker, Rect, scale, tr};
use podstage_testkit::covers;

fn pad(button: PadButton, down: bool) -> Raw {
    Raw::Pad {
        pad: 1,
        button,
        down,
    }
}

fn key(key: Key, down: bool) -> Raw {
    Raw::Key {
        key,
        down,
        repeat: false,
    }
}

#[test]
fn focus_moves_in_grid_order() {
    // 6 tiles in 4 columns: the second row holds two.
    let mut g = Grid::new(6, 4);
    assert!(g.go(Dir::Right) && g.go(Dir::Right) && g.go(Dir::Right));
    assert_eq!(g.focus(), 3);
    // No wrap at the edges; the caller moves focus elsewhere.
    assert!(!g.go(Dir::Right));
    assert!(!g.go(Dir::Up));
    // Down into a short row lands on its last tile.
    assert!(g.go(Dir::Down));
    assert_eq!(g.focus(), 5);
    assert!(!g.go(Dir::Down));
    assert!(g.go(Dir::Left));
    assert_eq!(g.focus(), 4);
    assert!(!g.go(Dir::Left));
    assert!(g.go(Dir::Up));
    assert_eq!(g.focus(), 0);
    // A shorter list keeps the focus inside.
    g.set_focus(5);
    g.set_len(2);
    assert_eq!(g.focus(), 1);
    g.set_len(0);
    assert_eq!(g.focus(), 0);
    assert!(!g.go(Dir::Down));

    let mut l = List::new(3);
    assert!(!l.go(Dir::Up) && !l.go(Dir::Left));
    assert!(l.go(Dir::Down) && l.go(Dir::Down));
    assert!(!l.go(Dir::Down));
    assert_eq!(l.focus(), 2);
}

/// A screen that holds Y for nothing takes its press.
#[test]
fn y_is_a_press_once_as_it_goes_down() {
    let mut m = Mapper::new();
    let press = [Action::Press(Button::Y)];
    assert_eq!(m.feed(pad(PadButton::North, true), 0, false), press);
    assert!(m.feed(pad(PadButton::North, false), 50, false).is_empty());
    assert_eq!(m.feed(key(Key::Y, true), 100, false), press);
    let again = Raw::Key {
        key: Key::Y,
        down: true,
        repeat: true,
    };
    assert!(m.feed(again, 150, false).is_empty());
    m.feed(key(Key::Y, false), 200, false);
    // Where text is typed it is a letter.
    assert!(m.feed(key(Key::Y, true), 300, true).is_empty());
}

#[test]
fn hold_y_fires_after_1_s_only() {
    let mut m = Mapper::new();
    m.feed(pad(PadButton::North, true), 0, false);
    assert!(m.tick(999).is_empty());
    assert!((m.hold_progress(500) - 0.5).abs() < 0.01);
    assert_eq!(m.tick(1000), [Action::Hold(Button::Y)]);
    // Once per press.
    assert!(m.tick(5000).is_empty());
    assert_eq!(m.hold_progress(5000), 0.0);
    m.feed(pad(PadButton::North, false), 5001, false);

    // A release before 1 s does nothing, and the next press starts anew.
    m.feed(pad(PadButton::North, true), 6000, false);
    m.feed(pad(PadButton::North, false), 6900, false);
    assert!(m.tick(8000).is_empty());
    m.feed(key(Key::Y, true), 9000, false);
    assert!(m.tick(9999).is_empty());
    assert_eq!(m.tick(10_000), [Action::Hold(Button::Y)]);
    m.feed(key(Key::Y, false), 10_001, false);

    // The release of another source does not end the hold, a pad that goes
    // away does.
    m.feed(pad(PadButton::North, true), 11_000, false);
    m.feed(key(Key::Y, false), 11_100, false);
    assert_eq!(m.tick(12_000), [Action::Hold(Button::Y)]);
    m.feed(pad(PadButton::North, false), 12_001, false);
    m.feed(pad(PadButton::North, true), 13_000, false);
    m.feed(Raw::PadGone { pad: 1 }, 13_500, false);
    assert!(m.tick(20_000).is_empty());
}

#[test]
fn pad_and_keyboard_give_the_same_actions() {
    let mut m = Mapper::new();
    let cases = [
        (
            pad(PadButton::South, true),
            key(Key::Enter, true),
            Action::Confirm,
        ),
        (
            pad(PadButton::East, true),
            key(Key::Escape, true),
            Action::Back,
        ),
        (
            pad(PadButton::Start, true),
            key(Key::Menu, true),
            Action::Menu,
        ),
        (
            pad(PadButton::Down, true),
            key(Key::Down, true),
            Action::Move(Dir::Down),
        ),
        (pad(PadButton::West, true), key(Key::X, true), Action::Extra),
        (
            pad(PadButton::LeftShoulder, true),
            key(Key::PageUp, true),
            Action::Jump(Dir::Up),
        ),
        (
            pad(PadButton::RightShoulder, true),
            key(Key::PageDown, true),
            Action::Jump(Dir::Down),
        ),
    ];
    for (p, k, want) in cases {
        assert_eq!(m.feed(p, 0, false), std::slice::from_ref(&want));
        assert_eq!(m.feed(k, 0, false), [want]);
        m.reset();
    }
    assert_eq!(m.feed(key(Key::Backspace, true), 0, false), [Action::Back]);
    // A repeated key moves again but never confirms or goes back again.
    let again = |key| Raw::Key {
        key,
        down: true,
        repeat: true,
    };
    assert_eq!(m.feed(again(Key::Up), 0, false), [Action::Move(Dir::Up)]);
    for k in [Key::Enter, Key::Escape, Key::Backspace, Key::Menu, Key::X] {
        assert!(m.feed(again(k), 0, false).is_empty());
    }
    // Text reaches a screen only while it takes text.
    assert!(m.feed(Raw::Text("a".into()), 0, false).is_empty());
}

#[test]
fn text_entry_keys() {
    let mut m = Mapper::new();
    assert_eq!(
        m.feed(Raw::Text("ab".into()), 0, true),
        [Action::Text("ab".into())]
    );
    // Return submits, the pad's A presses the focused key.
    assert_eq!(
        m.feed(key(Key::Enter, true), 0, true),
        [Action::Text("\n".into())]
    );
    assert_eq!(
        m.feed(pad(PadButton::South, true), 0, true),
        [Action::Confirm]
    );
    assert_eq!(
        m.feed(key(Key::Backspace, true), 0, true),
        [Action::Text("\u{8}".into())]
    );
    // The letters y and x are text, not the hold and the button.
    m.feed(key(Key::Y, true), 0, true);
    assert!(m.feed(key(Key::X, true), 0, true).is_empty());
    assert!(m.tick(2000).is_empty());

    let mut e = Entry::new(4);
    assert!(!e.apply("abc"));
    assert!(!e.apply("de"));
    assert_eq!(e.value(), "abcd");
    e.apply("\u{8}");
    assert_eq!(e.value(), "abc");
    // Control characters of a paste are dropped.
    e.apply("\t\r");
    assert_eq!(e.value(), "abc");
    assert!(e.apply("\n"));
    assert_eq!(e.value(), "abc");
}

#[test]
fn stick_and_dpad_need_the_threshold_and_repeat() {
    let stick = |value| Raw::Stick {
        pad: 1,
        axis: StickAxis::X,
        value,
    };
    let mut m = Mapper::new();
    assert!(m.feed(stick(16_000), 0, false).is_empty());
    assert_eq!(m.feed(stick(17_000), 0, false), [Action::Move(Dir::Right)]);
    // Released only below half the threshold.
    assert!(m.feed(stick(9_000), 10, false).is_empty());
    assert!(m.tick(249).is_empty());
    assert_eq!(m.tick(250), [Action::Move(Dir::Right)]);
    assert!(m.tick(499).is_empty());
    assert_eq!(m.tick(500), [Action::Move(Dir::Right)]);
    assert_eq!(
        m.feed(stick(-20_000), 600, false),
        [Action::Move(Dir::Left)]
    );
    m.feed(stick(0), 700, false);
    assert!(m.tick(2000).is_empty());

    // Another pad at rest does not end this one's direction.
    m.feed(pad(PadButton::Up, true), 3000, false);
    m.feed(
        Raw::Pad {
            pad: 2,
            button: PadButton::Up,
            down: false,
        },
        3010,
        false,
    );
    assert_eq!(m.tick(3250), [Action::Move(Dir::Up)]);
    m.feed(pad(PadButton::Up, false), 3300, false);
    assert!(m.tick(4000).is_empty());

    // A lost focus forgets everything held.
    m.feed(pad(PadButton::Down, true), 5000, false);
    m.reset();
    assert!(m.tick(9000).is_empty());
}

#[test]
fn picker_rows_match_the_code_alphabet() {
    assert_eq!(CODE_ROWS, ["ABCDEFGHJKMN", "PQRSTUVWXYZ", "23456789"]);
    // The host draws its codes from this alphabet: a key missing here makes
    // some codes impossible to type.
    let invite = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../core/src/auth/invite.rs"
    ))
    .unwrap();
    assert!(invite.contains(&format!("b\"{}\"", CODE_ROWS.concat())));

    let mut p = Picker::new(CODE_ROWS);
    assert_eq!(p.selected(), Some('A'));
    assert!(!p.go(Dir::Left) && !p.go(Dir::Up));
    for _ in 0..11 {
        assert!(p.go(Dir::Right));
    }
    assert_eq!(p.selected(), Some('N'));
    assert!(!p.go(Dir::Right));
    // Shorter rows clamp the column.
    assert!(p.go(Dir::Down));
    assert_eq!(p.selected(), Some('Z'));
    assert!(p.go(Dir::Down));
    assert_eq!(p.selected(), Some('9'));
    assert!(!p.go(Dir::Down));
    p.set_focus(12);
    assert_eq!(p.selected(), Some('P'));
}

#[test]
fn scale_follows_window_height() {
    assert_eq!(scale(800), 1.0);
    assert_eq!(scale(400), 0.5);
    assert_eq!(scale(1600), 2.0);
    assert_eq!(scale(1080), 1.35);
}

#[test]
fn catalog_lookup_falls_back_to_english() {
    covers!("F-I18-01");
    assert_eq!(tr("de", "Back", &[]), "Zurück");
    assert_eq!(tr("en", "Back", &[]), "Back");
    assert_eq!(tr("fr", "Back", &[]), "Back");
    let absent = String::from("No such {thing}");
    assert_eq!(tr("de", &absent, &[("thing", "entry")]), "No such entry");
    assert_eq!(
        tr("de", "Stop {name}", &[("name", "stream-a")]),
        "stream-a stoppen"
    );
}

#[test]
fn grid_scrolls_to_the_focused_row() {
    let area = Rect::new(0.0, 0.0, 430.0, 210.0);
    let mut g = Grid::new(9, 2);
    // Two rows of 100 with a gap of 10 fit.
    let visible = |g: &Grid| {
        let cells = g.cells(area, 100.0, 10.0);
        cells.iter().map(|(i, _)| *i).collect::<Vec<_>>()
    };
    assert_eq!(visible(&g), [0, 1, 2, 3]);
    g.set_focus(8);
    assert_eq!(visible(&g), [6, 7, 8]);
    let cells = g.cells(area, 100.0, 10.0);
    assert_eq!(cells[1].1, Rect::new(220.0, 0.0, 210.0, 100.0));
    assert_eq!(cells[2].1, Rect::new(0.0, 110.0, 210.0, 100.0));
}

#[test]
fn colors_follow_the_design_tokens() {
    let tokens = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../design/tokens.toml"
    ))
    .unwrap();
    for (name, c) in color::NAMED {
        let line = format!("{name} = \"#{:02x}{:02x}{:02x}\"", c.0, c.1, c.2);
        assert!(tokens.lines().any(|l| l == line), "{line}");
    }
}

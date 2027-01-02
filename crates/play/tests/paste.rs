//! The shortcuts the client keeps for itself, and the text one of them
//! types into the session.

use podstage_play::input::{Chord, PASTE_MAX, chord, typed};
use podstage_sdlui::sdl3::keyboard::{Mod, Scancode};
use podstage_testkit::covers;

#[test]
fn test_ctrl_alt_shift_is_the_clients() {
    covers!("F-PLY-18");
    let all = Mod::LCTRLMOD | Mod::LALTMOD | Mod::RSHIFTMOD;
    assert_eq!(chord(Scancode::M, all), Some(Chord::Menu));
    assert_eq!(chord(Scancode::V, all), Some(Chord::Paste));
    assert_eq!(chord(Scancode::V, all | Mod::NUMMOD), Some(Chord::Paste));
    // Every other combination is the session's, its own paste included.
    assert_eq!(chord(Scancode::C, all), None);
    for part in [
        Mod::LCTRLMOD,
        Mod::LCTRLMOD | Mod::LSHIFTMOD,
        Mod::LALTMOD | Mod::LSHIFTMOD,
        Mod::NOMOD,
    ] {
        assert_eq!(chord(Scancode::V, part), None, "{part:?}");
    }
}

#[test]
fn test_a_paste_types_the_text_and_presses_nothing() {
    covers!("F-PLY-18");
    assert_eq!(typed("pass wörd€").as_deref(), Some("pass wörd€"));
    // A copied line ends with one: typed it is Enter and sends a form off.
    assert_eq!(typed("secret\r\n").as_deref(), Some("secret"));
    assert_eq!(
        typed("one\r\ntwo\rthree\tx").as_deref(),
        Some("one\ntwo\nthree\tx")
    );
    assert_eq!(typed("a\u{1b}[31m\u{7}b\0").as_deref(), Some("a[31mb"));
    for nothing in ["", "\n", "\u{7}"] {
        assert_eq!(typed(nothing), None);
    }
}

#[test]
fn test_a_long_text_is_not_cut_but_left() {
    covers!("F-PLY-18");
    let fits = "x".repeat(PASTE_MAX);
    assert_eq!(typed(&fits).as_deref(), Some(fits.as_str()));
    assert_eq!(typed(&format!("{fits}x")), None);
}

//! `host.mouse_keyboard` at the start: the variable the session's streamer
//! reads to pass or drop the clients' mouse and keyboard, the value the
//! session's state keeps, and what the state the surfaces poll says.

use std::fs;
use std::time::Duration;

use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::lifecycle;
use podstage_testkit::covers;

use crate::scene::*;

/// `PS_MOUSE_KEYBOARD` of the last run.
fn mouse_keyboard(s: &Scene) -> Option<String> {
    env_of(&s.last_run())
        .into_iter()
        .find(|(k, _)| k == "PS_MOUSE_KEYBOARD")
        .map(|(_, v)| v)
}

#[test]
fn test_the_start_passes_mouse_and_keyboard_on_off_and_by_default() {
    covers!("F-SES-09", "R-SES-04");
    let s = scene(21200);
    s.runs();
    for (tail, want) in [
        ("", "enabled"),
        ("\n[host]\nmouse_keyboard = true\n", "enabled"),
        ("\n[host]\nmouse_keyboard = false\n", "disabled"),
    ] {
        s.config_with("", "", tail);
        s.w.advance(Duration::from_secs(60));
        let started = s.start("stream-a").unwrap();
        assert_eq!(mouse_keyboard(&s).as_deref(), Some(want), "{tail:?}");
        let kept = s.record("stream-a").unwrap().mouse_keyboard;
        assert_eq!(kept, want == "enabled", "{tail:?}");
        assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    }
}

#[test]
fn test_the_state_says_whether_mouse_and_keyboard_pass() {
    covers!("F-SES-09");
    let s = scene(21800);
    let host = |s: &Scene| play::state(&s.ctx, Caller::Local, Vec::new()).unwrap().host;
    assert!(host(&s).mouse_keyboard, "on by default");
    s.config_with("", "", "\n[host]\nmouse_keyboard = false\n");
    assert!(!host(&s).mouse_keyboard);
}

/// A session started with the setting off keeps it after the setting is
/// switched on: its streamer read it at the start. The state says both.
#[test]
fn test_a_running_session_keeps_the_value_it_started_with() {
    covers!("F-SES-09");
    let s = scene(26600);
    s.runs();
    s.config_with("", "", "\n[host]\nmouse_keyboard = false\n");
    s.start("stream-a").unwrap();
    s.config_with("", "", "\n[host]\nmouse_keyboard = true\n");
    let state = play::state(&s.ctx, Caller::Local, Vec::new()).unwrap();
    assert!(state.host.mouse_keyboard);
    assert_eq!(state.sessions.len(), 1);
    assert_eq!(state.sessions[0].mouse_keyboard, Some(false));
}

/// On is left out of the state file: a build without the field refuses
/// unknown keys, and a state without it reads as on, as its streamer had no
/// gate.
#[test]
fn test_the_state_file_names_only_an_off_value() {
    covers!("F-SES-09");
    let s = scene(27200);
    s.plant("stream-a", "owner-a", 1_800_000_000, None);
    let on = fs::read_to_string(s.state_file("stream-a")).unwrap();
    assert!(!on.contains("mouse_keyboard"), "{on}");
    assert!(s.record("stream-a").unwrap().mouse_keyboard);
    let mut record = s.record("stream-a").unwrap();
    record.mouse_keyboard = false;
    podstage_core::session::state::save(&s.ctx, &sid("stream-a"), &record).unwrap();
    let off = fs::read_to_string(s.state_file("stream-a")).unwrap();
    assert!(off.contains("\"mouse_keyboard\": false"), "{off}");
    assert!(!s.record("stream-a").unwrap().mouse_keyboard);
}

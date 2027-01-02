//! Which part the menu names when the stream is bad, and that it names none
//! when it is not. The cases marked "recorded" are series of a handheld on
//! Wi-Fi, one tuple a second; the others are made up, no recording exists.

use std::time::Duration;

use podstage_play::overlay::Hud;
use podstage_play::slow::{Cause, Second, Slow, cause, sentence};
use podstage_play::stats::Counters;
use podstage_sdlui::{Action, Router};
use podstage_testkit::covers;

/// A second of a good 60 fps stream.
const GOOD: Second = Second {
    sent: 60.0,
    lost: 0.0,
    decoded: 60.0,
    shown: 60.0,
    decode_ms: 0.7,
    host_ms: 1.5,
    late_ms: 4.0,
};

/// Seconds of (pictures that came, loss in percent).
fn lossy(seconds: &[(f64, f64)]) -> Vec<Second> {
    let second = |&(came, loss): &(f64, f64)| {
        let sent = came / (1.0 - loss / 100.0);
        Second {
            sent,
            lost: sent - came,
            decoded: came,
            shown: came,
            ..GOOD
        }
    };
    seconds.iter().map(second).collect()
}

/// Seconds of (pictures shown, pictures replaced before they were).
fn replaced(seconds: &[(f64, f64)]) -> Vec<Second> {
    let second = |&(shown, replaced): &(f64, f64)| Second {
        sent: shown + replaced,
        decoded: shown + replaced,
        shown,
        ..GOOD
    };
    seconds.iter().map(second).collect()
}

/// What the line says after each second.
fn run(asked: u32, seconds: &[Second]) -> Vec<Option<Cause>> {
    let mut slow = Slow::new(asked);
    seconds.iter().map(|s| slow.second(*s)).collect()
}

/// The causes named over a run, without the silence between them.
fn named(asked: u32, seconds: &[Second]) -> Vec<Cause> {
    let mut all: Vec<Cause> = run(asked, seconds).into_iter().flatten().collect();
    all.dedup();
    all
}

#[test]
fn a_bad_stream_names_its_part() {
    covers!("F-PLY-16");
    let frames = |fps: f64| Second {
        sent: fps,
        decoded: fps,
        shown: fps,
        ..GOOD
    };
    let cases: Vec<(&str, u32, Vec<Second>, Cause)> = vec![
        (
            "recorded: beside a large download",
            60,
            lossy(&[
                (60.0, 0.0),
                (56.9, 6.7),
                (35.9, 36.8),
                (34.9, 44.4),
                (22.8, 54.9),
                (31.0, 54.3),
                (39.8, 35.0),
                (47.8, 21.3),
                (58.8, 0.0),
                (57.8, 6.5),
            ]),
            Cause::Network,
        ),
        (
            "recorded: a line narrower than the stream",
            60,
            lossy(&[
                (58.8, 0.0),
                (16.0, 64.3),
                (2.0, 95.5),
                (8.8, 81.4),
                (5.6, 90.6),
                (0.9, 98.7),
                (0.0, 0.0),
                (3.8, 97.3),
            ]),
            Cause::Network,
        ),
        (
            "pictures held up on the way come in bursts that replace each other",
            60,
            vec![
                Second {
                    shown: 30.0,
                    decode_ms: 20.0,
                    late_ms: 180.0,
                    ..GOOD
                };
                4
            ],
            Cause::Network,
        ),
        (
            "a decoder slower than a frame",
            60,
            vec![
                Second {
                    decoded: 41.0,
                    shown: 41.0,
                    decode_ms: 110.0,
                    ..GOOD
                };
                4
            ],
            Cause::Device,
        ),
        (
            "a decoder so slow that the library throws its queue away, which counts as lost",
            60,
            vec![
                Second {
                    lost: 24.0,
                    decoded: 36.0,
                    shown: 36.0,
                    decode_ms: 180.0,
                    ..GOOD
                };
                4
            ],
            Cause::Device,
        ),
        (
            "a 120 fps stream on a 60 Hz display",
            120,
            vec![
                Second {
                    shown: 60.0,
                    ..frames(120.0)
                };
                10
            ],
            Cause::Device,
        ),
        (
            "an encoder slower than the pictures come",
            60,
            vec![
                Second {
                    host_ms: 52.0,
                    ..frames(38.0)
                };
                4
            ],
            Cause::Pc,
        ),
    ];
    for (what, asked, seconds, expected) in cases {
        assert_eq!(named(asked, &seconds), [expected], "{what}");
    }
}

#[test]
fn a_good_stream_names_nothing() {
    covers!("F-PLY-16");
    let frames = |fps: f64| Second {
        sent: fps,
        decoded: fps,
        shown: fps,
        ..GOOD
    };
    let cases: Vec<(&str, u32, Vec<Second>)> = vec![
        ("sixty a second", 60, vec![GOOD; 30]),
        (
            "recorded: single bad seconds far apart",
            60,
            lossy(&[
                (57.9, 5.0),
                (59.7, 0.0),
                (50.8, 13.3),
                (60.0, 0.0),
                (59.7, 0.0),
                (60.0, 0.0),
                (60.0, 0.0),
                (60.0, 0.0),
                (60.0, 0.0),
                (60.0, 0.0),
                (60.0, 0.0),
                (51.8, 13.3),
                (60.0, 0.0),
            ]),
        ),
        (
            "recorded: the display's phase crosses the stream's",
            60,
            replaced(&[
                (59.0, 1.0),
                (46.0, 13.0),
                (25.0, 31.0),
                (26.0, 35.0),
                (40.0, 22.0),
                (60.0, 4.0),
                (50.0, 10.0),
                (26.0, 33.0),
                (27.0, 34.0),
                (36.0, 25.0),
                (59.0, 2.0),
            ]),
        ),
        (
            "recorded: a quarter of the pictures replaced for half a minute",
            60,
            replaced(&[(44.0, 17.0), (47.0, 13.0), (40.0, 22.0), (46.0, 15.0)].repeat(8)),
        ),
        ("a game that runs at 40 fps", 60, vec![frames(40.0); 30]),
        (
            "a game that runs at 40 fps in 4K",
            60,
            vec![
                Second {
                    host_ms: 20.0,
                    ..frames(40.0)
                };
                30
            ],
        ),
        ("a game that runs at 30 fps", 120, vec![frames(30.0); 30]),
        (
            "recorded: a still or paused picture",
            60,
            vec![
                Second {
                    host_ms: 2.2,
                    ..frames(1.0)
                };
                30
            ],
        ),
        (
            "a still picture on a bad network",
            60,
            vec![
                Second {
                    sent: 2.0,
                    lost: 1.0,
                    decoded: 1.0,
                    shown: 1.0,
                    late_ms: 300.0,
                    ..GOOD
                };
                30
            ],
        ),
        (
            "a loading screen on a busy PC",
            60,
            vec![
                Second {
                    host_ms: 120.0,
                    ..frames(9.0)
                };
                30
            ],
        ),
        (
            "recorded: 4K, where a picture takes longer than a 120 fps frame",
            120,
            vec![
                Second {
                    host_ms: 8.4,
                    ..frames(119.0)
                };
                30
            ],
        ),
        (
            "a hidden window",
            60,
            vec![Second { shown: 0.0, ..GOOD }; 30],
        ),
        (
            "an older host without the time a picture took there",
            60,
            vec![
                Second {
                    host_ms: 0.0,
                    ..frames(45.0)
                };
                30
            ],
        ),
        ("nothing yet", 60, vec![Second::default(); 3]),
    ];
    for (what, asked, seconds) in cases {
        assert_eq!(named(asked, &seconds), [], "{what}");
    }
    assert_eq!(cause(60, &[]), None);
}

#[test]
fn the_line_comes_after_some_seconds_and_goes_with_them() {
    covers!("F-PLY-16");
    let bad = lossy(&[(45.0, 20.0)])[0];
    let mut seconds = vec![GOOD; 5];
    seconds.extend([bad; 4]);
    seconds.extend([GOOD; 12]);
    let says = run(60, &seconds);
    let first = says.iter().position(Option::is_some);
    let last = says.iter().rposition(Option::is_some);
    assert_eq!(first, Some(7), "with the third bad second");
    assert_eq!(last, Some(15), "until two of them are ten seconds old");
}

#[test]
fn most_seconds_decide() {
    covers!("F-PLY-16");
    let lost = lossy(&[(45.0, 20.0)])[0];
    let slow = Second {
        decoded: 41.0,
        decode_ms: 110.0,
        ..GOOD
    };
    assert_eq!(
        cause(60, &[lost, slow, slow, lost, slow, slow, lost]),
        Some(Cause::Device)
    );
    assert_eq!(
        cause(60, &[slow, slow, slow, lost, lost, lost]),
        Some(Cause::Network),
        "the network before the device"
    );
}

#[test]
fn the_counters_tell_what_a_second_was_like() {
    covers!("F-PLY-16");
    let mut c = Counters::default();
    // Frames 16 ms apart that take 2 ms on the host. The fourth took 30 ms
    // there, which is not the network's; the sixth came 80 ms late.
    for (number, host_ms, late_ms) in [
        (1, 2, 0),
        (2, 2, 0),
        (3, 2, 0),
        (4, 30, 0),
        (5, 2, 0),
        (7, 2, 80),
        (8, 2, 64),
    ] {
        let captured_us = number as u64 * 16_000;
        let arrived_us = 5_000_000 + captured_us + (host_ms + late_ms) * 1000;
        c.unit(number);
        c.timed(arrived_us, captured_us, host_ms * 1000);
        c.decoded(3_000);
    }
    let s = c.second(6, Duration::from_secs(2));
    let near = |a: f64, b: f64| (a - b).abs() < 0.001;
    assert!(near(s.sent, 4.0) && near(s.lost, 0.5), "{s:?}");
    assert!(near(s.decoded, 3.5) && near(s.shown, 3.0), "{s:?}");
    assert!(near(s.decode_ms, 3.0) && near(s.host_ms, 6.0), "{s:?}");
    assert!(near(s.late_ms, 80.0), "{s:?}");
    // The next second starts from the last frame, not from nothing.
    c.take(6, Duration::from_secs(2), None);
    c.unit(9);
    c.timed(5_000_000 + 9 * 16_000 + 200_000, 9 * 16_000, 2_000);
    let s = c.second(1, Duration::from_secs(1));
    assert!(near(s.late_ms, 134.0) && near(s.sent, 1.0), "{s:?}");
    c.take(1, Duration::from_secs(1), None);
    assert_eq!(c.second(0, Duration::from_secs(1)), Second::default());
}

#[test]
fn the_line_shows_in_the_open_menu_only() {
    covers!("F-PLY-16", "F-PLY-06");
    for (part, says) in [
        (Cause::Network, "The network loses or delays pictures."),
        (Cause::Device, "This device does not keep up."),
        (Cause::Pc, "The PC does not keep up."),
    ] {
        for lowers in [false, true] {
            assert!(sentence("en", part, lowers).starts_with(says));
            assert_ne!(sentence("de", part, lowers), sentence("en", part, lowers));
        }
        let hud = Hud::new("en", "stream-a", true);
        let mut r = Router::new(hud.screen());
        hud.set_line("60 fps".to_owned());
        hud.set_slow(Some(part));
        let drawn = |r: &mut Router| format!("{:?}", r.frame(1280.0, 9_000));
        assert!(!drawn(&mut r).contains(says), "not over the picture");
        hud.open();
        assert!(drawn(&mut r).contains(says), "{part:?}");
        hud.set_slow(None);
        assert!(!drawn(&mut r).contains(says), "gone with its cause");
        r.act(Action::Back);
    }
}

#[test]
fn a_good_stream_draws_the_menu_as_ever() {
    covers!("F-PLY-16");
    let drawn = |with: bool| {
        let hud = Hud::new("en", "stream-a", false);
        let mut r = Router::new(hud.screen());
        hud.set_line("60 fps".to_owned());
        if with {
            let mut slow = Slow::new(60);
            hud.set_slow(slow.second(GOOD));
        }
        hud.open();
        format!("{:?}", r.frame(1280.0, 9_000))
    };
    assert_eq!(drawn(true), drawn(false));
}

#[test]
fn a_bad_network_names_the_switch_only_where_it_is_off() {
    covers!("F-PLY-16");
    for (lang, switch, cable) in [
        ("en", "Lower the picture on a bad network", "cable"),
        ("de", "Bild bei schlechtem Netz senken", "Kabel"),
    ] {
        for lowers in [false, true] {
            let hud = Hud::new(lang, "stream-a", false).with_lowering(lowers);
            let mut r = Router::new(hud.screen());
            hud.set_slow(Some(Cause::Network));
            hud.open();
            let line = sentence(lang, Cause::Network, lowers);
            assert!(line.contains(cable), "{line}");
            assert_eq!(line.contains(switch), !lowers, "{line}");
            let drawn = format!("{:?}", r.frame(1280.0, 9_000));
            assert!(drawn.contains(&line), "{line}");
        }
    }
}

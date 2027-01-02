//! The parts of the stream client that need no window, no GPU and no host:
//! events, connection settings, pad mapping, the combo,
//! the overlay and the per-second figures.

use std::net::IpAddr;
use std::time::Duration;

use podstage_play::conn::{StreamConfig, default_bitrate_kbps};
use podstage_play::events::{Choice, Codec, Emitter, End, Event, Exit, Once, Reason, panicked};
use podstage_play::faults::Faults;
use podstage_play::input::Capture;
use podstage_play::overlay::Hud;
use podstage_play::pads::{Combo, PadState, button_flag};
use podstage_play::stats::Counters;
use podstage_play::ticket;
use podstage_proto::host::Over;
use podstage_sdlui::sdl3::gamepad::{Axis, Button};
use podstage_sdlui::{Action, Router};
use podstage_testkit::covers;

#[path = "model/beside.rs"]
mod beside;

const FIXTURE: &str = include_str!("fixtures/ticket.json");

#[test]
fn events_are_one_object_per_line() {
    covers!("F-PLY-02");
    let mut out = Emitter::new(Vec::new());
    let events = [
        Event::Connecting,
        Event::Connected {
            codec: Codec::Hevc,
            width: 1280,
            height: 800,
            fps: 60,
        },
        Event::Stats {
            fps: 59.9,
            decode_ms: 1.25,
            rtt_ms: 3,
            loss_pct: 0.0,
        },
        Event::Menu {
            choice: Choice::EndSession,
        },
        Event::Over { why: Over::Player },
        End::connect("stage RTSP handshake failed\nsecond line \"quoted\"").event(),
    ];
    for e in &events {
        out.emit(e);
    }
    let text = String::from_utf8(out.into_inner()).expect("utf-8");
    assert!(text.ends_with('\n'));
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l:?}: {e}")))
        .collect();
    assert_eq!(lines.len(), events.len(), "{text}");
    assert_eq!(lines[0], serde_json::json!({"event": "connecting"}));
    assert_eq!(
        lines[1],
        serde_json::json!({"event": "connected", "codec": "hevc", "width": 1280, "height": 800, "fps": 60})
    );
    assert_eq!(
        lines[2],
        serde_json::json!({"event": "stats", "fps": 59.9, "decode_ms": 1.25, "rtt_ms": 3, "loss_pct": 0.0})
    );
    assert_eq!(
        lines[3],
        serde_json::json!({"event": "menu", "choice": "end_session"})
    );
    assert_eq!(
        lines[4],
        serde_json::json!({"event": "over", "why": "player"})
    );
    assert_eq!(lines[5]["event"], "ended");
    assert_eq!(lines[5]["reason"], "error");
    assert_eq!(
        lines[5]["detail"],
        "stage RTSP handshake failed\nsecond line \"quoted\""
    );
}

#[test]
fn ends_carry_their_exit_code() {
    covers!("F-PLY-02");
    let cases = [
        (End::user("disconnect"), Reason::User, Exit::Ok, 0),
        (
            End::host("the host ended the stream"),
            Reason::Host,
            Exit::Ok,
            0,
        ),
        (End::connect("no answer"), Reason::Error, Exit::Connect, 2),
        (End::decode("no decoder"), Reason::Error, Exit::Decode, 3),
        (End::ticket("not valid"), Reason::Error, Exit::Ticket, 4),
        (End::unsealed(), Reason::Error, Exit::Unsealed, 5),
    ];
    for (end, reason, exit, code) in cases {
        assert_eq!(
            (end.reason, end.exit, end.exit as i32),
            (reason, exit, code)
        );
    }
}

#[test]
fn stream_settings_follow_the_ticket() {
    covers!("F-PLY-03");
    let t = ticket::parse(FIXTURE.as_bytes()).expect("ticket");
    let c = StreamConfig::from_ticket(&t);
    assert_eq!(c.address, "192.168.1.50");
    assert_eq!(c.rtsp_url, "rtsp://192.168.1.50:52021");
    assert_eq!((c.width, c.height, c.fps), (1280, 800, 60));
    assert!(!c.remote, "a LAN address streams with LAN packets");
    assert_eq!(
        c.key,
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
    );
    assert_eq!(c.iv[..4], [0, 0, 0, 7], "key_id big-endian starts the IV");
    assert!(c.iv[4..].iter().all(|&b| b == 0));
    assert_eq!(c.audio_config, (0x3 << 16) | (2 << 8) | 0xCA);
    assert_eq!(c.codecs, 257);
    // H.264 and HEVC, 8 bit: AV1 only when the host has neither.
    assert_eq!(c.video_formats, 0x0001 | 0x0100);

    let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    v["address"] = "fd00::50".into();
    v["codecs"] = 0x10000.into();
    let t = ticket::parse(v.to_string().as_bytes()).expect("ticket");
    let c = StreamConfig::from_ticket(&t);
    assert_eq!(c.rtsp_url, "rtsp://[fd00::50]:52021");
    assert!(!c.remote);
    assert_eq!(c.video_formats, 0x0001 | 0x0100 | 0x1000);

    for (addr, remote) in [
        ("127.0.0.1", false),
        ("10.1.2.3", false),
        ("172.16.0.9", false),
        ("169.254.1.1", false),
        ("fe80::1", false),
        ("100.64.0.7", true),
        ("203.0.113.9", true),
        ("2001:db8::1", true),
    ] {
        let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
        v["address"] = addr.into();
        let t = ticket::parse(v.to_string().as_bytes()).expect("ticket");
        assert_eq!(StreamConfig::from_ticket(&t).remote, remote, "{addr}");
        assert!(addr.parse::<IpAddr>().is_ok());
    }
}

#[test]
fn the_automatic_bitrate_follows_size_and_rate() {
    covers!("F-PLY-03");
    assert_eq!(default_bitrate_kbps(1280, 720, 60), 20_000);
    assert_eq!(default_bitrate_kbps(1280, 800, 60), 22_000);
    assert_eq!(default_bitrate_kbps(1920, 1080, 60), 40_000);
    assert_eq!(default_bitrate_kbps(2560, 1440, 60), 60_000);
    assert_eq!(default_bitrate_kbps(3840, 2160, 60), 80_000);
    assert_eq!(default_bitrate_kbps(1280, 720, 30), 10_000);
    // Above 60 fps the rate grows with the square root.
    assert_eq!(default_bitrate_kbps(1280, 800, 90), 27_000);
}

#[test]
fn pad_state_maps_to_the_protocol_buttons() {
    covers!("F-PLY-05");
    // SDL button, GameStream flag (Limelight.h).
    let table = [
        (Button::South, 0x1000),
        (Button::East, 0x2000),
        (Button::West, 0x4000),
        (Button::North, 0x8000),
        (Button::DPadUp, 0x0001),
        (Button::DPadDown, 0x0002),
        (Button::DPadLeft, 0x0004),
        (Button::DPadRight, 0x0008),
        (Button::Start, 0x0010),
        (Button::Back, 0x0020),
        (Button::LeftStick, 0x0040),
        (Button::RightStick, 0x0080),
        (Button::LeftShoulder, 0x0100),
        (Button::RightShoulder, 0x0200),
        (Button::Guide, 0x0400),
        (Button::RightPaddle1, 0x01_0000),
        (Button::LeftPaddle1, 0x02_0000),
        (Button::RightPaddle2, 0x04_0000),
        (Button::LeftPaddle2, 0x08_0000),
        (Button::Touchpad, 0x10_0000),
        (Button::Misc1, 0x20_0000),
    ];
    for (button, flag) in table {
        assert_eq!(button_flag(button), Some(flag), "{button:?}");
        let mut s = PadState::default();
        s.button(button, true);
        assert_eq!(s.buttons, flag, "{button:?}");
        s.button(button, false);
        assert_eq!(s.buttons, 0, "{button:?}");
    }
    assert_eq!(button_flag(Button::Misc2), None);

    let mut s = PadState::default();
    s.axis(Axis::LeftX, -32768);
    s.axis(Axis::LeftY, -32768);
    s.axis(Axis::RightX, 32767);
    s.axis(Axis::RightY, 1000);
    s.axis(Axis::TriggerLeft, 32767);
    s.axis(Axis::TriggerRight, 16384);
    // SDL counts Y downwards, GameStream upwards; triggers are one byte.
    assert_eq!((s.left_x, s.left_y), (-32768, 32767));
    assert_eq!((s.right_x, s.right_y), (32767, -1000));
    assert_eq!((s.left_trigger, s.right_trigger), (255, 127));
}

#[test]
fn the_combo_opens_the_overlay_after_one_second() {
    covers!("F-PLY-06");
    let all = 0x0020 | 0x0010 | 0x0100 | 0x0200;
    let mut c = Combo::default();
    c.update(all & !0x0200, 0);
    assert!(!c.due(5_000), "three of four buttons");
    c.update(all, 100);
    assert!(!c.due(1_099));
    assert!(c.due(1_100));
    assert!(!c.due(1_200), "once per hold");
    c.update(all | 0x1000, 1_300);
    assert!(!c.due(3_000), "still the same hold");
    c.update(0, 3_100);
    c.update(all, 3_200);
    c.update(all & !0x0020, 3_700);
    assert!(!c.due(4_300), "a hold that broke starts again");
}

fn hud() -> (Hud, Router) {
    hud_of(false)
}

/// Of a device that plays, or of one beside it (`guest`).
fn hud_of(guest: bool) -> (Hud, Router) {
    let hud = Hud::new("en", "stream-a", false).beside(guest);
    let router = Router::new(hud.screen());
    (hud, router)
}

#[test]
fn overlay_choice_is_reported_once() {
    covers!("F-PLY-06");
    let (hud, mut r) = hud();
    assert!(!hud.is_open() && !hud.visible());
    // Closed, the overlay takes nothing.
    r.act(Action::Confirm);
    assert_eq!(hud.take_choice(), None);

    hud.open();
    assert!(hud.is_open());
    r.act(Action::Confirm);
    assert_eq!(hud.take_choice(), Some(Choice::Disconnect));
    assert!(!hud.is_open());
    assert_eq!(hud.take_choice(), None, "reported once");
    hud.open();
    r.act(Action::Confirm);
    r.act(Action::Hold(podstage_sdlui::input::Button::Y));
    assert_eq!(hud.take_choice(), None, "the first choice stands");
}

#[test]
fn end_session_needs_the_hold() {
    covers!("F-PLY-06");
    let (hud, mut r) = hud();
    hud.open();
    r.act(Action::Move(podstage_sdlui::Dir::Down));
    r.act(Action::Move(podstage_sdlui::Dir::Down));
    r.act(Action::Confirm);
    assert_eq!(hud.take_choice(), None, "Confirm never ends the session");
    r.act(Action::Hold(podstage_sdlui::input::Button::Y));
    assert_eq!(hud.take_choice(), Some(Choice::EndSession));
}

#[test]
fn the_stats_entry_toggles_and_back_closes() {
    covers!("F-PLY-06", "F-PLY-08");
    let (hud, mut r) = hud();
    hud.open();
    r.act(Action::Move(podstage_sdlui::Dir::Down));
    r.act(Action::Confirm);
    assert!(hud.stats(), "stats on");
    assert!(hud.is_open(), "the menu stays for the next entry");
    r.act(Action::Confirm);
    assert!(!hud.stats(), "stats off");
    r.act(Action::Back);
    assert!(!hud.is_open());
    assert_eq!(hud.take_choice(), None);
    let on = Hud::new("en", "stream-a", true);
    assert!(on.stats() && on.visible() && !on.is_open());
}

#[test]
fn the_way_back_shows_over_the_first_pictures() {
    covers!("F-PLY-06");
    for (pad, says) in [
        (true, "hold Select + Start + L1 + R1"),
        (false, "Ctrl + Alt + Shift + M"),
    ] {
        let (hud, mut r) = hud();
        let drawn = |r: &mut Router, at: u64| format!("{:?}", r.frame(1280.0, at));
        assert!(!drawn(&mut r, 900).contains("Back to the client"));
        assert!(hud.pictured(pad, 1_000), "the first picture starts it");
        assert!(!hud.pictured(pad, 1_016), "and only that one");
        assert!(hud.visible() && hud.moves() && !hud.is_open());
        let full = drawn(&mut r, 3_000);
        assert!(
            full.contains(says) && full.contains("Opacity(1.0)"),
            "{full}"
        );
        let half = drawn(&mut r, 6_500);
        assert!(
            half.contains(says) && half.contains("Opacity(0.5)"),
            "{half}"
        );
        assert!(r.redraw_due(6_600), "it fades over a still picture too");
        assert!(!drawn(&mut r, 7_000).contains(says));
        assert!(!hud.visible() && !hud.moves());
        assert!(!hud.pictured(pad, 9_000), "once a stream");
    }
    // The Steam button of this device's own beside it, for a pad only.
    for (pad, named) in [(true, true), (false, false)] {
        let steam = "l4:hold=1500".parse().ok();
        let hud = Hud::new("en", "stream-a", false).with_steam(steam);
        let mut r = Router::new(hud.screen());
        hud.pictured(pad, 1_000);
        let drawn = format!("{:?}", r.frame(1280.0, 3_000));
        assert_eq!(drawn.contains("Steam: hold L4 for 1.5 s"), named);
        assert!(drawn.contains("Back to the client"));
    }
    // Who opens the menu knows the way.
    let (hud, mut r) = hud();
    hud.pictured(true, 1_000);
    hud.open();
    r.act(Action::Back);
    assert!(!hud.visible());
}

#[test]
fn figures_count_a_second() {
    covers!("F-PLY-08");
    let mut c = Counters::default();
    for n in [1, 2, 3, 6, 7] {
        c.unit(n);
    }
    c.decoded(2_000);
    c.decoded(1_000);
    let Event::Stats {
        fps,
        decode_ms,
        rtt_ms,
        loss_pct,
    } = c.take(30, Duration::from_millis(500), Some(4))
    else {
        panic!("stats")
    };
    assert_eq!(fps, 60.0);
    assert_eq!(decode_ms, 1.5);
    assert_eq!(rtt_ms, 4);
    // Frames 4 and 5 never came: 2 of 7.
    assert_eq!(loss_pct, 28.6);
    // The next second starts empty but keeps the last frame number.
    c.unit(8);
    let Event::Stats {
        loss_pct,
        decode_ms,
        ..
    } = c.take(0, Duration::from_secs(1), None)
    else {
        panic!("stats")
    };
    assert_eq!((loss_pct, decode_ms), (0.0, 0.0));
}

/// What reached the wire: arrivals with their kind, states with buttons.
#[test]
fn a_panic_ends_once_without_its_message() {
    covers!("F-PLY-02");
    let done = Once::default();
    assert!(done.first());
    assert!(!done.first(), "ended is written once");
    let at = std::panic::Location::caller();
    let end = panicked(Some(at), true);
    assert_eq!((end.reason, end.exit), (Reason::Error, Exit::Connect));
    assert_eq!(
        end.detail,
        format!("podstage-play failed at {}:{}", at.file(), at.line())
    );
    assert_eq!(
        panicked(None, false).exit,
        Exit::Ticket,
        "before the ticket was taken"
    );
}

#[test]
fn debug_output_holds_no_key() {
    covers!("F-PLY-01", "F-PLY-03");
    let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    v["keys"]["key"] = "a1b2c3d4e5f60718293a4b5c6d7e8f90".into();
    let t = ticket::parse(v.to_string().as_bytes()).expect("ticket");
    let c = StreamConfig::from_ticket(&t);
    for text in [format!("{t:?}"), format!("{c:?}"), format!("{:#?}", t.keys)] {
        assert!(text.contains("<redacted>"), "{text}");
        assert!(!text.contains("a1b2"), "{text}");
        assert!(!text.contains("161, 178"), "{text}");
        assert!(!text.contains("[161"), "{text}");
    }
    assert!(format!("{t:?}").contains("key_id: 7"));
}

#[test]
fn a_repeating_fault_is_written_once_and_counted() {
    covers!("F-PLY-02");
    let mut faults = Faults::default();
    assert_eq!(
        faults.first("draw", "lost").as_deref(),
        Some("podstage-play: draw: lost")
    );
    for _ in 0..3 {
        assert_eq!(faults.first("draw", "lost"), None);
    }
    assert!(faults.first("sound", "bad").is_some());
    assert_eq!(faults.summary(), ["podstage-play: draw: 4 times"]);
}

/// With `host.mouse_keyboard` off the session drops the pointer's input: a
/// captured pointer would be trapped over a stream that ignores it.
#[test]
fn the_pointer_is_captured_only_for_a_session_that_takes_it() {
    covers!("F-PLY-05");
    let streaming = |mouse_keyboard| Capture {
        connected: true,
        focused: true,
        menu: false,
        absolute: false,
        mouse_keyboard,
    };
    assert!(streaming(true).wanted());
    assert!(!streaming(false).wanted());
    for c in [
        Capture {
            connected: false,
            ..streaming(true)
        },
        Capture {
            focused: false,
            ..streaming(true)
        },
        Capture {
            menu: true,
            ..streaming(true)
        },
        Capture {
            absolute: true,
            ..streaming(true)
        },
    ] {
        assert!(!c.wanted());
    }
}

/// The launch carries the display's rate in hundredths; the stream's `fps`
/// stays whole.
#[test]
fn the_launch_carries_the_exact_display_rate() {
    covers!("F-PLY-03");
    let mut t = ticket::parse(FIXTURE.as_bytes()).expect("ticket");
    assert_eq!(StreamConfig::from_ticket(&t).refresh_x100, 6000);
    t.fps_millihz = Some(59_940);
    let c = StreamConfig::from_ticket(&t);
    assert_eq!((c.fps, c.refresh_x100), (60, 5994));
}

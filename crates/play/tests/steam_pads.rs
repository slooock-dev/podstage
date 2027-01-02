//! What a Steam pad read without Steam Input sends, through a recorder: its
//! trackpads, motion and buttons per surface, and what the Deck's Steam menu
//! takes. Which virtual pad the host makes of it is `podstage-host`'s test
//! (`engine::library`).

use podstage_play::ffi::consts::*;
use podstage_play::pads::{
    LEFT_TRACKPAD_CLICK, PadInfo, PadState, Pads, Phase, Rules, Seen, Touch, Wire,
};
use podstage_play::trackpad::{CLICK_DOWN, LEFT, RIGHT, RightTrackpad};
use podstage_proto::api::Surface;
use podstage_sdlui::controller::Controller;
use podstage_sdlui::sdl3::gamepad::{Axis, Button};
use podstage_sdlui::steam::{Focus, Traits};
use podstage_testkit::covers;

/// One line a message.
#[derive(Default)]
struct Recorder(Vec<String>);

impl Wire for Recorder {
    fn arrival(&mut self, index: u8, mask: u16, kind: u8, buttons: u32, caps: u16) {
        self.0.push(format!(
            "arrival {index} mask {mask:b} kind {kind} buttons {buttons:x} caps {caps:x}"
        ));
    }
    fn state(&mut self, index: u8, mask: u16, s: &PadState) {
        self.0.push(format!(
            "state {index} mask {mask:b} buttons {:x} left {}",
            s.buttons, s.left_x
        ));
    }
    fn touch(&mut self, index: u8, t: &Touch) {
        self.0.push(format!(
            "touch {index} pad {} finger {} {:?} {:?}",
            t.touchpad, t.finger, t.phase, t.at
        ));
    }
    fn motion(&mut self, index: u8, kind: u8, v: [f32; 3]) {
        self.0.push(format!("motion {index} kind {kind} {v:.1?}"));
    }
    fn travel(&mut self, dx: i16, dy: i16) {
        self.0.push(format!("mouse {dx} {dy}"));
    }
    fn click(&mut self, down: bool) {
        self.0.push(format!("click {down}"));
    }
}

const DECK: Traits = Traits {
    vendor: 0x28de,
    product: 0x1205,
    touchpads: 2,
    steam_handle: false,
    accel: true,
    gyro: true,
};
/// Steam's pad for it, with its ids.
const VIRTUAL: Traits = Traits {
    steam_handle: true,
    touchpads: 0,
    accel: false,
    gyro: false,
    ..DECK
};
const DUALSENSE: Traits = Traits {
    vendor: 0x054c,
    product: 0x0ce6,
    touchpads: 1,
    ..DECK
};

/// Gaming Mode with a session on `surface`.
fn on(surface: Surface) -> Rules {
    sent_as(surface, Controller::Automatic)
}

fn sent_as(surface: Surface, controller: Controller) -> Rules {
    Rules {
        gaming: true,
        raw: false,
        right: RightTrackpad::of(Some(surface), false, controller),
        mouse: true,
        controller,
    }
}

fn seen(traits: Traits, kind: u8) -> Seen {
    Seen::new(kind, traits, |_| true)
}

/// A running stream with one pad, 7, whose program has the input.
fn running(traits: Traits, rules: Rules) -> Pads<Recorder> {
    let mut pads = Pads::new(Recorder::default(), rules);
    assert_eq!(pads.added(7, seen(traits, PAD_UNKNOWN)), Some(0));
    pads.focus(Focus::Program, true);
    pads.announce();
    pads
}

/// What `f` sends.
fn sent(pads: &mut Pads<Recorder>, f: impl FnOnce(&mut Pads<Recorder>)) -> Vec<String> {
    let from = pads.wire().0.len();
    f(pads);
    pads.wire().0[from..].to_vec()
}

/// A finger that does not press.
fn touch(touchpad: usize, phase: Phase, at: (f32, f32)) -> Touch {
    Touch {
        touchpad,
        finger: 0,
        phase,
        at,
        force: 0.03,
    }
}

const ALL_CAPS: u16 = CAP_TRIGGERS_RUMBLE | CAP_TOUCHPAD | CAP_DUAL_TOUCHPAD | CAP_ACCEL | CAP_GYRO;
const BACK_BUTTONS: u32 = 0x0f_0000;
/// Guide and Misc.
const STEAMS: u32 = 0x20_0400;
const RIGHT_CLICK: u32 = 0x10_0000;

#[test]
fn a_raw_steam_pad_says_what_it_has() {
    covers!("F-PLY-05");
    let steam = on(Surface::Bigpicture);
    let deck = PadInfo::of(&seen(DECK, PAD_UNKNOWN), &steam, true);
    assert_eq!((deck.kind, deck.caps), (PAD_STEAM, ALL_CAPS));
    // The kind and caps the host's test takes for a Deck.
    assert_eq!((deck.kind, deck.caps), (4, 0x013b));
    assert_eq!(deck.buttons & BACK_BUTTONS, BACK_BUTTONS);
    assert_eq!(deck.buttons & STEAMS, 0, "Steam and Quick Access");
    let clicks = LEFT_TRACKPAD_CLICK | RIGHT_CLICK;
    assert_eq!(deck.buttons & clicks, clicks);
    let launcher = PadInfo::of(&seen(DECK, PAD_UNKNOWN), &on(Surface::Podstage), true);
    assert_eq!(launcher.buttons & clicks, LEFT_TRACKPAD_CLICK);

    // In doubt it is the plain pad an unknown one is.
    let plain = PadInfo::of(&seen(DECK, PAD_UNKNOWN), &steam, false);
    assert_eq!((plain.kind, plain.caps), (PAD_UNKNOWN, CAP_TRIGGERS_RUMBLE));
    assert_eq!(plain.buttons & (clicks | STEAMS), 0);

    // Another pad keeps its kind and says what it has.
    let ps = PadInfo::of(&seen(DUALSENSE, PAD_PS), &steam, true);
    let caps = CAP_TRIGGERS_RUMBLE | CAP_TOUCHPAD | CAP_ACCEL | CAP_GYRO;
    assert_eq!((ps.kind, ps.caps), (PAD_PS, caps));
    // On a desktop Steam makes a mouse of the trackpads itself.
    let desktop = Rules {
        gaming: false,
        ..steam
    };
    let deck = PadInfo::of(&seen(DECK, PAD_UNKNOWN), &desktop, true);
    assert_eq!(deck.caps & (CAP_TOUCHPAD | CAP_DUAL_TOUCHPAD), 0);
    assert_eq!(deck.buttons & clicks, 0);
}

/// With Steam Input on the client sees Steam's pad alone: every message is
/// the one it was, whatever ids the pad bears and whoever has the input.
#[test]
fn with_steam_input_on_nothing_changes() {
    covers!("F-PLY-05");
    let every: u32 = 0x3f_f7ff;
    for surface in [Surface::Bigpicture, Surface::Podstage] {
        let mut pads = Pads::new(Recorder::default(), on(surface));
        pads.added(7, seen(VIRTUAL, PAD_UNKNOWN));
        pads.announce();
        pads.focus(Focus::Program, true);
        pads.focus(Focus::Steam, true);
        for (b, down) in [(Button::Guide, true), (Button::Guide, false)] {
            pads.button(7, b, down, 0, true);
        }
        pads.button(7, Button::Touchpad, true, 0, true);
        pads.focus(Focus::Unknown, true);
        assert!(pads.listens(7));
        assert!(!pads.motion_asked(0, MOTION_GYRO, 100));
        assert_eq!(
            pads.wire().0,
            [
                &format!("arrival 0 mask 1 kind 0 buttons {every:x} caps 3")[..],
                "state 0 mask 1 buttons 0 left 0",
                "state 0 mask 1 buttons 400 left 0",
                "state 0 mask 1 buttons 0 left 0",
                "state 0 mask 1 buttons 100000 left 0",
            ],
            "{surface:?}"
        );
    }
}

#[test]
fn the_sessions_steam_gets_both_trackpads() {
    covers!("F-PLY-05");
    let mut pads = running(DECK, on(Surface::Bigpicture));
    let press = Touch {
        force: CLICK_DOWN,
        ..touch(RIGHT, Phase::Move, (0.75, 0.5))
    };
    let got = sent(&mut pads, |p| {
        p.touch(7, &touch(LEFT, Phase::Down, (0.25, 0.5)), 0, true);
        p.touch(7, &touch(RIGHT, Phase::Down, (0.5, 0.5)), 0, true);
        p.touch(7, &press, 0, true);
        p.button(7, Button::Touchpad, true, 0, true);
        // The firmware's click comes on top: still one click.
        p.button(7, Button::Misc2, true, 0, true);
        p.button(7, Button::Misc2, false, 0, true);
        p.touch(7, &touch(RIGHT, Phase::Up, (0.75, 0.5)), 0, true);
    });
    assert_eq!(
        got,
        [
            "touch 0 pad 0 finger 0 Down (0.25, 0.5)",
            "touch 0 pad 1 finger 0 Down (0.5, 0.5)",
            "touch 0 pad 1 finger 0 Move (0.75, 0.5)",
            "state 0 mask 1 buttons 100000 left 0",
            "state 0 mask 1 buttons 4100000 left 0",
            "state 0 mask 1 buttons 4000000 left 0",
            "touch 0 pad 1 finger 0 Up (0.75, 0.5)",
        ]
    );
}

/// A stroke to the right with a press at its end.
fn stroke(p: &mut Pads<Recorder>) {
    p.touch(7, &touch(RIGHT, Phase::Down, (0.5, 0.5)), 0, true);
    p.touch(7, &touch(RIGHT, Phase::Move, (0.6, 0.5)), 0, true);
    let press = Touch {
        force: CLICK_DOWN,
        ..touch(RIGHT, Phase::Move, (0.6, 0.5))
    };
    p.touch(7, &press, 0, true);
    p.touch(7, &touch(RIGHT, Phase::Up, (0.0, 0.0)), 0, true);
}

#[test]
fn the_right_trackpad_is_the_mouse_on_the_launcher_surface() {
    covers!("F-PLY-05", "F-LCH-01");
    let got = sent(&mut running(DECK, on(Surface::Podstage)), stroke);
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(got[0].starts_with("mouse ") && got[0].ends_with(" 0"));
    assert_eq!(got[1..], ["click true", "click false"]);
    // A session without mouse and keyboard gets neither, and a desktop,
    // where Steam moves the mouse already, no second one.
    for (gaming, mouse) in [(true, false), (false, true)] {
        let rules = Rules {
            gaming,
            mouse,
            ..on(Surface::Podstage)
        };
        let got = sent(&mut running(DECK, rules), stroke);
        assert!(got.is_empty(), "{rules:?}: {got:?}");
    }
}

/// A Deck sent as another controller: that one's kind and no more than it
/// has, the right trackpad the mouse on Big Picture too, the left one
/// nothing.
#[test]
fn a_deck_can_be_sent_as_another_controller() {
    covers!("F-PLY-19", "F-PLY-05");
    const MOTION: u16 = CAP_ACCEL | CAP_GYRO;
    for (controller, kind, more) in [
        (Controller::Xbox, PAD_XBOX, 0),
        (Controller::PlayStation, PAD_PS, MOTION),
    ] {
        let rules = sent_as(Surface::Bigpicture, controller);
        let deck = PadInfo::of(&seen(DECK, PAD_UNKNOWN), &rules, true);
        assert_eq!((deck.kind, deck.caps), (kind, CAP_TRIGGERS_RUMBLE | more));
        assert_eq!(deck.buttons & (LEFT_TRACKPAD_CLICK | RIGHT_CLICK), 0);
        assert_eq!(deck.buttons & STEAMS, 0, "Steam and Quick Access");

        let mut pads = running(DECK, rules);
        let got = sent(&mut pads, stroke);
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got[0].starts_with("mouse ") && got[0].ends_with(" 0"));
        assert_eq!(got[1..], ["click true", "click false"]);
        let got = sent(&mut pads, |p| {
            p.touch(7, &touch(LEFT, Phase::Down, (0.25, 0.5)), 0, true);
            p.button(7, Button::Touchpad, true, 0, true);
            p.button(7, Button::Touchpad, false, 0, true);
            p.touch(7, &touch(LEFT, Phase::Up, (0.25, 0.5)), 0, true);
        });
        assert!(got.is_empty(), "{controller:?}: {got:?}");
        let asks = pads.motion_asked(0, MOTION_GYRO, 100);
        assert_eq!(asks, more != 0, "{controller:?}");

        // Every other pad as well: Steam's own of the Deck, a DualSense.
        let steams = PadInfo::of(&seen(VIRTUAL, PAD_XBOX), &rules, true);
        assert_eq!((steams.kind, steams.caps), (kind, CAP_TRIGGERS_RUMBLE));
        let ps = PadInfo::of(&seen(DUALSENSE, PAD_PS), &rules, true);
        let whole = if more == 0 { 0 } else { more | CAP_TOUCHPAD };
        assert_eq!((ps.kind, ps.caps), (kind, CAP_TRIGGERS_RUMBLE | whole));
    }
}

#[test]
fn steam_and_quick_access_stay_on_the_deck() {
    covers!("F-PLY-05");
    let mut pads = running(DECK, on(Surface::Bigpicture));
    let got = sent(&mut pads, |p| {
        for b in [Button::Guide, Button::Misc1, Button::RightPaddle1] {
            p.button(7, b, true, 0, true);
        }
    });
    assert_eq!(got, ["state 0 mask 1 buttons 10000 left 0"]);
}

#[test]
fn motion_goes_out_when_asked_and_no_faster() {
    covers!("F-PLY-05");
    let mut pads = running(DECK, on(Surface::Bigpicture));
    const MS: u64 = 1_000_000;
    let second = |p: &mut Pads<Recorder>| {
        for at in 0..250 {
            p.motion(7, MOTION_GYRO, [1.0, 0.0, -0.5], at * 4 * MS, true);
        }
    };
    assert!(sent(&mut pads, second).is_empty(), "not asked");
    assert!(pads.motion_asked(0, MOTION_GYRO, 100));
    let got = sent(&mut pads, second);
    assert!((99..=101).contains(&got.len()), "{} of 100", got.len());
    // Degrees, where SDL has radians.
    assert_eq!(got[0], "motion 0 kind 2 [57.3, 0.0, -28.6]");
    let accel = |p: &mut Pads<Recorder>| p.motion(7, MOTION_ACCEL, [0.0, 9.8, 0.0], 0, true);
    assert!(sent(&mut pads, accel).is_empty(), "not asked for");
    assert!(pads.motion_asked(0, MOTION_ACCEL, 100));
    assert_eq!(sent(&mut pads, accel), ["motion 0 kind 1 [0.0, 9.8, 0.0]"]);
    assert!(pads.motion_asked(0, MOTION_GYRO, 0));
    assert!(sent(&mut pads, second).is_empty(), "ended");
    assert!(!pads.motion_asked(5, MOTION_GYRO, 100), "no pad there");
}

/// Everything held when the menu opens is let go once, nothing gets through
/// while it is open, and what is still held at its end stays unknown to the
/// host until it is pressed anew.
#[test]
fn the_steam_menu_takes_the_raw_pad() {
    covers!("F-PLY-05");
    const COMBO: [Button; 4] = [
        Button::Back,
        Button::Start,
        Button::LeftShoulder,
        Button::RightShoulder,
    ];
    let mut pads = running(DECK, on(Surface::Bigpicture));
    pads.motion_asked(0, MOTION_GYRO, 100);
    let hold = |p: &mut Pads<Recorder>| {
        p.button(7, Button::South, true, 0, true);
        p.touch(7, &touch(LEFT, Phase::Down, (0.5, 0.5)), 0, true);
        p.motion(7, MOTION_GYRO, [1.0; 3], 1 << 40, true);
    };
    assert_eq!(sent(&mut pads, hold).len(), 3);
    assert_eq!(
        sent(&mut pads, |p| p.focus(Focus::Steam, true)),
        [
            "state 0 mask 1 buttons 0 left 0",
            "touch 0 pad 0 finger 0 Cancel (0.0, 0.0)",
            "motion 0 kind 2 [0.0, 0.0, 0.0]",
        ]
    );
    assert!(!pads.listens(7), "nor does the overlay read it");
    let inside = sent(&mut pads, |p| {
        p.touch(7, &touch(LEFT, Phase::Move, (0.6, 0.5)), 0, true);
        p.button(7, Button::East, true, 0, true);
        p.change(7, 0, true, |s| s.axis(Axis::LeftX, 99));
        p.motion(7, MOTION_GYRO, [1.0; 3], 1 << 41, true);
        for b in COMBO {
            p.button(7, b, true, 0, true);
        }
        assert!(!p.combo_due(5000), "the combo is Steam's there");
        for b in COMBO {
            p.button(7, b, false, 0, true);
        }
    });
    assert!(inside.is_empty(), "{inside:?}");
    // It closes on B, still held; the stick is where it is.
    let back = sent(&mut pads, |p| {
        p.focus(Focus::Program, true);
        p.touch(7, &touch(LEFT, Phase::Move, (0.7, 0.5)), 0, true);
        p.touch(7, &touch(LEFT, Phase::Up, (0.7, 0.5)), 0, true);
        p.button(7, Button::East, false, 0, true);
        p.button(7, Button::East, true, 0, true);
        p.touch(7, &touch(LEFT, Phase::Down, (0.1, 0.5)), 0, true);
    });
    assert_eq!(
        back,
        [
            "state 0 mask 1 buttons 0 left 99",
            "state 0 mask 1 buttons 2000 left 99",
            "touch 0 pad 0 finger 0 Down (0.1, 0.5)",
        ]
    );
}

#[test]
fn the_steam_menu_lets_go_of_the_mouse_button() {
    covers!("F-PLY-05");
    let mut pads = running(DECK, on(Surface::Podstage));
    let got = sent(&mut pads, |p| {
        p.touch(7, &touch(RIGHT, Phase::Down, (0.5, 0.5)), 0, true);
        p.button(7, Button::Misc2, true, 0, true);
        p.focus(Focus::Steam, true);
        p.touch(7, &touch(RIGHT, Phase::Move, (0.9, 0.5)), 0, true);
        p.button(7, Button::Misc2, false, 0, true);
        p.button(7, Button::Misc2, true, 0, true);
        p.focus(Focus::Program, true);
        // The finger that lay on it moves nothing until it is lifted.
        p.touch(7, &touch(RIGHT, Phase::Move, (0.1, 0.5)), 0, true);
    });
    let mouse: Vec<_> = got.iter().filter(|l| !l.starts_with("state")).collect();
    assert_eq!(mouse, ["click true", "click false"]);
}

/// The menu closes while our overlay is open: the overlay's end brings the
/// pad back, once.
#[test]
fn the_steam_menu_and_the_overlay_do_not_undo_each_other() {
    covers!("F-PLY-05", "F-PLY-06");
    let mut pads = running(DECK, on(Surface::Bigpicture));
    pads.focus(Focus::Steam, false);
    let got = sent(&mut pads, |p| {
        p.resume();
        p.focus(Focus::Program, false);
        p.button(7, Button::South, true, 0, false);
    });
    assert!(got.is_empty(), "{got:?}");
    assert!(pads.listens(7));
    let got = sent(&mut pads, |p| p.resume());
    assert_eq!(got, ["state 0 mask 1 buttons 0 left 0"]);
}

/// Without a word from gamescope a game could be played from inside the
/// Steam menu, so the pad is the plain one: buttons and sticks go on, the
/// rest is off. The word makes it whole.
#[test]
fn without_gamescopes_word_the_pad_is_plain() {
    covers!("F-PLY-05");
    for surface in [Surface::Bigpicture, Surface::Podstage] {
        let mut pads = Pads::new(Recorder::default(), on(surface));
        pads.added(7, seen(DECK, PAD_UNKNOWN));
        pads.announce();
        assert!(pads.wire().0[0].starts_with("arrival 0 mask 1 kind 0"));
        let got = sent(&mut pads, |p| {
            assert!(!p.motion_asked(0, MOTION_GYRO, 100));
            stroke(p);
            for b in [Button::Misc2, Button::Touchpad, Button::Guide] {
                p.button(7, b, true, 0, true);
            }
            p.motion(7, MOTION_GYRO, [1.0; 3], 1 << 40, true);
            p.button(7, Button::South, true, 0, true);
        });
        assert_eq!(got, ["state 0 mask 1 buttons 1000 left 0"], "{surface:?}");
        // The plain one is gone before the whole one comes, or the host
        // would keep the pad it made; its state is unlike the next, or
        // moonlight-common-c would make one of both. A held button stays
        // with the old one.
        let got = sent(&mut pads, |p| p.focus(Focus::Program, true));
        let from = got
            .iter()
            .position(|l| l.contains("mask 0 "))
            .expect("gone");
        assert_eq!(got.len(), from + 3, "{got:?}");
        assert!(got[from + 1].starts_with("arrival 0 mask 1 kind 4"));
        assert_eq!(got[from], "state 0 mask 0 buttons 40000000 left 0");
        assert_eq!(got[from + 2], "state 0 mask 1 buttons 0 left 0");
        // And back, when gamescope is gone.
        let got = sent(&mut pads, |p| p.focus(Focus::Unknown, true));
        assert!(got.iter().any(|l| l.starts_with("arrival 0 mask 1 kind 0")));
    }
}

#[test]
fn the_controller_and_steams_pad_of_it_are_one_pad() {
    covers!("F-PLY-05");
    let rules = on(Surface::Bigpicture);
    let plain = Traits {
        product: 0x11ff,
        steam_handle: false,
        ..VIRTUAL
    };
    // Raw first: Steam's pad gets no slot, with the Deck's ids or its own.
    // Steam Input is on then and reads the trackpads itself, so the raw pad
    // sends buttons and sticks only.
    let mut pads = running(DECK, rules);
    let got = sent(&mut pads, |p| {
        assert_eq!(p.added(8, seen(VIRTUAL, PAD_UNKNOWN)), None);
        assert_eq!(p.added(9, seen(plain, PAD_UNKNOWN)), None);
        p.button(8, Button::South, true, 0, true);
    });
    assert_eq!(got.len(), 3, "once made plain: {got:?}");
    assert!(got[1].starts_with("arrival 0 mask 1 kind 0") && got[1].ends_with(" caps 3"));
    assert!(!pads.listens(8) && pads.listens(7));
    // Steam's pad of another controller is another pad.
    let other = Traits {
        vendor: 0x045e,
        product: 0x0b12,
        ..VIRTUAL
    };
    assert_eq!(pads.added(10, seen(other, PAD_XBOX)), Some(1));
    // Both of Steam's are gone: whole again.
    let got = sent(&mut pads, |p| {
        p.removed(8);
        p.removed(9);
    });
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(got[1].starts_with("arrival 0 mask 11 kind 4"), "{got:?}");

    // Steam's first: it leaves before the raw one arrives in its place.
    let mut pads = running(VIRTUAL, rules);
    let got = sent(&mut pads, |p| {
        assert_eq!(p.added(8, seen(DECK, PAD_UNKNOWN)), Some(0))
    });
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0], "state 0 mask 0 buttons 40000000 left 0");
    assert!(got[1].starts_with("arrival 0 mask 1 kind 0"));
    // The raw one goes: Steam's pad is the pad again.
    let got = sent(&mut pads, |p| assert_eq!(p.removed(8), Some(0)));
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(got[1].starts_with("arrival 0 mask 1 kind 0"), "{got:?}");
    assert_eq!((pads.index(7), pads.index(8)), (Some(0), None));
}

/// A Deck shows Steam's pad with Steam Input off too: the controller is sent
/// whole beside it, in whatever order SDL finds them.
#[test]
fn with_steam_input_off_steams_pad_does_not_make_the_controller_plain() {
    covers!("F-PLY-05");
    let rules = Rules {
        raw: true,
        ..on(Surface::Bigpicture)
    };
    let mut pads = running(DECK, rules);
    let got = sent(&mut pads, |p| {
        assert_eq!(p.added(8, seen(VIRTUAL, PAD_UNKNOWN)), None);
        p.button(8, Button::South, true, 0, true);
    });
    assert!(got.is_empty(), "{got:?}");
    assert!(!pads.listens(8) && pads.listens(7));

    let mut pads = running(VIRTUAL, rules);
    let got = sent(&mut pads, |p| {
        assert_eq!(p.added(8, seen(DECK, PAD_UNKNOWN)), Some(0))
    });
    assert_eq!(got[0], "state 0 mask 0 buttons 40000000 left 0");
    assert!(got[1].starts_with("arrival 0 mask 1 kind 4"), "{got:?}");
    // Nobody says who has the input: plain, as without Steam's pad.
    let got = sent(&mut pads, |p| p.focus(Focus::Unknown, true));
    assert!(got.iter().any(|l| l.starts_with("arrival 0 mask 1 kind 0")));
}

#[test]
fn a_dualsense_sends_both_fingers() {
    covers!("F-PLY-05");
    let rules = Rules {
        gaming: false,
        ..on(Surface::Podstage)
    };
    let mut pads = running(DUALSENSE, rules);
    let got = sent(&mut pads, |p| {
        for finger in 0..3 {
            let t = Touch {
                finger,
                // Its click is a switch: force makes none.
                force: 1.0,
                ..touch(0, Phase::Down, (0.5, 0.5))
            };
            p.touch(7, &t, 0, true);
        }
        p.button(7, Button::Touchpad, true, 0, true);
    });
    assert_eq!(
        got,
        [
            "touch 0 pad 0 finger 0 Down (0.5, 0.5)",
            "touch 0 pad 0 finger 1 Down (0.5, 0.5)",
            "state 0 mask 1 buttons 100000 left 0",
        ]
    );
}

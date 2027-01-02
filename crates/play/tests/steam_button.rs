//! The Steam button of this device's own: when its buttons are Guide, and
//! what of them the game gets, by time.

use podstage_play::pads::{PadState, Pads, Rules, Seen, SteamButton, Touch, Wire};
use podstage_play::trackpad::RightTrackpad;
use podstage_sdlui::controller::Controller;
use podstage_sdlui::sdl3::gamepad::Button;
use podstage_sdlui::steam::Focus;
use podstage_sdlui::steam_button::{Buttons, Choice, How};
use podstage_testkit::covers;

const GUIDE: u32 = 0x0400;
const SELECT: u32 = 0x0020;
const START: u32 = 0x0010;
const L1: u32 = 0x0100;
const R1: u32 = 0x0200;
const L4: u32 = 0x02_0000;
const R4: u32 = 0x01_0000;
const A: u32 = 0x1000;
const OVERLAY: u32 = SELECT | START | L1 | R1;

fn choice(buttons: &[Button], how: How) -> Choice {
    let buttons = buttons
        .iter()
        .fold(Buttons::default(), |b, one| b.with(*one));
    Choice::new(buttons, how).expect("a choice")
}

/// What the host gets while the pad's buttons change as `held` says, looked
/// at every 10 ms: each new state with its time.
fn plays(choice: Choice, held: &[(u64, u32)], until: u64) -> Vec<(u64, u32)> {
    let mut button = SteamButton::new(choice);
    let (mut now, mut raw, mut last) = (0, 0, 0);
    let mut out = Vec::new();
    let mut note = |at, flags| {
        if flags != last {
            out.push((at, flags));
            last = flags;
        }
    };
    while now <= until {
        while let Some(due) = button.due().filter(|due| *due <= now) {
            button.turn(due);
            note(now, button.sent(raw));
        }
        if let Some((_, buttons)) = held.iter().find(|(at, _)| *at == now) {
            raw = *buttons;
            button.held(raw, raw & OVERLAY == OVERLAY, now);
            note(now, button.sent(raw));
        }
        now += 10;
    }
    out
}

#[test]
fn a_single_button_pressed_is_guide_and_never_reaches_the_game() {
    covers!("F-PLY-14");
    let l4 = choice(&[Button::LeftPaddle1], How::Press);
    // Guide as long as it is held, so Guide plus A works.
    let held = [(100, L4), (300, L4 | A), (400, L4), (900, 0)];
    assert_eq!(
        plays(l4, &held, 2000),
        [(100, GUIDE), (300, GUIDE | A), (400, GUIDE), (900, 0)]
    );
}

/// Steam opens its menu on a short press and the power menu on a long one,
/// and a hand that held the button so far lets go only when it sees one.
#[test]
fn a_hold_is_a_short_guide_once_its_time_is_over() {
    covers!("F-PLY-14");
    let hold = choice(&[Button::Back], How::Hold(1000));
    for let_go in [1110, 1150, 3000, 20_000] {
        let out = plays(hold, &[(100, SELECT), (let_go, 0)], 25_000);
        assert_eq!(out, [(1100, GUIDE), (1200, 0)], "{let_go}");
    }
    // The other buttons go on beside it, and the next hold counts anew.
    let held = [(100, SELECT), (1150, SELECT | A), (1500, A), (1600, 0)];
    assert_eq!(
        plays(hold, &held, 3000),
        [(1100, GUIDE), (1150, GUIDE | A), (1200, A), (1600, 0)]
    );
    let twice = [(100, SELECT), (1500, 0), (1600, SELECT), (4000, 0)];
    assert_eq!(
        plays(hold, &twice, 5000),
        [(1100, GUIDE), (1200, 0), (2600, GUIDE), (2700, 0)]
    );
    // All of a combination, of which one is let go and pressed again.
    let both = choice(
        &[Button::LeftShoulder, Button::RightShoulder],
        How::Hold(1000),
    );
    let held = [(100, L1 | R1), (1500, L1), (1550, L1 | R1), (1700, 0)];
    let out = plays(both, &held, 5000);
    assert_eq!(out[..2], [(1100, GUIDE), (1200, 0)]);
    assert!(out[2..].iter().all(|(_, b)| b & GUIDE == 0), "{out:x?}");
}

/// Not meant: the game gets the press once that is sure, with its length.
#[test]
fn a_hold_too_short_reaches_the_game_with_its_length() {
    covers!("F-PLY-14");
    let hold = choice(&[Button::Back], How::Hold(1000));
    let short = plays(hold, &[(100, SELECT), (350, 0)], 3000);
    assert_eq!(short, [(350, SELECT), (600, 0)]);
    // A second press while the first one still runs waits for its end and is
    // no part of it.
    let two = [(100, SELECT), (900, 0), (1000, SELECT), (1100, 0)];
    let out = plays(hold, &two, 4000);
    assert_eq!(out[..2], [(900, SELECT), (1700, 0)]);
    assert_eq!(out[2].1, SELECT);
    assert_eq!((out[3].0 - out[2].0, out[3].1, out.len()), (100, 0, 4));
}

#[test]
fn a_press_twice_is_guide_while_the_second_is_held() {
    covers!("F-PLY-14");
    let twice = choice(&[Button::Back], How::Twice);
    let out = plays(
        twice,
        &[(100, SELECT), (180, 0), (300, SELECT), (1300, 0)],
        3000,
    );
    assert_eq!(out, [(300, GUIDE), (1300, 0)]);
    // Too slow: both reach the game, and the second begins anew.
    let slow = [(100, SELECT), (180, 0), (700, SELECT), (780, 0)];
    let out = plays(twice, &slow, 3000);
    assert_eq!(out, [(500, SELECT), (580, 0), (1100, SELECT), (1180, 0)]);
    let third = [
        (100, SELECT),
        (180, 0),
        (700, SELECT),
        (780, 0),
        (900, SELECT),
        (950, 0),
    ];
    let out = plays(twice, &third, 3000);
    assert_eq!(out, [(500, SELECT), (580, 0), (900, GUIDE), (950, 0)]);
}

/// Held on from the first press: no second one, so the game gets it.
#[test]
fn a_long_first_press_reaches_the_game_as_long_as_it_is_held() {
    covers!("F-PLY-14");
    let twice = choice(&[Button::Back], How::Twice);
    let out = plays(twice, &[(100, SELECT), (2000, 0)], 4000);
    assert_eq!(out, [(500, SELECT), (2400, 0)]);
}

#[test]
fn a_combination_counts_in_any_order() {
    covers!("F-PLY-14");
    let both = choice(&[Button::LeftPaddle1, Button::RightPaddle1], How::Press);
    for first in [L4, R4] {
        let out = plays(
            both,
            &[(100, first), (150, L4 | R4), (600, first), (900, 0)],
            2000,
        );
        // One let go ends Guide; the other is no press of its own.
        assert_eq!(out, [(150, GUIDE), (600, 0)], "{first:#x}");
        // Also when the first was held for long and the game has it.
        let out = plays(both, &[(100, first), (900, L4 | R4), (1200, 0)], 2000);
        assert_eq!(out, [(200, first), (900, GUIDE), (1200, 0)], "{first:#x}");
    }
}

/// A part of the combination alone waits a moment for the others, no longer.
#[test]
fn a_part_of_a_combination_reaches_the_game_soon() {
    covers!("F-PLY-14");
    let both = choice(
        &[Button::LeftShoulder, Button::RightShoulder],
        How::Hold(1000),
    );
    assert_eq!(
        plays(both, &[(100, L1), (500, 0)], 2000),
        [(200, L1), (600, 0)]
    );
    // Shorter than the moment: as soon as it is let go.
    assert_eq!(
        plays(both, &[(100, R1), (140, 0)], 2000),
        [(140, R1), (180, 0)]
    );
    // Together, but not long enough.
    let out = plays(both, &[(100, L1), (150, L1 | R1), (400, 0)], 2000);
    assert_eq!(out, [(400, L1), (450, L1 | R1), (700, 0)]);
}

/// The overlay's combination stays what it is: whatever is set, it opens no
/// Steam, and the buttons that took part do not once some are let go.
#[test]
fn the_overlay_s_combination_is_no_steam_button() {
    covers!("F-PLY-14");
    let guide = |out: &[(u64, u32)]| out.iter().any(|(_, b)| b & GUIDE != 0);
    let ways = [How::Press, How::Hold(500), How::Twice];
    let picks: [&[Button]; 3] = [
        &[Button::Back],
        &[Button::Back, Button::Start],
        &[Button::Back, Button::Start, Button::LeftShoulder],
    ];
    for how in ways {
        for buttons in picks {
            // Pressed within a moment, one after the other, as a hand does.
            let held = [
                (100, SELECT),
                (130, SELECT | START),
                (160, SELECT | START | L1),
                (190, OVERLAY),
                (1400, SELECT | START | L1),
                (3000, SELECT),
                (3010, 0),
            ];
            let out = plays(choice(buttons, how), &held, 5000);
            assert!(!guide(&out), "{buttons:?} {how:?}: {out:x?}");
            assert_eq!(out.last().map(|(_, b)| *b), Some(0), "{out:x?}");
        }
    }
    // What was held back for the choice still reaches the game.
    let hold = choice(&[Button::Back], How::Hold(500));
    let out = plays(hold, &[(100, SELECT), (200, OVERLAY), (900, 0)], 3000);
    assert_eq!(out[0], (200, OVERLAY));
}

/// A part of the overlay's combination that is pressed for a moment only:
/// Guide for as long, once it is sure that the others do not follow.
#[test]
fn a_short_press_of_a_part_of_the_overlay_s_combination_is_guide() {
    covers!("F-PLY-14");
    let select = choice(&[Button::Back], How::Press);
    assert_eq!(
        plays(select, &[(100, SELECT), (180, 0)], 2000),
        [(180, GUIDE), (260, 0)]
    );
    let out = plays(select, &[(100, SELECT), (900, 0)], 2000);
    assert_eq!((out[0].1, out[1], out.len()), (GUIDE, (900, 0), 2));
    assert!((250..=350).contains(&out[0].0), "{out:?}");
}

/// A storm of presses, looked at late: every state still comes in order, no
/// button stays down and nothing grows without end.
#[test]
fn presses_without_end_leave_nothing_behind() {
    covers!("F-PLY-14");
    for how in [How::Press, How::Hold(5000), How::Twice] {
        let mut button =
            SteamButton::new(choice(&[Button::LeftShoulder, Button::RightShoulder], how));
        for at in 0..100_000u64 {
            let raw = [0, L1, R1, L1 | R1, L1][at as usize % 5];
            button.held(raw, false, at / 7);
            assert!(button.waiting() <= 32);
            if at % 97 == 0 {
                while let Some(due) = button.due().filter(|due| *due <= at / 7) {
                    button.turn(due);
                }
            }
        }
        button.held(0, false, 20_000);
        let mut turns = 0;
        while let Some(due) = button.due() {
            button.turn(due);
            turns += 1;
            assert!(turns < 1000, "{how:?}: no end");
        }
        assert_eq!((button.sent(0), button.waiting()), (0, 0), "{how:?}");
    }
}

mod wire {
    //! The same through [`Pads`]: what reaches the host.

    use super::*;

    const RULES: Rules = Rules {
        gaming: false,
        raw: false,
        right: RightTrackpad::Steam,
        mouse: true,
        controller: Controller::Automatic,
    };

    /// The states sent, with their pad's slot and the mask.
    #[derive(Default)]
    struct Sent(Vec<(u8, u16, u32)>);

    impl Wire for Sent {
        fn arrival(&mut self, _: u8, _: u16, _: u8, _: u32, _: u16) {}
        fn state(&mut self, at: u8, mask: u16, state: &PadState) {
            self.0.push((at, mask, state.buttons));
        }
        fn touch(&mut self, _: u8, _: &Touch) {}
        fn motion(&mut self, _: u8, _: u8, _: [f32; 3]) {}
        fn travel(&mut self, _: i16, _: i16) {}
        fn click(&mut self, _: bool) {}
    }

    fn pads(how: How) -> Pads<Sent> {
        let pads = Pads::new(Sent::default(), RULES);
        let mut pads = pads.with_steam(Some(choice(&[Button::Back], how)));
        pads.announce();
        for which in [7, 8] {
            pads.added(which, Seen::new(1, Default::default(), |_| true));
        }
        pads
    }

    fn since(pads: &Pads<Sent>, from: usize) -> Vec<(u8, u32)> {
        pads.wire().0[from..].iter().map(|s| (s.0, s.2)).collect()
    }

    #[test]
    fn the_host_gets_guide_from_the_pad_that_held_it() {
        covers!("F-PLY-14");
        let mut p = pads(How::Hold(1000));
        let from = p.wire().0.len();
        p.button(8, Button::Back, true, 100, true);
        p.button(7, Button::South, true, 200, true);
        assert_eq!(p.due(), Some(1100));
        p.turn(1000, true);
        p.turn(1105, true);
        p.button(8, Button::South, true, 1150, true);
        p.turn(1250, true);
        p.button(8, Button::Back, false, 1300, true);
        assert_eq!(
            since(&p, from),
            [(0, A), (1, GUIDE), (1, GUIDE | A), (1, A)]
        );
        assert_eq!(p.due(), None);
    }

    #[test]
    fn without_a_choice_the_buttons_go_as_they_are() {
        covers!("F-PLY-14");
        let mut p = Pads::new(Sent::default(), RULES);
        p.announce();
        p.added(7, Seen::new(1, Default::default(), |_| true));
        let from = p.wire().0.len();
        p.button(7, Button::Back, true, 100, true);
        assert_eq!(p.due(), None);
        p.turn(9000, true);
        p.button(7, Button::Back, false, 9100, true);
        assert_eq!(since(&p, from), [(0, SELECT), (0, 0)]);
    }

    /// The pad goes while its button is held or its press waits: nothing of
    /// it comes afterwards, and one that takes the slot starts anew.
    #[test]
    fn a_pad_that_goes_takes_its_button_along() {
        covers!("F-PLY-14");
        for (held_to, how) in [
            (1500, How::Hold(1000)),
            (300, How::Hold(1000)),
            (150, How::Twice),
        ] {
            let mut p = pads(how);
            p.button(7, Button::Back, true, 100, true);
            p.turn(held_to, true);
            p.removed(7);
            let from = p.wire().0.len();
            assert_eq!(p.wire().0[from - 1].1, 0b10, "the mask without it");
            assert_eq!(p.due(), None);
            p.turn(5000, true);
            p.added(9, Seen::new(1, Default::default(), |_| true));
            p.turn(9000, true);
            assert_eq!(since(&p, from), [(0, 0)]);
        }
    }

    /// The overlay and the Deck's Steam menu take the pads: Guide is let go
    /// and the button is nothing until it is pressed anew.
    #[test]
    fn who_takes_the_pads_ends_it() {
        covers!("F-PLY-14");
        let mut p = pads(How::Hold(1000));
        p.button(7, Button::Back, true, 100, true);
        p.turn(1200, true);
        p.release();
        let from = p.wire().0.len();
        assert_eq!(p.wire().0[from - 1].2, 0);
        p.turn(3000, false);
        p.button(7, Button::South, true, 3100, false);
        p.button(7, Button::South, false, 3200, false);
        p.resume();
        p.turn(6000, true);
        p.button(7, Button::Back, false, 6100, true);
        assert!(
            since(&p, from).iter().all(|s| s.1 == 0),
            "{:?}",
            since(&p, from)
        );

        p.button(7, Button::Back, true, 7000, true);
        p.focus(Focus::Steam, true);
        p.turn(9000, true);
        p.focus(Focus::Program, true);
        p.turn(12_000, true);
        assert!(
            since(&p, from).iter().all(|s| s.1 == 0),
            "{:?}",
            since(&p, from)
        );
    }

    /// Held before the stream ran, or while the window lost the focus: only
    /// the next press counts.
    #[test]
    fn a_button_held_from_before_is_no_press() {
        covers!("F-PLY-14");
        for from_before in [true, false] {
            let mut p = pads(How::Press);
            p.button(7, Button::Back, true, 100, !from_before);
            p.release();
            let from = p.wire().0.len();
            p.button(7, Button::South, true, 1000, true);
            p.turn(3000, true);
            p.button(7, Button::Back, false, 3100, true);
            p.button(7, Button::Back, true, 4000, true);
            p.turn(4500, true);
            assert_eq!(since(&p, from), [(0, A), (0, GUIDE | A)], "{from_before}");
        }
    }

    /// A press under way when the overlay opens never comes after it.
    #[test]
    fn a_press_that_waits_ends_with_the_overlay() {
        covers!("F-PLY-14");
        let mut p = pads(How::Twice);
        p.button(7, Button::Back, true, 100, true);
        p.button(7, Button::Back, false, 150, true);
        p.release();
        let from = p.wire().0.len();
        assert_eq!(p.due(), None);
        p.resume();
        p.turn(5000, true);
        assert!(since(&p, from).iter().all(|s| s.1 == 0));
    }
}

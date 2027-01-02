//! The pads by protocol slot: what goes to the host, through a recorder.

use podstage_play::ffi::consts;
use podstage_play::pads::{PadState, Pads, Rules, Seen, Touch, Wire};
use podstage_play::trackpad::RightTrackpad;
use podstage_sdlui::controller::Controller;
use podstage_sdlui::sdl3::gamepad::{Axis, Button};
use podstage_sdlui::steam::Traits;
use podstage_testkit::covers;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Sent {
    Arrival { index: u8, mask: u16, kind: u8 },
    State { index: u8, mask: u16, buttons: u32 },
}

#[derive(Default)]
struct Recorder(Vec<Sent>);

impl Wire for Recorder {
    fn arrival(&mut self, index: u8, mask: u16, kind: u8, _buttons: u32, _caps: u16) {
        self.0.push(Sent::Arrival { index, mask, kind });
    }
    fn state(&mut self, index: u8, mask: u16, state: &PadState) {
        let buttons = state.buttons;
        self.0.push(Sent::State {
            index,
            mask,
            buttons,
        });
    }
    fn touch(&mut self, _: u8, t: &Touch) {
        panic!("{t:?}");
    }
    fn motion(&mut self, _: u8, kind: u8, _: [f32; 3]) {
        panic!("motion {kind}");
    }
    fn travel(&mut self, dx: i16, dy: i16) {
        panic!("mouse {dx} {dy}");
    }
    fn click(&mut self, down: bool) {
        panic!("click {down}");
    }
}

const DESKTOP: Rules = Rules {
    gaming: false,
    raw: false,
    right: RightTrackpad::Mouse,
    mouse: true,
    controller: Controller::Automatic,
};

fn pad(kind: u8) -> Seen {
    Seen::new(kind, Traits::default(), |_| true)
}

#[test]
fn a_pad_open_before_the_stream_is_announced_once_when_it_runs() {
    covers!("F-PLY-05");
    let mut pads = Pads::new(Recorder::default(), DESKTOP);
    assert_eq!(pads.added(41, pad(consts::PAD_PS)), Some(0));
    pads.change(41, 0, true, |s| s.button(Button::South, true));
    pads.release();
    assert!(
        pads.wire().0.is_empty(),
        "the library drops input before the stream runs"
    );

    pads.announce();
    assert_eq!(
        pads.wire().0,
        [
            Sent::Arrival {
                index: 0,
                mask: 1,
                kind: consts::PAD_PS
            },
            Sent::State {
                index: 0,
                mask: 1,
                buttons: 0x1000
            },
        ],
        "its kind, then the state it holds"
    );
    pads.announce();
    assert_eq!(pads.wire().0.len(), 2, "announced once");

    // Later: a change is a state, a new pad arrives at once.
    pads.change(41, 10, true, |s| s.button(Button::South, false));
    assert_eq!(pads.added(42, pad(consts::PAD_XBOX)), Some(1));
    pads.change(42, 20, false, |s| s.button(Button::East, true));
    assert_eq!(
        pads.wire().0[2..],
        [
            Sent::State {
                index: 0,
                mask: 1,
                buttons: 0
            },
            Sent::Arrival {
                index: 1,
                mask: 3,
                kind: consts::PAD_XBOX
            },
            Sent::State {
                index: 1,
                mask: 3,
                buttons: 0
            },
        ],
        "a change while the overlay is open is not sent"
    );
    assert_eq!(pads.removed(41), Some(0));
    assert_eq!(
        pads.wire().0.last(),
        Some(&Sent::State {
            index: 0,
            mask: 2,
            buttons: 0x4000_0000
        }),
        "a mask without the pad removes it"
    );
    assert_eq!(pads.added(42, pad(consts::PAD_PS)), None, "known already");
}

/// The buttons of every state sent from `from` on.
fn buttons_from(pads: &Pads<Recorder>, from: usize) -> Vec<u32> {
    pads.wire().0[from..]
        .iter()
        .filter_map(|s| match s {
            Sent::State { buttons, .. } => Some(*buttons),
            Sent::Arrival { .. } => None,
        })
        .collect()
}

#[test]
fn the_button_that_closed_the_overlay_never_reaches_the_host() {
    covers!("F-PLY-05", "F-PLY-06");
    let mut pads = Pads::new(Recorder::default(), DESKTOP);
    pads.added(41, pad(consts::PAD_PS));
    pads.announce();
    let from = pads.wire().0.len();
    // The overlay is open: B goes down, the menu closes on it.
    pads.change(41, 0, false, |s| s.button(Button::East, true));
    pads.resume();
    pads.change(41, 1, true, |s| s.axis(Axis::LeftX, 100));
    pads.change(41, 2, true, |s| s.button(Button::East, false));
    assert!(
        buttons_from(&pads, from).iter().all(|b| *b == 0),
        "{:?}",
        pads.wire().0
    );
    // Released once, it is a button again.
    pads.change(41, 3, true, |s| s.button(Button::East, true));
    assert_eq!(buttons_from(&pads, from).last(), Some(&0x2000));
}

#[test]
fn a_pad_announced_under_the_overlay_holds_nothing_back_for_the_host() {
    covers!("F-PLY-05", "F-PLY-06");
    let mut pads = Pads::new(Recorder::default(), DESKTOP);
    pads.added(41, pad(consts::PAD_PS));
    pads.change(41, 0, false, |s| s.button(Button::East, true));
    pads.swallow();
    pads.announce();
    assert_eq!(buttons_from(&pads, 0), [0]);
}

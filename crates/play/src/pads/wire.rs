//! What goes out about a pad.

use super::PadState;
use crate::ffi::{self, consts};

/// Where pad messages go: the stream, or a recorder in tests.
pub trait Wire {
    /// `kind` one of the `LI_CTYPE_*`, `caps` of the `LI_CCAP_*`.
    fn arrival(&mut self, index: u8, mask: u16, kind: u8, buttons: u32, caps: u16);
    fn state(&mut self, index: u8, mask: u16, state: &PadState);
    fn touch(&mut self, index: u8, t: &Touch);
    /// `kind` one of the `LI_MOTION_TYPE_*`, in its units.
    fn motion(&mut self, index: u8, kind: u8, v: [f32; 3]);
    /// The right trackpad as the mouse: movement, and the left button.
    fn travel(&mut self, dx: i16, dy: i16);
    fn click(&mut self, down: bool);
}

/// The running stream.
pub struct Stream;

impl Wire for Stream {
    fn arrival(&mut self, index: u8, mask: u16, kind: u8, buttons: u32, caps: u16) {
        ffi::send_pad_arrival(index, mask, kind, buttons, caps);
    }

    fn state(&mut self, index: u8, mask: u16, state: &PadState) {
        ffi::send_pad(index, mask, state);
    }

    fn touch(&mut self, index: u8, t: &Touch) {
        ffi::send_pad_touch(
            index,
            t.phase.kind(),
            t.touchpad as u8,
            t.finger as u32,
            t.at,
            t.force,
        );
    }

    fn motion(&mut self, index: u8, kind: u8, v: [f32; 3]) {
        ffi::send_pad_motion(index, kind, v);
    }

    fn travel(&mut self, dx: i16, dy: i16) {
        ffi::send_mouse_move(dx, dy);
    }

    fn click(&mut self, down: bool) {
        ffi::send_mouse_button(1, down);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    /// Lifted for the host only: the overlay or the Steam menu took it.
    Cancel,
}

impl Phase {
    fn kind(self) -> u8 {
        match self {
            Phase::Down => consts::TOUCH_DOWN,
            Phase::Move => consts::TOUCH_MOVE,
            Phase::Up => consts::TOUCH_UP,
            Phase::Cancel => consts::TOUCH_CANCEL,
        }
    }
}

/// A finger on a pad's touchpad, all from 0 to 1, y downwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touch {
    pub touchpad: usize,
    pub finger: usize,
    pub phase: Phase,
    pub at: (f32, f32),
    pub force: f32,
}

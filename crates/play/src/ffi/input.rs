//! The input senders: plain values, queued by the library for its input
//! thread; dropped while no stream runs. Their results say only that.

use std::ffi::{c_char, c_int, c_uint};

use super::sys;
use crate::pads::PadState;

pub fn send_key(vk: u16, down: bool, modifiers: u8) {
    let action = if down {
        sys::KEY_ACTION_DOWN
    } else {
        sys::KEY_ACTION_UP
    };
    // SAFETY: plain values, see the module text.
    unsafe {
        sys::LiSendKeyboardEvent((0x8000 | vk) as i16, action as c_char, modifiers as c_char)
    };
}

/// Types `text`; the library sends it in parts that split no character.
pub fn send_text(text: &str) {
    let Ok(length) = c_uint::try_from(text.len()) else {
        return;
    };
    // SAFETY: `length` bytes of `text`, which the library copies before it
    // returns.
    unsafe { sys::LiSendUtf8TextEvent(text.as_ptr().cast(), length) };
}

pub fn send_mouse_move(dx: i16, dy: i16) {
    // SAFETY: plain values, see the module text.
    unsafe { sys::LiSendMouseMoveEvent(dx, dy) };
}

pub fn send_mouse_position(x: i16, y: i16, width: i16, height: i16) {
    // SAFETY: plain values, see the module text.
    unsafe { sys::LiSendMousePositionEvent(x, y, width, height) };
}

pub fn send_mouse_button(button: u8, down: bool) {
    let action = if down {
        sys::BUTTON_ACTION_PRESS
    } else {
        sys::BUTTON_ACTION_RELEASE
    };
    // SAFETY: plain values, see the module text.
    unsafe { sys::LiSendMouseButtonEvent(action as c_char, c_int::from(button)) };
}

/// `amount` in 1/120 notches, positive up or right.
pub fn send_scroll(vertical: i16, horizontal: i16) {
    // SAFETY: plain values, see the module text.
    unsafe {
        if vertical != 0 {
            sys::LiSendHighResScrollEvent(vertical);
        }
        if horizontal != 0 {
            sys::LiSendHighResHScrollEvent(horizontal);
        }
    }
}

/// `kind` one of the `LI_CTYPE_*`, `caps` of the `LI_CCAP_*`.
pub fn send_pad_arrival(index: u8, mask: u16, kind: u8, buttons: u32, caps: u16) {
    // SAFETY: plain values, see the module text.
    unsafe { sys::LiSendControllerArrivalEvent(index, mask, kind, buttons, caps) };
}

pub fn send_pad(index: u8, mask: u16, s: &PadState) {
    // SAFETY: plain values, see the module text.
    unsafe {
        sys::LiSendMultiControllerEvent(
            index,
            mask,
            s.buttons as c_int,
            s.left_trigger,
            s.right_trigger,
            s.left_x,
            s.left_y,
            s.right_x,
            s.right_y,
        )
    };
}

/// A finger on a pad's touchpad: `kind` one of the `LI_TOUCH_EVENT_*`, `x`,
/// `y` and the pressure from 0 to 1.
pub fn send_pad_touch(index: u8, kind: u8, touchpad: u8, finger: u32, at: (f32, f32), force: f32) {
    // SAFETY: plain values, see the module text.
    unsafe { sys::LiSendControllerTouchEvent2(index, kind, touchpad, finger, at.0, at.1, force) };
}

/// `kind` one of the `LI_MOTION_TYPE_*`: m/s² or degrees a second.
pub fn send_pad_motion(index: u8, kind: u8, v: [f32; 3]) {
    // SAFETY: plain values, see the module text.
    unsafe { sys::LiSendControllerMotionEvent(index, kind, v[0], v[1], v[2]) };
}

/// `kind` one of the `LI_TOUCH_EVENT_*`, `x` and `y` from 0 to 1 over the
/// picture. False: the host takes no touch.
pub fn send_touch(kind: u8, id: u32, x: f32, y: f32, pressure: f32) -> bool {
    // SAFETY: plain values, see the module text.
    let r = unsafe {
        sys::LiSendTouchEvent(
            kind,
            id,
            x,
            y,
            pressure,
            0.0,
            0.0,
            sys::LI_ROT_UNKNOWN as u16,
        )
    };
    r != sys::LI_ERR_UNSUPPORTED
}

//! SDL's mouse buttons, modifiers and keys in the protocol's numbers.

use podstage_sdlui::sdl3::keyboard::{Mod, Scancode};
use podstage_sdlui::sdl3::mouse::MouseButton;

use crate::ffi::consts;

pub(super) fn mouse_button(b: MouseButton) -> Option<u8> {
    Some(match b {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        MouseButton::X1 => 4,
        MouseButton::X2 => 5,
        MouseButton::Unknown => return None,
    })
}

pub(super) fn modifiers(m: Mod) -> u8 {
    let mut out = 0;
    for (sdl, flag) in [
        (Mod::LSHIFTMOD | Mod::RSHIFTMOD, consts::MOD_SHIFT),
        (Mod::LCTRLMOD | Mod::RCTRLMOD, consts::MOD_CTRL),
        (Mod::LALTMOD | Mod::RALTMOD, consts::MOD_ALT),
        (Mod::LGUIMOD | Mod::RGUIMOD, consts::MOD_META),
    ] {
        if m.intersects(sdl) {
            out |= flag;
        }
    }
    out
}

/// The Windows virtual key GameStream sends for a key position. Keys
/// without one are not sent.
pub fn vk(sc: Scancode) -> Option<u16> {
    use Scancode as S;
    let letter = sc as i32 - S::A as i32;
    if (0..26).contains(&letter) {
        return Some(0x41 + letter as u16);
    }
    let digit = sc as i32 - S::_1 as i32;
    if (0..9).contains(&digit) {
        return Some(0x31 + digit as u16);
    }
    let f = sc as i32 - S::F1 as i32;
    if (0..12).contains(&f) {
        return Some(0x70 + f as u16);
    }
    let f = sc as i32 - S::F13 as i32;
    if (0..12).contains(&f) {
        return Some(0x7C + f as u16);
    }
    let kp = sc as i32 - S::Kp1 as i32;
    if (0..9).contains(&kp) {
        return Some(0x61 + kp as u16);
    }
    Some(match sc {
        S::_0 => 0x30,
        S::Return | S::KpEnter => 0x0D,
        S::Escape => 0x1B,
        S::Backspace => 0x08,
        S::Tab => 0x09,
        S::Space => 0x20,
        S::Minus => 0xBD,
        S::Equals => 0xBB,
        S::LeftBracket => 0xDB,
        S::RightBracket => 0xDD,
        S::Backslash | S::NonUsHash => 0xDC,
        S::Semicolon => 0xBA,
        S::Apostrophe => 0xDE,
        S::Grave => 0xC0,
        S::Comma => 0xBC,
        S::Period => 0xBE,
        S::Slash => 0xBF,
        S::CapsLock => 0x14,
        S::PrintScreen => 0x2C,
        S::ScrollLock => 0x91,
        S::Pause => 0x13,
        S::Insert => 0x2D,
        S::Home => 0x24,
        S::PageUp => 0x21,
        S::Delete => 0x2E,
        S::End => 0x23,
        S::PageDown => 0x22,
        S::Right => 0x27,
        S::Left => 0x25,
        S::Down => 0x28,
        S::Up => 0x26,
        S::NumLockClear => 0x90,
        S::KpDivide => 0x6F,
        S::KpMultiply => 0x6A,
        S::KpMinus => 0x6D,
        S::KpPlus => 0x6B,
        S::Kp0 => 0x60,
        S::KpPeriod => 0x6E,
        S::NonUsBackslash => 0xE2,
        S::Application => 0x5D,
        S::LCtrl => 0xA2,
        S::LShift => 0xA0,
        S::LAlt => 0xA4,
        S::LGui => 0x5B,
        S::RCtrl => 0xA3,
        S::RShift => 0xA1,
        S::RAlt => 0xA5,
        S::RGui => 0x5C,
        _ => return None,
    })
}

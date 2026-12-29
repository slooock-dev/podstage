//! SDL input to the GameStream input protocol: pads with rumble, keyboard,
//! relative mouse, touch.

use podstage_sdlui::Rect;
use podstage_sdlui::sdl3::GamepadSubsystem;
use podstage_sdlui::sdl3::event::{Event, WindowEvent};
use podstage_sdlui::sdl3::gamepad::{Gamepad, GamepadType};
use podstage_sdlui::sdl3::keyboard::{Mod, Scancode};
use podstage_sdlui::sdl3::mouse::MouseButton;

use crate::ffi::{self, consts};
use crate::pads::{BUTTONS, MAX_PADS, PadInfo, Pads, Stream, button_flag};

/// The host sends a rumble level until it sends another; SDL wants an end.
const RUMBLE_MS: u32 = 30_000;

/// Where input lands this moment.
pub struct View {
    /// Send to the host; false while the overlay is open.
    pub send: bool,
    pub now_ms: u64,
    /// Window size in window coordinates (those of mouse and touch events).
    pub window: (f32, f32),
    /// The picture inside the window, same coordinates.
    pub picture: Rect,
    /// Mouse movement is sent as a position in the picture.
    pub absolute: bool,
}

/// What decides whether the pointer is captured (relative mode: hidden and
/// held in the window).
pub struct Capture {
    /// The stream runs.
    pub connected: bool,
    pub focused: bool,
    /// The overlay is open.
    pub menu: bool,
    /// Mouse movement is sent as a position (`--absolute-mouse`).
    pub absolute: bool,
    /// The session takes mouse and keyboard.
    pub mouse_keyboard: bool,
}

impl Capture {
    pub fn wanted(&self) -> bool {
        self.connected && self.focused && !self.menu && !self.absolute && self.mouse_keyboard
    }
}

pub struct Input {
    gamepads: GamepadSubsystem,
    pads: Pads<Stream>,
    /// The SDL pad of each slot, for rumble.
    handles: [Option<Gamepad>; MAX_PADS],
    keys: Vec<u16>,
    buttons: Vec<u8>,
    /// Mouse travel short of a whole pixel.
    rest: (f32, f32),
    /// The host refused a touch: touch drives the mouse from then on.
    touch_as_mouse: bool,
    /// The finger that drives the mouse.
    finger: Option<u64>,
}

impl Input {
    pub fn new(gamepads: GamepadSubsystem) -> Input {
        Input {
            gamepads,
            pads: Pads::new(Stream),
            handles: Default::default(),
            keys: Vec::new(),
            buttons: Vec::new(),
            rest: (0.0, 0.0),
            touch_as_mouse: false,
            finger: None,
        }
    }

    /// The stream runs: announces the pads opened before it. With the
    /// overlay open (`menu`) without the buttons it holds.
    pub fn announce(&mut self, menu: bool) {
        if menu {
            self.pads.swallow();
        }
        self.pads.announce();
    }

    /// The overlay closed: the pads' states, without the buttons held at
    /// this moment.
    pub fn resume(&mut self) {
        self.pads.resume();
    }

    /// Releases every held key and mouse button on the host: the window
    /// lost the focus or the overlay opened. Without this the host keeps
    /// them pressed.
    pub fn release(&mut self) {
        for vk in self.keys.drain(..) {
            ffi::send_key(vk, false, 0);
        }
        for b in self.buttons.drain(..) {
            ffi::send_mouse_button(b, false);
        }
        self.finger = None;
        self.pads.send_all(true);
    }

    /// True: a pad's combo ran its second; the overlay opens.
    pub fn combo_due(&mut self, now_ms: u64) -> bool {
        self.pads.combo_due(now_ms)
    }

    pub fn rumble(&mut self, index: u16, low: u16, high: u16) {
        if let Some(Some(g)) = self.handles.get_mut(usize::from(index))
            && let Err(e) = g.set_rumble(low, high, RUMBLE_MS)
        {
            eprintln!("podstage-play: rumble: {e}");
        }
    }

    /// Handles `e`. True: the keyboard shortcut of the overlay
    /// (Ctrl+Alt+Shift+M), which the host never sees.
    pub fn event(&mut self, e: &Event, v: &View) -> bool {
        match e {
            Event::GamepadAdded { which, .. } => self.added(u32::from(*which)),
            Event::GamepadRemoved { which, .. } => {
                if let Some(at) = self.pads.removed(u32::from(*which)) {
                    self.handles[at] = None;
                }
            }
            Event::GamepadButtonDown { which, button, .. } => {
                let b = *button;
                self.pads
                    .change(u32::from(*which), v.now_ms, v.send, |s| s.button(b, true));
            }
            Event::GamepadButtonUp { which, button, .. } => {
                let b = *button;
                self.pads
                    .change(u32::from(*which), v.now_ms, v.send, |s| s.button(b, false));
            }
            Event::GamepadAxisMotion {
                which, axis, value, ..
            } => {
                let (a, x) = (*axis, *value);
                self.pads
                    .change(u32::from(*which), v.now_ms, v.send, |s| s.axis(a, x));
            }
            Event::KeyDown {
                scancode: Some(sc),
                keymod,
                repeat,
                ..
            } => {
                let all = Mod::LCTRLMOD | Mod::RCTRLMOD;
                if *sc == Scancode::M
                    && keymod.intersects(all)
                    && keymod.intersects(Mod::LALTMOD | Mod::RALTMOD)
                    && keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD)
                {
                    return true;
                }
                // The host repeats a held key itself.
                if let (Some(vk), false, true) = (vk(*sc), *repeat, v.send) {
                    if !self.keys.contains(&vk) {
                        self.keys.push(vk);
                    }
                    ffi::send_key(vk, true, modifiers(*keymod));
                }
            }
            Event::KeyUp {
                scancode: Some(sc),
                keymod,
                ..
            } => {
                if let Some(vk) = vk(*sc)
                    && let Some(at) = self.keys.iter().position(|k| *k == vk)
                {
                    self.keys.swap_remove(at);
                    ffi::send_key(vk, false, modifiers(*keymod));
                }
            }
            Event::MouseMotion { x, y, .. } if v.send && v.absolute => {
                if let Some((px, py, w, h)) = point_in((*x, *y), v.picture) {
                    ffi::send_mouse_position(px, py, w, h);
                }
            }
            Event::MouseMotion { xrel, yrel, .. } if v.send => {
                let (x, y) = (self.rest.0 + xrel, self.rest.1 + yrel);
                let (dx, dy) = (x.trunc(), y.trunc());
                self.rest = (x - dx, y - dy);
                if dx != 0.0 || dy != 0.0 {
                    ffi::send_mouse_move(dx as i16, dy as i16);
                }
            }
            Event::MouseButtonDown { mouse_btn, .. } if v.send => {
                if let Some(b) = mouse_button(*mouse_btn) {
                    if !self.buttons.contains(&b) {
                        self.buttons.push(b);
                    }
                    ffi::send_mouse_button(b, true);
                }
            }
            Event::MouseButtonUp { mouse_btn, .. } => {
                if let Some(b) = mouse_button(*mouse_btn)
                    && let Some(at) = self.buttons.iter().position(|x| *x == b)
                {
                    self.buttons.swap_remove(at);
                    ffi::send_mouse_button(b, false);
                }
            }
            Event::MouseWheel { x, y, .. } if v.send => {
                ffi::send_scroll((y * 120.0) as i16, (x * 120.0) as i16);
            }
            Event::FingerDown {
                finger_id,
                x,
                y,
                pressure,
                ..
            } if v.send => self.touch(consts::TOUCH_DOWN, *finger_id, (*x, *y), *pressure, v),
            Event::FingerMotion {
                finger_id,
                x,
                y,
                pressure,
                ..
            } if v.send => self.touch(consts::TOUCH_MOVE, *finger_id, (*x, *y), *pressure, v),
            Event::FingerUp {
                finger_id,
                x,
                y,
                pressure,
                ..
            } => self.touch(consts::TOUCH_UP, *finger_id, (*x, *y), *pressure, v),
            Event::FingerCanceled {
                finger_id, x, y, ..
            } => {
                self.touch(consts::TOUCH_CANCEL, *finger_id, (*x, *y), 0.0, v);
            }
            Event::Window {
                win_event: WindowEvent::FocusLost,
                ..
            } => self.release(),
            _ => {}
        }
        false
    }

    fn added(&mut self, which: u32) {
        if self.pads.index(which).is_some() {
            return;
        }
        let gamepad = match self.gamepads.open(which.into()) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("podstage-play: gamepad {which}: {e}");
                return;
            }
        };
        let kind = match gamepad.r#type() {
            GamepadType::Xbox360 | GamepadType::XboxOne => consts::PAD_XBOX,
            GamepadType::PS3 | GamepadType::PS4 | GamepadType::PS5 => consts::PAD_PS,
            GamepadType::NintendoSwitchPro
            | GamepadType::NintendoSwitchJoyconLeft
            | GamepadType::NintendoSwitchJoyconRight
            | GamepadType::NintendoSwitchJoyconPair => consts::PAD_NINTENDO,
            _ => consts::PAD_UNKNOWN,
        };
        let buttons = BUTTONS
            .iter()
            .filter(|b| gamepad.has_button(**b))
            .filter_map(|b| button_flag(*b))
            .fold(0, |m, f| m | f);
        let info = PadInfo {
            kind,
            buttons,
            caps: consts::CAP_TRIGGERS_RUMBLE,
        };
        if let Some(at) = self.pads.added(which, info) {
            self.handles[at] = Some(gamepad);
        }
    }

    /// `pos` from 0 to 1 over the window, mapped onto the picture. A touch
    /// that begins beside the picture is not sent.
    fn touch(&mut self, kind: u8, finger: u64, pos: (f32, f32), pressure: f32, v: &View) {
        let r = v.picture;
        if r.w < 1.0 || r.h < 1.0 {
            return;
        }
        let x = (pos.0 * v.window.0 - r.x) / r.w;
        let y = (pos.1 * v.window.1 - r.y) / r.h;
        let inside = (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y);
        if kind == consts::TOUCH_DOWN && !inside {
            return;
        }
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        if !self.touch_as_mouse {
            if ffi::send_touch(kind, finger as u32, x, y, pressure) {
                return;
            }
            self.touch_as_mouse = true;
        }
        // One finger moves the mouse and holds its left button.
        if self.finger.is_some_and(|f| f != finger)
            || (self.finger.is_none() && kind != consts::TOUCH_DOWN)
        {
            return;
        }
        let (w, h) = (r.w.min(f32::from(i16::MAX)), r.h.min(f32::from(i16::MAX)));
        ffi::send_mouse_position((x * w) as i16, (y * h) as i16, w as i16, h as i16);
        if kind == consts::TOUCH_DOWN {
            self.finger = Some(finger);
            ffi::send_mouse_button(1, true);
        } else if kind == consts::TOUCH_UP || kind == consts::TOUCH_CANCEL {
            self.finger = None;
            ffi::send_mouse_button(1, false);
        }
    }
}

fn mouse_button(b: MouseButton) -> Option<u8> {
    Some(match b {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        MouseButton::X1 => 4,
        MouseButton::X2 => 5,
        MouseButton::Unknown => return None,
    })
}

fn modifiers(m: Mod) -> u8 {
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

/// A window position as a position in `picture` and the picture's size,
/// clamped to its edges; none without a picture.
fn point_in(pos: (f32, f32), picture: Rect) -> Option<(i16, i16, i16, i16)> {
    let r = picture;
    if r.w < 1.0 || r.h < 1.0 {
        return None;
    }
    let (w, h) = (r.w.min(f32::from(i16::MAX)), r.h.min(f32::from(i16::MAX)));
    let x = ((pos.0 - r.x) / r.w).clamp(0.0, 1.0);
    let y = ((pos.1 - r.y) / r.h).clamp(0.0, 1.0);
    Some(((x * w) as i16, (y * h) as i16, w as i16, h as i16))
}

#[cfg(test)]
mod point_tests {
    use super::*;

    #[test]
    fn test_absolute_pointer_maps_into_the_picture_and_clamps() {
        let picture = Rect {
            x: 100.0,
            y: 0.0,
            w: 800.0,
            h: 600.0,
        };
        assert_eq!(
            point_in((500.0, 300.0), picture),
            Some((400, 300, 800, 600))
        );
        assert_eq!(point_in((0.0, 700.0), picture), Some((0, 600, 800, 600)));
        assert_eq!(point_in((5.0, 5.0), Rect { w: 0.0, ..picture }), None);
    }
}

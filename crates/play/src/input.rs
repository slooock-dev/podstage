//! SDL input to the GameStream input protocol: pads with rumble, touchpads
//! and motion, keyboard, relative mouse, touch.

use std::collections::HashMap;

use podstage_sdlui::Rect;
use podstage_sdlui::sdl3::GamepadSubsystem;
use podstage_sdlui::sdl3::clipboard::ClipboardUtil;
use podstage_sdlui::sdl3::event::{Event, WindowEvent};
use podstage_sdlui::sdl3::gamepad::{Gamepad, GamepadType};
use podstage_sdlui::sdl3::joystick::JoystickId;
use podstage_sdlui::sdl3::sensor::SensorType;
use podstage_sdlui::steam::{Focus, Traits};
use podstage_sdlui::steam_button::Choice;

use crate::ffi::{self, consts};
use crate::pads::{MAX_PADS, PadInfo, Pads, Phase, Rules, Seen, Stream, Touch};

mod keys;
mod log;
mod paste;

pub use keys::vk;
use keys::{modifiers, mouse_button};
use log::{Clicks, title};
pub use paste::{Chord, PASTE_MAX, chord, typed};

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
    /// Mouse movement is sent as a position ([`Pointer::free`](crate::pointer::Pointer::free)).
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
    clipboard: ClipboardUtil,
    pads: Pads<Stream>,
    /// The open SDL pads by their id, those without a slot too.
    handles: HashMap<u32, Gamepad>,
    /// What the log says of each slot.
    told: HashMap<usize, (u32, PadInfo, &'static str)>,
    clicks: Clicks,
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
    pub fn new(
        gamepads: GamepadSubsystem,
        clipboard: ClipboardUtil,
        rules: Rules,
        steam: Option<Choice>,
    ) -> Input {
        Input {
            gamepads,
            clipboard,
            pads: Pads::new(Stream, rules).with_steam(steam),
            handles: HashMap::new(),
            told: HashMap::new(),
            clicks: Clicks::default(),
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
        self.pads.release();
    }

    /// Types the text of this device's clipboard into the session. The
    /// shortcut's own keys are let go first: held, they would turn the text
    /// into shortcuts there.
    fn paste(&mut self) {
        let text = self.clipboard.clipboard_text().ok();
        let Some(text) = text.as_deref().and_then(typed) else {
            eprintln!("podstage-play: nothing to paste: no text, or more than {PASTE_MAX} bytes");
            return;
        };
        for vk in self.keys.drain(..) {
            ffi::send_key(vk, false, 0);
        }
        ffi::send_text(&text);
    }

    /// Who has the input in Gaming Mode; `send`: the overlay is closed.
    pub fn focus(&mut self, focus: Focus, send: bool) {
        self.pads.focus(focus, send);
        self.tell();
    }

    /// Whether the overlay may read `e`: not a pad without a slot, nor one
    /// the Steam menu has.
    pub fn listens(&self, e: &Event) -> bool {
        match e {
            Event::GamepadButtonDown { which, .. }
            | Event::GamepadButtonUp { which, .. }
            | Event::GamepadAxisMotion { which, .. } => self.pads.listens(u32::from(*which)),
            _ => true,
        }
    }

    pub fn has_pad(&self) -> bool {
        self.pads.any()
    }

    /// True: a pad's combo ran its second; the overlay opens.
    pub fn combo_due(&mut self, now_ms: u64) -> bool {
        self.pads.combo_due(now_ms)
    }

    /// What the Steam button decides with time; `send`: the overlay is
    /// closed.
    pub fn turn(&mut self, now_ms: u64, send: bool) {
        self.pads.turn(now_ms, send);
    }

    /// When [`turn`](Input::turn) has something to do next.
    pub fn due(&self) -> Option<u64> {
        self.pads.due()
    }

    pub fn rumble(&mut self, index: u16, low: u16, high: u16) {
        if let Some(g) = self.handle(index)
            && let Err(e) = g.set_rumble(low, high, RUMBLE_MS)
        {
            eprintln!("podstage-play: rumble: {e}");
        }
    }

    fn handle(&mut self, index: u16) -> Option<&mut Gamepad> {
        self.handles.get_mut(&self.pads.which(usize::from(index))?)
    }

    /// The host wants a motion sensor of a pad (`LI_MOTION_TYPE_*`), this
    /// often a second; 0 ends it. SDL sends its values from here on.
    pub fn motion(&mut self, index: u16, kind: u8, rate_hz: u16) {
        let has = self.pads.motion_asked(usize::from(index), kind, rate_hz);
        let sensor = if kind == consts::MOTION_GYRO {
            SensorType::Gyroscope
        } else {
            SensorType::Accelerometer
        };
        eprintln!(
            "podstage-play: the host asks for the {sensor:?} of pad {index} at {rate_hz} Hz{}",
            if has { "" } else { ", which it does not have" }
        );
        if has
            && let Some(g) = self.handle(index)
            && let Err(e) = g.sensor_set_enabled(sensor, rate_hz != 0)
        {
            eprintln!("podstage-play: {sensor:?}: {e}");
        }
    }

    /// Handles `e`. True: the keyboard shortcut of the overlay
    /// (Ctrl+Alt+Shift+M), which the host never sees.
    pub fn event(&mut self, e: &Event, v: &View) -> bool {
        match e {
            Event::GamepadAdded { which, .. } => self.added(u32::from(*which)),
            Event::GamepadRemoved { which, .. } => {
                let which = u32::from(*which);
                self.pads.removed(which);
                self.tell();
                self.handles.remove(&which);
            }
            Event::GamepadButtonDown { which, button, .. } => {
                let which = u32::from(*which);
                if self.whole(which) {
                    self.clicks.firmware(*button);
                }
                self.pads.button(which, *button, true, v.now_ms, v.send);
            }
            Event::GamepadButtonUp { which, button, .. } => {
                self.pads
                    .button(u32::from(*which), *button, false, v.now_ms, v.send);
            }
            Event::GamepadTouchpadDown {
                which,
                touchpad,
                finger,
                x,
                y,
                pressure,
                ..
            } => self.pad_touch(
                *which,
                Phase::Down,
                (*touchpad, *finger),
                (*x, *y),
                *pressure,
                v,
            ),
            Event::GamepadTouchpadMotion {
                which,
                touchpad,
                finger,
                x,
                y,
                pressure,
                ..
            } => self.pad_touch(
                *which,
                Phase::Move,
                (*touchpad, *finger),
                (*x, *y),
                *pressure,
                v,
            ),
            Event::GamepadTouchpadUp {
                which,
                touchpad,
                finger,
                x,
                y,
                pressure,
                ..
            } => self.pad_touch(
                *which,
                Phase::Up,
                (*touchpad, *finger),
                (*x, *y),
                *pressure,
                v,
            ),
            Event::GamepadSensorUpdated {
                timestamp,
                which,
                sensor,
                data,
            } => {
                let kind = match sensor {
                    SensorType::Accelerometer => consts::MOTION_ACCEL,
                    SensorType::Gyroscope => consts::MOTION_GYRO,
                    _ => return false,
                };
                self.pads
                    .motion(u32::from(*which), kind, *data, *timestamp, v.send);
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
                match chord(*sc, *keymod) {
                    Some(Chord::Menu) => return true,
                    Some(Chord::Paste) => {
                        if v.send && !*repeat {
                            self.paste();
                        }
                        return false;
                    }
                    None => {}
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
        if self.handles.contains_key(&which) {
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
        let traits = Traits::of(&gamepad);
        let seen = Seen::new(kind, traits, |b| gamepad.has_button(b));
        if self.pads.added(which, seen).is_none() {
            eprintln!(
                "podstage-play: {} gets no slot: its controller has one, or all are taken",
                title(&gamepad)
            );
        }
        self.handles.insert(which, gamepad);
        self.tell();
    }

    /// Logs each slot whose pad changed, or the way it is sent.
    fn tell(&mut self) {
        for at in 0..MAX_PADS {
            let now = self
                .pads
                .which(at)
                .zip(self.pads.info(at))
                .map(|(which, info)| (which, info, self.pads.why(at)));
            if now == self.told.get(&at).copied() {
                continue;
            }
            let Some((which, info, why)) = now else {
                self.told.remove(&at);
                eprintln!("podstage-play: pad {at} is gone");
                continue;
            };
            self.told.insert(at, (which, info, why));
            let pad = self.handles.get(&which).map(title).unwrap_or_default();
            eprintln!(
                "podstage-play: pad {at} is {pad}, {why}: kind {}, capabilities {:#x}, buttons {:#x}",
                info.kind, info.caps, info.buttons
            );
        }
    }

    /// Whether the trackpads of the pad `which` are sent.
    fn whole(&self, which: u32) -> bool {
        self.pads
            .index(which)
            .and_then(|at| self.pads.info(at))
            .is_some_and(|i| i.trackpads)
    }

    /// A finger on a pad's own touchpad: `place` its touchpad and number.
    fn pad_touch(
        &mut self,
        which: JoystickId,
        phase: Phase,
        place: (i32, i32),
        at: (f32, f32),
        force: f32,
        v: &View,
    ) {
        let which = u32::from(which);
        let (Ok(touchpad), Ok(finger)) = (usize::try_from(place.0), usize::try_from(place.1))
        else {
            return;
        };
        let t = Touch {
            touchpad,
            finger,
            phase,
            at,
            force,
        };
        if self.whole(which) {
            self.clicks.touch(&t);
        }
        self.pads.touch(which, &t, v.now_ms, v.send);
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

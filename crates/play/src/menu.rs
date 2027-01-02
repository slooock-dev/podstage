//! What the main loop reads from SDL's events besides the stream's input.

use podstage_sdlui::input::{Raw, StickAxis};
use podstage_sdlui::scale;
use podstage_sdlui::sdl3::event::Event as SdlEvent;
use podstage_sdlui::sdl3::gamepad::Axis;
use podstage_sdlui::sdl3::mouse::MouseButton;
use podstage_sdlui::ui::{key_raw, pad_raw};

/// The mouse was used: whether it moved, or a button went down.
pub fn mouse_used(e: &SdlEvent) -> Option<bool> {
    match e {
        SdlEvent::MouseMotion { xrel, yrel, .. } => (*xrel != 0.0 || *yrel != 0.0).then_some(true),
        SdlEvent::MouseButtonDown { .. } => Some(false),
        _ => None,
    }
}

/// The menu's input: pad, keys, mouse and touch as a pointer in logical
/// units. `window` is the window's size in window coordinates, those of
/// mouse events; touch counts from 0 to 1 and SDL makes no mouse of it.
pub fn menu_raw(e: &SdlEvent, window: (u32, u32)) -> Option<Raw> {
    let k = scale(window.1.max(1));
    let finger = |x: f32, y: f32| (x * window.0 as f32 / k, y * window.1 as f32 / k);
    match e {
        SdlEvent::GamepadButtonDown { which, button, .. } => {
            pad_raw(u32::from(*which), *button, true)
        }
        SdlEvent::GamepadButtonUp { which, button, .. } => {
            pad_raw(u32::from(*which), *button, false)
        }
        SdlEvent::GamepadAxisMotion {
            which, axis, value, ..
        } => {
            let axis = match axis {
                Axis::LeftX => StickAxis::X,
                Axis::LeftY => StickAxis::Y,
                _ => return None,
            };
            Some(Raw::Stick {
                pad: u32::from(*which),
                axis,
                value: *value,
            })
        }
        SdlEvent::GamepadRemoved { which, .. } => Some(Raw::PadGone {
            pad: u32::from(*which),
        }),
        SdlEvent::KeyDown {
            keycode: Some(key),
            repeat,
            ..
        } => key_raw(*key, true, *repeat),
        SdlEvent::KeyUp {
            keycode: Some(key), ..
        } => key_raw(*key, false, false),
        SdlEvent::MouseButtonDown {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => Some(Raw::PointerDown { x: x / k, y: y / k }),
        SdlEvent::MouseButtonUp {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => Some(Raw::PointerUp { x: x / k, y: y / k }),
        SdlEvent::MouseMotion { x, y, .. } => Some(Raw::PointerMove { x: x / k, y: y / k }),
        SdlEvent::MouseWheel { y, .. } => Some(Raw::Wheel { y: *y }),
        SdlEvent::FingerDown { x, y, .. } => {
            let (x, y) = finger(*x, *y);
            Some(Raw::PointerDown { x, y })
        }
        SdlEvent::FingerUp { x, y, .. } => {
            let (x, y) = finger(*x, *y);
            Some(Raw::PointerUp { x, y })
        }
        SdlEvent::FingerMotion { x, y, .. } => {
            let (x, y) = finger(*x, *y);
            Some(Raw::PointerMove { x, y })
        }
        _ => None,
    }
}

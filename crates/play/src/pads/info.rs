//! What a pad is to the host: what SDL shows of it under the rules of the
//! stream, and which of its buttons it is told of.

use podstage_sdlui::controller::Controller;
use podstage_sdlui::sdl3::gamepad::Button;
use podstage_sdlui::steam::{Origin, Traits};

use super::state::{BUTTONS, LEFT_TRACKPAD_CLICK, TOUCHPAD_CLICK, button_flag};
use crate::ffi::consts;
use crate::trackpad::RightTrackpad;

/// What holds for every pad of the stream.
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    /// Gaming Mode. Elsewhere Steam's desktop layout moves the mouse with a
    /// Steam pad's trackpads already, so they are not sent.
    pub gaming: bool,
    /// Steam Input is off for the client. On a Deck Steam shows its own pad
    /// all the same, which then says nothing about who reads the trackpads.
    pub raw: bool,
    pub right: RightTrackpad,
    /// The session takes mouse and keyboard.
    pub mouse: bool,
    /// What the host is told every pad is.
    pub controller: Controller,
}

/// A pad as SDL shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// What SDL's type makes of it, a `LI_CTYPE_*`.
    pub kind: u8,
    pub traits: Traits,
    /// Which of [`BUTTONS`] it has, a bit each.
    has: u32,
}

impl Seen {
    pub fn new(kind: u8, traits: Traits, has: impl Fn(Button) -> bool) -> Seen {
        let has = (0..BUTTONS.len())
            .filter(|at| has(BUTTONS[*at]))
            .fold(0, |m, at| m | 1 << at);
        Seen { kind, traits, has }
    }

    pub(super) fn raw_steam(&self) -> bool {
        self.traits.origin() == Origin::RawSteam
    }

    /// A flag for each button it has.
    fn flags(&self, flag: impl Fn(Button) -> u32) -> u32 {
        (0..BUTTONS.len())
            .filter(|at| self.has & 1 << at != 0)
            .fold(0, |m, at| m | flag(BUTTONS[at]))
    }
}

/// What the arrival tells the host about a pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadInfo {
    pub kind: u8,
    /// Flags of the buttons it has.
    pub buttons: u32,
    pub caps: u16,
    /// The trackpads of a Steam pad are used: sent, or the right one as the
    /// mouse.
    pub trackpads: bool,
}

impl PadInfo {
    /// `sure`: a Steam pad may be sent whole.
    pub fn of(seen: &Seen, rules: &Rules, sure: bool) -> PadInfo {
        let (traits, raw) = (&seen.traits, seen.raw_steam());
        let trackpads = raw && sure && rules.gaming;
        let mut caps = consts::CAP_TRIGGERS_RUMBLE;
        let sends = trackpads && rules.controller.is_automatic();
        // An Xbox pad has nothing more. Steam's own pad stays the plain one
        // it is, whatever ids it bears.
        if rules.controller != Controller::Xbox
            && traits.origin() != Origin::Virtual
            && (sure || !raw)
        {
            let touchpad = sends || (!raw && traits.touchpads > 0);
            for (has, cap) in [
                (traits.accel, consts::CAP_ACCEL),
                (traits.gyro, consts::CAP_GYRO),
                (touchpad, consts::CAP_TOUCHPAD),
                (sends, consts::CAP_DUAL_TOUCHPAD),
            ] {
                if has {
                    caps |= cap;
                }
            }
        }
        PadInfo {
            kind: match rules.controller {
                Controller::Xbox => consts::PAD_XBOX,
                Controller::PlayStation => consts::PAD_PS,
                Controller::Automatic if raw && sure => consts::PAD_STEAM,
                Controller::Automatic => seen.kind,
            },
            buttons: seen.flags(|b| flag(seen, rules, trackpads, b)),
            caps,
            trackpads,
        }
    }
}

/// The flag of a pad's button, 0 for one the host never sees. `trackpads`:
/// those of a Steam pad are used.
pub(super) fn flag(seen: &Seen, rules: &Rules, trackpads: bool, b: Button) -> u32 {
    if !seen.raw_steam() {
        return button_flag(b).unwrap_or(0);
    }
    match b {
        // SDL's name for the left trackpad's click; the right one's is
        // Misc2.
        Button::Touchpad if trackpads && rules.controller.is_automatic() => LEFT_TRACKPAD_CLICK,
        Button::Misc2 if trackpads && rules.right == RightTrackpad::Steam => TOUCHPAD_CLICK,
        Button::Touchpad | Button::Misc2 => 0,
        // Steam and Quick Access open the device's own menus. Select held
        // is the session's Guide.
        Button::Guide | Button::Misc1 if rules.gaming || seen.traits.deck() => 0,
        _ => button_flag(b).unwrap_or(0),
    }
}

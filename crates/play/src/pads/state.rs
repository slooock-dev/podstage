//! A pad's buttons and axes as the protocol counts them, and the overlay
//! combo.

use podstage_sdlui::sdl3::gamepad::{Axis, Button};

/// GameStream button flags (`Limelight.h`) by SDL button. Misc2 to Misc6
/// have no flag.
pub fn button_flag(b: Button) -> Option<u32> {
    Some(match b {
        Button::DPadUp => 0x0001,
        Button::DPadDown => 0x0002,
        Button::DPadLeft => 0x0004,
        Button::DPadRight => 0x0008,
        Button::Start => 0x0010,
        Button::Back => 0x0020,
        Button::LeftStick => 0x0040,
        Button::RightStick => 0x0080,
        Button::LeftShoulder => 0x0100,
        Button::RightShoulder => 0x0200,
        Button::Guide => 0x0400,
        Button::South => 0x1000,
        Button::East => 0x2000,
        Button::West => 0x4000,
        Button::North => 0x8000,
        Button::RightPaddle1 => 0x01_0000,
        Button::LeftPaddle1 => 0x02_0000,
        Button::RightPaddle2 => 0x04_0000,
        Button::LeftPaddle2 => 0x08_0000,
        Button::Touchpad => 0x10_0000,
        Button::Misc1 => 0x20_0000,
        _ => return None,
    })
}

/// The left trackpad's click of a Steam pad, a flag between this client and
/// podstage's host (its patch `left-trackpad-click`): Moonlight has none.
/// Its flags end at 0x20_0000 (`MISC_FLAG`) and a next one would be
/// 0x40_0000, four bits below this one; the host's own begin above it. A
/// host without the patch looks up the flags it knows and drops this one.
pub const LEFT_TRACKPAD_CLICK: u32 = 0x0400_0000;
/// `TOUCHPAD_FLAG`: the right trackpad's click on the host's Steam
/// Controller, the touchpad's on a DualSense.
pub(super) const TOUCHPAD_CLICK: u32 = 0x10_0000;

/// The state that takes a pad out. moonlight-common-c makes one packet of
/// two states with the same buttons while the first still waits: the mask
/// without the pad would be lost, and with it a pad announced anew right
/// after, as the host keeps a virtual pad it has. No pad has this flag and
/// the host drops it.
pub(super) const TAKEN_OUT: PadState = PadState {
    buttons: 0x4000_0000,
    left_trigger: 0,
    right_trigger: 0,
    left_x: 0,
    left_y: 0,
    right_x: 0,
    right_y: 0,
};

/// Every SDL button with a flag, for the arrival's button mask.
pub(super) const BUTTONS: [Button; 22] = [
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
    Button::Start,
    Button::Back,
    Button::LeftStick,
    Button::RightStick,
    Button::LeftShoulder,
    Button::RightShoulder,
    Button::Guide,
    Button::South,
    Button::East,
    Button::West,
    Button::North,
    Button::RightPaddle1,
    Button::LeftPaddle1,
    Button::RightPaddle2,
    Button::LeftPaddle2,
    Button::Touchpad,
    Button::Misc1,
    Button::Misc2,
];

/// One pad as the protocol sends it: button flags, triggers 0 to 255,
/// sticks with Y counted upwards.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PadState {
    pub buttons: u32,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
}

impl PadState {
    pub fn button(&mut self, b: Button, down: bool) {
        self.flag(button_flag(b).unwrap_or(0), down);
    }

    pub(super) fn flag(&mut self, flag: u32, down: bool) {
        if down {
            self.buttons |= flag;
        } else {
            self.buttons &= !flag;
        }
    }

    pub fn axis(&mut self, a: Axis, v: i16) {
        // SDL counts Y downwards; -32768 has no positive twin.
        let up = -v.max(-i16::MAX);
        let trigger = (i32::from(v.max(0)) * 255 / i32::from(i16::MAX)) as u8;
        match a {
            Axis::LeftX => self.left_x = v,
            Axis::LeftY => self.left_y = up,
            Axis::RightX => self.right_x = v,
            Axis::RightY => self.right_y = up,
            Axis::TriggerLeft => self.left_trigger = trigger,
            Axis::TriggerRight => self.right_trigger = trigger,
        }
    }
}

/// Select, Start, L1 and R1 together.
pub(super) const COMBO: u32 = 0x0020 | 0x0010 | 0x0100 | 0x0200;
const COMBO_MS: u64 = 1000;

/// The overlay combo of one pad: due once per unbroken hold of
/// [`COMBO_MS`]. Other buttons may be held as well.
#[derive(Debug, Default)]
pub struct Combo {
    since: Option<u64>,
    fired: bool,
}

impl Combo {
    /// All four are down.
    pub fn held(buttons: u32) -> bool {
        buttons & COMBO == COMBO
    }

    pub fn update(&mut self, buttons: u32, now_ms: u64) {
        if Combo::held(buttons) {
            if self.since.is_none() {
                (self.since, self.fired) = (Some(now_ms), false);
            }
        } else {
            (self.since, self.fired) = (None, false);
        }
    }

    pub fn due(&mut self, now_ms: u64) -> bool {
        let due = !self.fired
            && self
                .since
                .is_some_and(|s| now_ms.saturating_sub(s) >= COMBO_MS);
        self.fired |= due;
        due
    }
}

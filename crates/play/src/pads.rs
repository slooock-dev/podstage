//! Pads as the protocol sees them: button flags, axes, the overlay combo,
//! and the slots the host knows them by. Before the stream runs the
//! library drops every input message, an arrival included, without an
//! error the caller sees: a pad open at that time is announced when the
//! stream starts, or the host makes a generic pad of its first update.

use podstage_sdlui::sdl3::gamepad::{Axis, Button};

use crate::ffi;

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

/// Every SDL button with a flag, for the arrival's button mask.
pub(crate) const BUTTONS: [Button; 21] = [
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
        if let Some(flag) = button_flag(b) {
            if down {
                self.buttons |= flag;
            } else {
                self.buttons &= !flag;
            }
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
const COMBO: u32 = 0x0020 | 0x0010 | 0x0100 | 0x0200;
const COMBO_MS: u64 = 1000;

/// The overlay combo of one pad: due once per unbroken hold of
/// [`COMBO_MS`]. Other buttons may be held as well.
#[derive(Debug, Default)]
pub struct Combo {
    since: Option<u64>,
    fired: bool,
}

impl Combo {
    pub fn update(&mut self, buttons: u32, now_ms: u64) {
        if buttons & COMBO == COMBO {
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

/// The protocol knows this many pads.
pub const MAX_PADS: usize = 16;

/// Where pad messages go: the stream, or a recorder in tests.
pub trait Wire {
    /// `kind` one of the `LI_CTYPE_*`, `caps` of the `LI_CCAP_*`.
    fn arrival(&mut self, index: u8, mask: u16, kind: u8, buttons: u32, caps: u16);
    fn state(&mut self, index: u8, mask: u16, state: &PadState);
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
}

/// What the arrival tells the host about a pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadInfo {
    pub kind: u8,
    /// Flags of the buttons it has.
    pub buttons: u32,
    pub caps: u16,
}

struct Slot {
    which: u32,
    info: PadInfo,
    state: PadState,
    combo: Combo,
    /// Buttons the overlay took: left out of what is sent until released
    /// once. Without it the press that closed the overlay reaches the game.
    swallow: u32,
}

impl Slot {
    /// The state as the host sees it.
    fn sent(&self) -> PadState {
        PadState {
            buttons: self.state.buttons & !self.swallow,
            ..self.state
        }
    }
}

/// The open pads by protocol slot. Nothing goes to the wire before
/// [`announce`](Pads::announce): the library would drop it.
pub struct Pads<W: Wire> {
    wire: W,
    slots: [Option<Slot>; MAX_PADS],
    live: bool,
}

impl<W: Wire> Pads<W> {
    pub fn new(wire: W) -> Pads<W> {
        Pads {
            wire,
            slots: Default::default(),
            live: false,
        }
    }

    pub fn wire(&self) -> &W {
        &self.wire
    }

    fn mask(&self) -> u16 {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_some())
            .fold(0, |m, (i, _)| m | 1 << i)
    }

    /// The slot of the SDL pad `which`.
    pub fn index(&self, which: u32) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.which == which))
    }

    /// Takes the pad into the first free slot and, once the stream runs,
    /// announces it. `None`: known already, or all slots taken.
    pub fn added(&mut self, which: u32, info: PadInfo) -> Option<usize> {
        if self.index(which).is_some() {
            return None;
        }
        let at = self.slots.iter().position(Option::is_none)?;
        self.slots[at] = Some(Slot {
            which,
            info,
            state: PadState::default(),
            combo: Combo::default(),
            swallow: 0,
        });
        if self.live {
            let mask = self.mask();
            self.wire
                .arrival(at as u8, mask, info.kind, info.buttons, info.caps);
            self.wire.state(at as u8, mask, &PadState::default());
        }
        Some(at)
    }

    /// Frees the pad's slot; a mask without it removes it on the host.
    pub fn removed(&mut self, which: u32) -> Option<usize> {
        let at = self.index(which)?;
        self.slots[at] = None;
        if self.live {
            let mask = self.mask();
            self.wire.state(at as u8, mask, &PadState::default());
        }
        Some(at)
    }

    /// Changes the pad's state; sent when it changed, the stream runs and
    /// `send` (the overlay is closed).
    pub fn change(&mut self, which: u32, now_ms: u64, send: bool, f: impl FnOnce(&mut PadState)) {
        let Some(at) = self.index(which) else { return };
        let mask = self.mask();
        let live = self.live;
        if let Some(s) = self.slots[at].as_mut() {
            let before = s.sent();
            f(&mut s.state);
            s.swallow &= s.state.buttons;
            s.combo.update(s.state.buttons, now_ms);
            let after = s.sent();
            if live && send && after != before {
                self.wire.state(at as u8, mask, &after);
            }
        }
    }

    /// The stream runs: the arrival and the state of every open pad, once.
    pub fn announce(&mut self) {
        if std::mem::replace(&mut self.live, true) {
            return;
        }
        let mask = self.mask();
        for (at, s) in self.slots.iter().enumerate() {
            if let Some(s) = s {
                let i = s.info;
                self.wire.arrival(at as u8, mask, i.kind, i.buttons, i.caps);
                self.wire.state(at as u8, mask, &s.sent());
            }
        }
    }

    /// Keeps every button held now from the host until its release: the
    /// overlay had it.
    pub fn swallow(&mut self) {
        for s in self.slots.iter_mut().flatten() {
            s.swallow = s.state.buttons;
        }
    }

    /// The overlay closed: the state of every pad, without the buttons it
    /// took.
    pub fn resume(&mut self) {
        self.swallow();
        self.send_all(false);
    }

    /// Sends the state of every pad, all released when `released`.
    pub fn send_all(&mut self, released: bool) {
        if !self.live {
            return;
        }
        let mask = self.mask();
        for (at, s) in self.slots.iter().enumerate() {
            if let Some(s) = s {
                let state = if released {
                    PadState::default()
                } else {
                    s.sent()
                };
                self.wire.state(at as u8, mask, &state);
            }
        }
    }

    /// True: a pad's combo ran its second.
    pub fn combo_due(&mut self, now_ms: u64) -> bool {
        let mut due = false;
        for s in self.slots.iter_mut().flatten() {
            due |= s.combo.due(now_ms);
        }
        due
    }
}

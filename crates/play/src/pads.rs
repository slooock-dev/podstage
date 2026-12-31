//! Pads as the protocol sees them: button flags, axes, the overlay combo,
//! and the slots the host knows them by. Before the stream runs the
//! library drops every input message, an arrival included, without an
//! error the caller sees: a pad open at that time is announced when the
//! stream starts, or the host makes a generic pad of its first update.
//!
//! A Steam pad read without Steam Input ([`Origin::RawSteam`]) is sent whole:
//! trackpads, motion, back buttons. [`Rules`] says where its right trackpad
//! goes, and the Deck's Steam menu takes every pad Steam does not hold back
//! itself ([`Pads::focus`]). In doubt (gamescope does not say who has the
//! input, or Steam shows its own pad for it too) it is the plain pad of
//! buttons and sticks an unknown one is.

use podstage_sdlui::sdl3::gamepad::Button;
use podstage_sdlui::steam::{Focus, Origin, Traits};

use crate::ffi::consts;
use crate::trackpad::{Click, LEFT, RIGHT, RightTrackpad, Stroke};

mod state;
mod touch;
mod wire;

use state::{BUTTONS, TAKEN_OUT, TOUCHPAD_CLICK};
pub use state::{Combo, LEFT_TRACKPAD_CLICK, PadState, button_flag};
pub use wire::{Phase, Stream, Touch, Wire};

/// The protocol knows this many pads.
pub const MAX_PADS: usize = 16;
/// The protocol's touchpads per pad, and the fingers followed on each.
const TOUCHPADS: usize = 2;
const FINGERS: usize = 2;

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

    fn raw_steam(&self) -> bool {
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
    /// The trackpads of a Steam pad are sent.
    pub trackpads: bool,
}

impl PadInfo {
    /// `sure`: a Steam pad may be sent whole.
    pub fn of(seen: &Seen, rules: &Rules, sure: bool) -> PadInfo {
        let (traits, raw) = (&seen.traits, seen.raw_steam());
        let trackpads = raw && sure && rules.gaming;
        let mut caps = consts::CAP_TRIGGERS_RUMBLE;
        // Steam's own pad stays the plain one it is, whatever ids it bears.
        if traits.origin() != Origin::Virtual && (sure || !raw) {
            let touchpad = trackpads || (!raw && traits.touchpads > 0);
            for (has, cap) in [
                (traits.accel, consts::CAP_ACCEL),
                (traits.gyro, consts::CAP_GYRO),
                (touchpad, consts::CAP_TOUCHPAD),
                (trackpads, consts::CAP_DUAL_TOUCHPAD),
            ] {
                if has {
                    caps |= cap;
                }
            }
        }
        PadInfo {
            kind: if raw && sure {
                consts::PAD_STEAM
            } else {
                seen.kind
            },
            buttons: seen.flags(|b| flag(seen, rules, trackpads, b)),
            caps,
            trackpads,
        }
    }
}

/// The flag of a pad's button, 0 for one the host never sees. `trackpads`:
/// those of a Steam pad are sent.
fn flag(seen: &Seen, rules: &Rules, trackpads: bool, b: Button) -> u32 {
    if !seen.raw_steam() {
        return button_flag(b).unwrap_or(0);
    }
    match b {
        // SDL's name for the left trackpad's click; the right one's is
        // Misc2.
        Button::Touchpad if trackpads => LEFT_TRACKPAD_CLICK,
        Button::Misc2 if trackpads && rules.right == RightTrackpad::Steam => TOUCHPAD_CLICK,
        Button::Touchpad | Button::Misc2 => 0,
        // Steam and Quick Access open the device's own menus. Select held
        // is the session's Guide.
        Button::Guide | Button::Misc1 if rules.gaming || seen.traits.deck() => 0,
        _ => button_flag(b).unwrap_or(0),
    }
}

/// How a motion sensor is sent.
#[derive(Debug, Default, Clone, Copy)]
struct Motion {
    /// Asked by the host, a second; 0: not.
    rate_hz: u16,
    /// Not before, in nanoseconds of SDL's clock.
    next: u64,
    /// The host has a value.
    sent: bool,
}

struct Slot {
    which: u32,
    seen: Seen,
    info: PadInfo,
    state: PadState,
    combo: Combo,
    /// Buttons the overlay took: left out of what is sent until released
    /// once. Without it the press that closed the overlay reaches the game.
    swallow: u32,
    /// Fingers the host has on the touchpads. One it was not told of (put
    /// down under the overlay) stays unknown to it until it is lifted.
    fingers: [[bool; FINGERS]; TOUCHPADS],
    /// Accelerometer, gyroscope.
    motion: [Motion; 2],
    /// Left and right trackpad.
    clicks: [Click; 2],
    /// The finger on the right trackpad, as the mouse.
    stroke: Stroke,
    /// The left mouse button is held by its click.
    clicked: bool,
}

impl Slot {
    fn new(which: u32, seen: Seen, info: PadInfo) -> Slot {
        Slot {
            which,
            seen,
            info,
            state: PadState::default(),
            combo: Combo::default(),
            swallow: 0,
            fingers: Default::default(),
            motion: Default::default(),
            clicks: Default::default(),
            stroke: Stroke::default(),
            clicked: false,
        }
    }

    /// The state as the host sees it.
    fn sent(&self) -> PadState {
        PadState {
            buttons: self.state.buttons & !self.swallow,
            ..self.state
        }
    }

    /// The Steam menu has this pad. Steam takes its own pad away itself.
    fn taken(&self, focus: Focus) -> bool {
        focus == Focus::Steam && self.seen.traits.origin() != Origin::Virtual
    }

    fn arrive(&self, at: u8, mask: u16, focus: Focus, wire: &mut impl Wire) {
        let i = self.info;
        wire.arrival(at, mask, i.kind, i.buttons, i.caps);
        let state = if self.taken(focus) {
            PadState::default()
        } else {
            self.sent()
        };
        wire.state(at, mask, &state);
    }

    /// Lets go of all the host holds of the pad.
    fn release(&mut self, at: u8, mask: u16, wire: &mut impl Wire) {
        wire.state(at, mask, &PadState::default());
        for (touchpad, fingers) in self.fingers.iter_mut().enumerate() {
            for (finger, down) in fingers.iter_mut().enumerate() {
                if std::mem::take(down) {
                    let t = Touch {
                        touchpad,
                        finger,
                        phase: Phase::Cancel,
                        at: (0.0, 0.0),
                        force: 0.0,
                    };
                    wire.touch(at, &t);
                }
            }
        }
        // The host keeps the last value: a turn would go on.
        if std::mem::take(&mut self.motion[1].sent) {
            wire.motion(at, consts::MOTION_GYRO, [0.0; 3]);
        }
        self.stroke.end();
        if std::mem::take(&mut self.clicked) {
            wire.click(false);
        }
    }
}

/// The open pads by protocol slot. Nothing goes to the wire before
/// [`announce`](Pads::announce): the library would drop it.
pub struct Pads<W: Wire> {
    wire: W,
    rules: Rules,
    focus: Focus,
    slots: [Option<Slot>; MAX_PADS],
    /// Steam's pads of a controller that has a slot itself: they get one
    /// when it goes.
    doubles: Vec<(u32, Seen)>,
    live: bool,
}

impl<W: Wire> Pads<W> {
    pub fn new(wire: W, rules: Rules) -> Pads<W> {
        Pads {
            wire,
            rules,
            focus: if rules.gaming {
                Focus::Unknown
            } else {
                Focus::Program
            },
            slots: Default::default(),
            doubles: Vec::new(),
            live: false,
        }
    }

    pub fn wire(&self) -> &W {
        &self.wire
    }

    pub fn any(&self) -> bool {
        self.mask() != 0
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

    /// The SDL pad of a slot.
    pub fn which(&self, index: usize) -> Option<u32> {
        Some(self.slots.get(index)?.as_ref()?.which)
    }

    /// What the host was told of the pad in a slot.
    pub fn info(&self, index: usize) -> Option<PadInfo> {
        Some(self.slots.get(index)?.as_ref()?.info)
    }

    /// Whether the overlay may read the pad: it has a slot, and the Steam
    /// menu does not have it.
    pub fn listens(&self, which: u32) -> bool {
        self.slots
            .iter()
            .flatten()
            .any(|s| s.which == which && !s.taken(self.focus))
    }

    /// Whether a Steam pad may be sent whole: it is known who has the
    /// input, and Steam shows no pad of its own for it. Such a one means
    /// Steam Input is on, which reads the trackpads itself, unless
    /// [`Rules::raw`] knows better.
    fn sure(&self, seen: &Seen) -> bool {
        self.focus != Focus::Unknown && !self.doubled(seen)
    }

    fn doubled(&self, seen: &Seen) -> bool {
        let mut doubles = self.doubles.iter();
        !self.rules.raw && doubles.any(|(_, d)| d.traits.stands_for(&seen.traits))
    }

    /// How the pad in a slot is sent and why, for the log.
    pub fn why(&self, index: usize) -> &'static str {
        let Some(Some(s)) = self.slots.get(index) else {
            return "no pad";
        };
        match s.seen.traits.origin() {
            Origin::Virtual => "Steam's virtual pad, as it is",
            Origin::Other => "with what it has",
            Origin::RawSteam if self.doubled(&s.seen) => {
                "a Steam controller, plain: Steam shows its own pad for it too"
            }
            Origin::RawSteam if self.focus == Focus::Unknown => {
                "a Steam controller, plain: nothing says yet who has the input"
            }
            Origin::RawSteam => "a Steam controller without Steam Input, whole",
        }
    }

    /// Takes the pad into the first free slot and, once the stream runs,
    /// announces it. `None`: known already, all slots taken, or Steam's pad
    /// of a controller that has a slot. Such a pad gives its slot to the
    /// controller.
    pub fn added(&mut self, which: u32, seen: Seen) -> Option<usize> {
        if self.index(which).is_some() || self.doubles.iter().any(|(w, _)| *w == which) {
            return None;
        }
        let slots = || self.slots.iter().flatten();
        if slots().any(|s| seen.traits.stands_for(&s.seen.traits)) {
            self.doubles.push((which, seen));
            self.settle();
            return None;
        }
        let doubles: Vec<(u32, Seen)> = slots()
            .filter(|s| s.seen.traits.stands_for(&seen.traits))
            .map(|s| (s.which, s.seen))
            .collect();
        for (double, _) in &doubles {
            self.free(*double);
        }
        self.doubles.extend(doubles);
        let at = self.slots.iter().position(Option::is_none)?;
        let info = PadInfo::of(&seen, &self.rules, self.sure(&seen));
        self.slots[at] = Some(Slot::new(which, seen, info));
        self.arrive(at);
        Some(at)
    }

    fn arrive(&mut self, at: usize) {
        let mask = self.mask();
        if self.live
            && let Some(s) = &self.slots[at]
        {
            s.arrive(at as u8, mask, self.focus, &mut self.wire);
        }
    }

    /// Frees the pad's slot; a mask without it removes it on the host.
    /// Steam's pads that stood back for it come in.
    pub fn removed(&mut self, which: u32) -> Option<usize> {
        self.doubles.retain(|(w, _)| *w != which);
        let at = self.free(which);
        if at.is_some() {
            for (double, seen) in std::mem::take(&mut self.doubles) {
                self.added(double, seen);
            }
        }
        self.settle();
        at
    }

    fn free(&mut self, which: u32) -> Option<usize> {
        let at = self.index(which)?;
        let gone = self.slots[at].take();
        self.gone(at, gone.is_some_and(|s| s.clicked));
        Some(at)
    }

    /// The slot is empty for the host.
    fn gone(&mut self, at: usize, clicked: bool) {
        if self.live {
            let mask = self.mask() & !(1 << at);
            self.wire.state(at as u8, mask, &TAKEN_OUT);
            if clicked {
                self.wire.click(false);
            }
        }
    }

    /// Makes each Steam pad what it may be now, whole or plain. The host
    /// keeps the virtual pad of a slot that is announced again, so a
    /// changed one is taken out first.
    fn settle(&mut self) {
        for at in 0..MAX_PADS {
            let Some(seen) = self.slots[at].as_ref().map(|s| s.seen) else {
                continue;
            };
            let info = PadInfo::of(&seen, &self.rules, self.sure(&seen));
            let Some(s) = self.slots[at].as_mut().filter(|s| s.info != info) else {
                continue;
            };
            let clicked = s.clicked;
            // What is held now is for the pad that goes.
            *s = Slot {
                state: s.state,
                combo: std::mem::take(&mut s.combo),
                swallow: s.state.buttons,
                ..Slot::new(s.which, seen, info)
            };
            self.gone(at, clicked);
            self.arrive(at);
        }
    }

    /// Changes the pad's state; sent when it changed, the stream runs and
    /// `send` (the overlay is closed).
    pub fn change(&mut self, which: u32, now_ms: u64, send: bool, f: impl FnOnce(&mut PadState)) {
        let Some(at) = self.index(which) else { return };
        let mask = self.mask();
        let live = self.live;
        if let Some(s) = self.slots[at].as_mut() {
            let taken = s.taken(self.focus);
            let before = s.sent();
            f(&mut s.state);
            s.swallow &= s.state.buttons;
            // In the Steam menu the combo is not ours.
            s.combo
                .update(if taken { 0 } else { s.state.buttons }, now_ms);
            let after = s.sent();
            if live && send && !taken && after != before {
                self.wire.state(at as u8, mask, &after);
            }
        }
    }

    /// A button by SDL's name.
    pub fn button(&mut self, which: u32, b: Button, down: bool, now_ms: u64, send: bool) {
        let Some(at) = self.index(which) else { return };
        let Some(s) = self.slots[at].as_mut() else {
            return;
        };
        let pad = match b {
            Button::Touchpad => LEFT,
            Button::Misc2 => RIGHT,
            _ => usize::MAX,
        };
        if s.seen.raw_steam()
            && let Some(click) = s.clicks.get_mut(pad)
        {
            let before = click.held();
            click.firmware(down);
            if click.held() != before {
                self.pressed(at, pad, now_ms, send);
            }
            return;
        }
        let flag = flag(&s.seen, &self.rules, s.info.trackpads, b);
        self.change(which, now_ms, send, |s| s.flag(flag, down));
    }

    /// Who has the input. The Steam menu takes the pads as the overlay
    /// does; `send`: the overlay is closed, so they come back with it.
    pub fn focus(&mut self, focus: Focus, send: bool) {
        let before = std::mem::replace(&mut self.focus, focus);
        if before == focus {
            return;
        }
        let mask = self.mask();
        for (at, s) in self.slots.iter_mut().enumerate() {
            let Some(s) = s else { continue };
            if s.seen.traits.origin() == Origin::Virtual {
                continue;
            }
            if focus != Focus::Program && self.live {
                s.release(at as u8, mask, &mut self.wire);
            }
            if s.taken(focus) {
                s.combo = Combo::default();
                continue;
            }
            if s.taken(before) {
                s.swallow = s.state.buttons;
            }
            // Not known who has the input: buttons and sticks go on.
            if self.live && send {
                self.wire.state(at as u8, mask, &s.sent());
            }
        }
        self.settle();
    }

    /// The stream runs: the arrival and the state of every open pad, once.
    pub fn announce(&mut self) {
        if std::mem::replace(&mut self.live, true) {
            return;
        }
        for at in 0..MAX_PADS {
            self.arrive(at);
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
        if !self.live {
            return;
        }
        let mask = self.mask();
        for (at, s) in self.slots.iter().enumerate() {
            if let Some(s) = s
                && !s.taken(self.focus)
            {
                self.wire.state(at as u8, mask, &s.sent());
            }
        }
    }

    /// Every pad released on the host: the overlay opened, or the window
    /// lost the focus.
    pub fn release(&mut self) {
        if !self.live {
            return;
        }
        let mask = self.mask();
        for (at, s) in self.slots.iter_mut().enumerate() {
            if let Some(s) = s {
                s.release(at as u8, mask, &mut self.wire);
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

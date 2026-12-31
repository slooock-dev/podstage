//! The trackpads, touchpads and motion of the open pads.

use podstage_sdlui::sdl3::gamepad::Button;
use podstage_sdlui::steam::Focus;

use super::{Motion, Pads, Phase, Touch, Wire, flag};
use crate::ffi::consts;
use crate::trackpad::{RIGHT, RightTrackpad};

impl<W: Wire> Pads<W> {
    /// The click of a Steam pad's trackpad `pad` changed: it goes where the
    /// trackpad goes.
    pub(super) fn pressed(&mut self, at: usize, pad: usize, now_ms: u64, send: bool) {
        let Some(s) = self.slots[at].as_mut() else {
            return;
        };
        let down = s.clicks[pad].held();
        if pad == RIGHT && self.rules.right == RightTrackpad::Mouse {
            let press = down && self.live && send && self.rules.mouse && s.info.trackpads;
            if press && self.focus == Focus::Program {
                s.clicked = true;
                self.wire.click(true);
            } else if !down && std::mem::take(&mut s.clicked) {
                self.wire.click(false);
            }
            return;
        }
        let b = [Button::Touchpad, Button::Misc2][pad];
        let flag = flag(&s.seen, &self.rules, s.info.trackpads, b);
        let which = s.which;
        self.change(which, now_ms, send, |s| s.flag(flag, down));
    }

    /// A finger on one of the pad's touchpads.
    pub fn touch(&mut self, which: u32, t: &Touch, now_ms: u64, send: bool) {
        let Some(at) = self.index(which) else { return };
        let Some(s) = self.slots[at].as_mut() else {
            return;
        };
        let lifted = matches!(t.phase, Phase::Up | Phase::Cancel);
        let mut pressed = false;
        if s.seen.raw_steam()
            && let Some(click) = s.clicks.get_mut(t.touchpad)
        {
            let before = click.held();
            click.force(if lifted { 0.0 } else { t.force });
            pressed = click.held() != before;
        }
        // A click ends before its finger goes and begins after it came.
        if pressed && lifted {
            self.pressed(at, t.touchpad, now_ms, send);
        }
        self.finger(at, t, send);
        if pressed && !lifted {
            self.pressed(at, t.touchpad, now_ms, send);
        }
    }

    fn finger(&mut self, at: usize, t: &Touch, send: bool) {
        let Some(s) = self.slots[at].as_mut() else {
            return;
        };
        let send = self.live && send && self.focus == Focus::Program;
        if s.seen.raw_steam() && t.touchpad == RIGHT && self.rules.right == RightTrackpad::Mouse {
            let mouse = send && self.rules.mouse && s.info.trackpads;
            match t.phase {
                Phase::Down if mouse => s.stroke.begin(t.at),
                Phase::Move if mouse => {
                    let (dx, dy) = s.stroke.go(t.at);
                    if (dx, dy) != (0, 0) {
                        self.wire.travel(dx, dy);
                    }
                }
                _ => s.stroke.end(),
            }
            return;
        }
        if s.info.caps & consts::CAP_TOUCHPAD == 0 {
            return;
        }
        let Some(down) = s
            .fingers
            .get_mut(t.touchpad)
            .and_then(|pad| pad.get_mut(t.finger))
        else {
            return;
        };
        let known = match t.phase {
            Phase::Down => {
                *down = send;
                send
            }
            Phase::Move => *down && send,
            Phase::Up | Phase::Cancel => std::mem::take(down),
        };
        if known {
            self.wire.touch(at as u8, t);
        }
    }

    /// The host asks for a sensor of the pad in slot `index`, this often a
    /// second; 0 ends it. False: that pad does not have it.
    pub fn motion_asked(&mut self, index: usize, kind: u8, rate_hz: u16) -> bool {
        let Some(Some(s)) = self.slots.get_mut(index) else {
            return false;
        };
        let (at, cap) = match kind {
            consts::MOTION_ACCEL => (0, consts::CAP_ACCEL),
            consts::MOTION_GYRO => (1, consts::CAP_GYRO),
            _ => return false,
        };
        if s.info.caps & cap == 0 {
            return false;
        }
        s.motion[at] = Motion {
            rate_hz,
            ..Motion::default()
        };
        true
    }

    /// A value of a sensor in SDL's units (m/s², radians a second), at
    /// `now_ns` of SDL's clock. Sent as often as the host asked: on average,
    /// so a sensor whose steps do not divide the rate is not slowed down.
    pub fn motion(&mut self, which: u32, kind: u8, v: [f32; 3], now_ns: u64, send: bool) {
        let Some(at) = self.index(which) else { return };
        let Some(s) = self.slots[at].as_mut() else {
            return;
        };
        let gyro = kind == consts::MOTION_GYRO;
        let m = &mut s.motion[usize::from(gyro)];
        if !self.live || !send || self.focus != Focus::Program || m.rate_hz == 0 || now_ns < m.next
        {
            return;
        }
        m.next = (m.next + 1_000_000_000 / u64::from(m.rate_hz)).max(now_ns);
        m.sent = true;
        let v = if gyro { v.map(f32::to_degrees) } else { v };
        self.wire.motion(at as u8, kind, v);
    }
}

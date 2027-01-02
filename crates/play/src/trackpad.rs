//! A Steam pad's trackpads as the client reads them. What only a hand on
//! the device can judge is here and nowhere else: who gets the right one,
//! the speed and the slack of the mouse, the force of a click.

use podstage_proto::api::Surface;
use podstage_sdlui::controller::Controller;

/// The mouse's travel for a stroke across the whole trackpad, in pixels of
/// the stream.
pub const STROKE_PX: f32 = 900.0;
/// How far a finger moves before the mouse follows, as a share of the
/// trackpad's width. A resting finger reads a few thousandths to and fro:
/// without it the pointer trembles.
pub const SLACK: f32 = 0.005;
/// The force that clicks and the one that lets go, as shares of the
/// sensor's range (32768). They are Steam's own, about 2650 and 1500; a
/// resting finger reads 800 to 1600. The trackpads have no switch, and
/// their firmware reports a click at about 9000 only, more than a firm
/// press.
pub const CLICK_DOWN: f32 = 0.08;
pub const CLICK_UP: f32 = 0.045;

/// SDL's numbers of the two.
pub const LEFT: usize = 0;
pub const RIGHT: usize = 1;

/// Who gets the right trackpad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightTrackpad {
    /// The mouse of the session: movement, its click the left button.
    Mouse,
    /// The Steam of the session, which maps it as the user set it there.
    Steam,
}

impl RightTrackpad {
    /// Steam's where Steam shows, unless the pointer is set to *Desktop*,
    /// whose trackpad clicks are to hit windows, or the pad is sent as one
    /// without trackpads. Without a known surface the mouse, which works on
    /// each.
    pub fn of(
        surface: Option<Surface>,
        desktop_pointer: bool,
        controller: Controller,
    ) -> RightTrackpad {
        match surface {
            Some(Surface::Bigpicture) if !desktop_pointer && controller.is_automatic() => {
                RightTrackpad::Steam
            }
            _ => RightTrackpad::Mouse,
        }
    }
}

/// A trackpad's click: the firmware's, or the finger's force.
#[derive(Debug, Default, Clone, Copy)]
pub struct Click {
    firmware: bool,
    forced: bool,
}

impl Click {
    pub fn held(&self) -> bool {
        self.firmware || self.forced
    }

    pub fn firmware(&mut self, down: bool) {
        self.firmware = down;
    }

    /// The force of the finger on it, 0 without one.
    pub fn force(&mut self, force: f32) {
        self.forced = force >= if self.forced { CLICK_UP } else { CLICK_DOWN };
    }
}

/// A finger that moves the mouse.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stroke {
    /// What the mouse followed so far; `None` without a finger.
    at: Option<(f32, f32)>,
    /// Travel short of a whole pixel.
    rest: (f32, f32),
}

impl Stroke {
    pub fn begin(&mut self, at: (f32, f32)) {
        *self = Stroke {
            at: Some(at),
            rest: (0.0, 0.0),
        };
    }

    /// The finger is lifted, or the mouse is no longer its: it moves
    /// nothing until it begins anew.
    pub fn end(&mut self) {
        self.at = None;
    }

    /// The finger moved to `to`: whole pixels of travel. The mouse follows
    /// at [`SLACK`] behind it, as on a string.
    pub fn go(&mut self, to: (f32, f32)) -> (i16, i16) {
        let Some(at) = self.at else { return (0, 0) };
        let (dx, dy) = (to.0 - at.0, to.1 - at.1);
        let far = dx.hypot(dy);
        if far <= SLACK {
            return (0, 0);
        }
        let part = (far - SLACK) / far;
        let (dx, dy) = (dx * part, dy * part);
        self.at = Some((at.0 + dx, at.1 + dy));
        let (x, y) = (self.rest.0 + dx * STROKE_PX, self.rest.1 + dy * STROKE_PX);
        self.rest = (x.fract(), y.fract());
        (x.trunc() as i16, y.trunc() as i16)
    }
}

#[cfg(test)]
mod tests {
    use podstage_testkit::covers;

    use super::*;

    #[test]
    fn the_pointer_setting_and_the_surface_place_the_right_trackpad() {
        covers!("F-PLY-05", "F-PLY-19", "F-RMT-07");
        use RightTrackpad::{Mouse, Steam};
        for (surface, desktop, who) in [
            (Some(Surface::Bigpicture), false, Steam),
            (Some(Surface::Bigpicture), true, Mouse),
            (Some(Surface::Podstage), false, Mouse),
            (Some(Surface::Podstage), true, Mouse),
            (None, false, Mouse),
        ] {
            let of = |controller| RightTrackpad::of(surface, desktop, controller);
            assert_eq!(of(Controller::Automatic), who, "{surface:?}");
            // Sent as a pad without trackpads, it is the mouse everywhere.
            assert_eq!(of(Controller::Xbox), Mouse, "{surface:?}");
            assert_eq!(of(Controller::PlayStation), Mouse, "{surface:?}");
        }
    }

    #[test]
    fn a_press_clicks_and_a_resting_finger_does_not() {
        covers!("F-PLY-05");
        let raw = |v: f32| v / 32768.0;
        let mut c = Click::default();
        for (force, held) in [
            (800.0, false),
            (1600.0, false),
            (2700.0, true),
            // Between the two it stays as it is.
            (1600.0, true),
            (1400.0, false),
            (2000.0, false),
        ] {
            c.force(raw(force));
            assert_eq!(c.held(), held, "{force}");
        }
        // The firmware's counts as well, and holds on its own.
        c.firmware(true);
        c.force(0.0);
        assert!(c.held());
        c.firmware(false);
        assert!(!c.held());
    }

    #[test]
    fn a_stroke_moves_the_mouse_and_a_resting_finger_does_not() {
        covers!("F-PLY-05");
        let mut s = Stroke::default();
        assert_eq!(s.go((0.9, 0.9)), (0, 0), "no finger");
        s.begin((0.2, 0.5));
        for at in 0..100 {
            let d = if at % 2 == 0 { 0.002 } else { -0.002 };
            assert_eq!(s.go((0.2 + d, 0.5 - d)), (0, 0), "a resting finger");
        }
        // In steps of less than a pixel: none of it is lost.
        let steps = 2000;
        let mut travel = 0i32;
        for at in 1..=steps {
            let (dx, dy) = s.go((0.2 + 0.5 * at as f32 / steps as f32, 0.5));
            travel += i32::from(dx);
            assert_eq!(dy, 0);
        }
        let whole = (0.5 - SLACK) * STROKE_PX;
        assert!((travel as f32 - whole).abs() < 2.0, "{travel} of {whole}");
        s.end();
        assert_eq!(s.go((0.1, 0.1)), (0, 0), "lifted");
        s.begin((0.1, 0.1));
        assert_eq!(s.go((0.1, 0.1)), (0, 0), "it starts where it lands");
    }
}

//! What the log says of a pad and of a Steam pad's trackpads.

use podstage_sdlui::sdl3::gamepad::{Button, Gamepad};

use crate::pads::{Phase, Touch};
use crate::trackpad::{CLICK_DOWN, LEFT, RIGHT};

/// A pad in the log: its name and ids.
pub(super) fn title(pad: &Gamepad) -> String {
    let (vendor, product) = (pad.vendor_id(), pad.product_id());
    format!(
        "{} ({:04x}:{:04x})",
        pad.name().unwrap_or_default(),
        vendor.unwrap_or(0),
        product.unwrap_or(0)
    )
}

/// What the log says of a Steam pad's trackpads: the first click of each,
/// the first the firmware reports, and how hard the first touches without a
/// click pressed. A click that does not come shows there.
#[derive(Default)]
pub(super) struct Clicks([Trackpad; 2]);

#[derive(Default)]
struct Trackpad {
    /// The newest and the highest force of the touch.
    force: (f32, f32),
    clicked: bool,
    firmware: bool,
    touches: u8,
}

/// Touches without a click the log names, per trackpad.
const TOUCHES: u8 = 5;
const SIDES: [&str; 2] = ["left", "right"];

impl Clicks {
    pub(super) fn firmware(&mut self, b: Button) {
        let at = match b {
            Button::Touchpad => LEFT,
            Button::Misc2 => RIGHT,
            _ => return,
        };
        let pad = &mut self.0[at];
        if !std::mem::replace(&mut pad.firmware, true) {
            eprintln!(
                "podstage-play: {} trackpad: first click of the firmware, force {:.3}",
                SIDES[at], pad.force.0
            );
        }
    }

    pub(super) fn touch(&mut self, t: &Touch) {
        let Some(pad) = self.0.get_mut(t.touchpad) else {
            return;
        };
        let side = SIDES[t.touchpad];
        match t.phase {
            Phase::Down => pad.force = (t.force, t.force),
            Phase::Move => pad.force = (t.force, pad.force.1.max(t.force)),
            Phase::Up | Phase::Cancel if !pad.clicked && pad.touches < TOUCHES => {
                pad.touches += 1;
                let most = pad.force.1;
                eprintln!(
                    "podstage-play: {side} trackpad: a touch without a click, force up to {most:.3}"
                );
            }
            Phase::Up | Phase::Cancel => {}
        }
        if !pad.clicked && pad.force.0 >= CLICK_DOWN {
            pad.clicked = true;
            eprintln!(
                "podstage-play: {side} trackpad: first click, force {:.3}",
                pad.force.0
            );
        }
    }
}

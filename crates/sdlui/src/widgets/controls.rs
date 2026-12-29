//! The controls a screen is made of: the focus ring, scrim and panel,
//! cards, buttons, the hold button, lists, the on-screen keys, progress and
//! the spinner.

use super::{Align, Button, Frame, Id, Kind, Part, Progress, Target, Text};
use crate::focus::{List, Picker, Rect};
use crate::hints::{Bind, Glyph};
use crate::theme::color::{self, Color};
use crate::theme::{
    BUTTON_RADIUS, FADE_MS, GAP, PANEL_ALPHA, RADIUS, RING, RING_GAP, ROW, S12, S24, SCRIM_ALPHA,
    TITLE, ease,
};

const BUSY_PERIOD_MS: u64 = 1500;
const SPIN_PERIOD_MS: u64 = 900;

impl Frame {
    /// The accent ring of the focus around `rect`, `t` of the way in.
    pub fn focus_ring(&mut self, rect: Rect, radius: f32, t: f32) {
        if t > 0.0 {
            self.ring(rect, radius, RING_GAP, RING, color::ACCENT.alpha(t));
        }
    }

    /// Darkens everything drawn so far for a panel on top; what lies below
    /// is no longer hit.
    pub fn scrim(&mut self) {
        let since = self.motion.since(self.motion.scrim, self.now);
        let t = self.eased(since, FADE_MS);
        self.motion.scrim_seen = Some(since.filter(|_| t < 1.0));
        let all = Rect::new(0.0, 0.0, self.width, self.height);
        self.fill(all, color::SCRIM.alpha(SCRIM_ALPHA * ease(t)));
        self.targets.clear();
        self.layer += 1;
    }

    /// The box of an overlay or dialog, over [`scrim`](Frame::scrim).
    pub fn panel(&mut self, rect: Rect) {
        self.round_rect(rect, RADIUS, color::RAISED.alpha(PANEL_ALPHA));
        self.ring(rect, RADIUS, -1.0, 1.0, color::STROKE);
    }

    /// A card that takes the focus when `id` is given.
    pub fn card(&mut self, rect: Rect, id: Option<Id>, focused: bool) {
        let fill = if focused {
            color::SURFACE.mix(color::STROKE, 0.6)
        } else {
            color::SURFACE
        };
        self.round_rect(rect, RADIUS, fill);
        if let Some(id) = id {
            if focused {
                let t = self.focus(id);
                self.focus_ring(rect, RADIUS, t);
            }
            self.targets.push((rect, Target::Focus(id)));
        }
    }

    pub fn button(&mut self, rect: Rect, id: Id, button: &Button) {
        let focused = button.focused && button.enabled;
        let (fill, ink) = match (button.enabled, button.kind) {
            (false, _) => (color::SURFACE, color::FAINT),
            (true, Kind::Primary) => (color::ACCENT, color::WHITE),
            (true, Kind::Secondary) => (secondary_fill(focused), color::TEXT),
            (true, Kind::Destructive) => (danger_tint(0.0), danger_ink(0.0)),
        };
        self.round_rect(rect, BUTTON_RADIUS, fill);
        if focused {
            let t = self.focus(id);
            self.focus_ring(rect, BUTTON_RADIUS, t);
        }
        let text = Text::new(&*button.label).semibold().color(ink).centered();
        self.text_mid(rect.inset_x(S12), &text);
        if button.enabled {
            self.targets.push((rect, Target::Focus(id)));
        }
    }

    /// The button of a destructive action: Y's badge with the ring of the
    /// running hold. Never focused, so Confirm cannot reach it; Y held or
    /// the pointer held on it fires it.
    pub fn hold_button(&mut self, rect: Rect, label: &str) {
        let hold = self.hold;
        self.round_rect(rect, BUTTON_RADIUS, danger_tint(hold));
        let parts = vec![
            Part::Glyph {
                glyph: Glyph::of(Bind::Hold, self.source),
                size: 28.0,
                hold: Some(hold),
            },
            Part::Gap(S12),
            Part::Text(Text::new(label).semibold().color(danger_ink(hold))),
        ];
        self.inline(rect.inset_x(S12), Align::Center, parts);
        self.targets.push((rect, Target::Hold));
    }

    /// Rows of [`ROW`]; row `i` has the id `first + i`.
    pub fn list(&mut self, area: Rect, first: Id, list: &List, items: &[String]) {
        for (i, row) in list.cells(area, ROW, GAP) {
            let Some(item) = items.get(i) else { continue };
            let focused = i == list.focus();
            self.round_rect(row, BUTTON_RADIUS, secondary_fill(focused));
            if focused {
                let t = self.focus(first + i);
                self.focus_ring(row, BUTTON_RADIUS, t);
            }
            self.text_mid(row.inset_x(S24), &Text::new(&**item).semibold());
            self.targets.push((row, Target::Focus(first + i)));
        }
    }

    /// Key `i`, counted row after row, has the id `first + i`.
    pub fn picker(&mut self, area: Rect, first: Id, picker: &Picker) {
        let rows = picker.rows();
        let widest = rows.iter().map(Vec::len).max().unwrap_or(1) as f32;
        let w = (area.w - GAP * (widest - 1.0)) / widest;
        let mut i = 0;
        for (r, keys) in rows.iter().enumerate() {
            for (c, key) in keys.iter().enumerate() {
                let x = area.x + c as f32 * (w + GAP);
                let y = area.y + r as f32 * (ROW + GAP);
                let rect = Rect::new(x, y, w, ROW);
                let focused = i == picker.focus() && picker.shows_focus();
                // Lit like a focused secondary: the accent fill stays the
                // primary's, one per screen.
                let fill = if focused {
                    secondary_fill(true)
                } else {
                    color::RAISED
                };
                self.round_rect(rect, BUTTON_RADIUS, fill);
                if focused {
                    let t = self.focus(first + i);
                    self.focus_ring(rect, BUTTON_RADIUS, t);
                }
                let label = Text::new(key.encode_utf8(&mut [0; 4]).to_owned()).size(TITLE);
                self.text_mid(rect, &label.color(color::TEXT).centered());
                self.targets.push((rect, Target::Focus(first + i)));
                i += 1;
            }
        }
    }

    pub fn progress(&mut self, rect: Rect, progress: &Progress) {
        let radius = rect.h / 2.0;
        self.round_rect(rect, radius, color::STROKE);
        let part = match *progress {
            Progress::Done(f) => Rect::new(rect.x, rect.y, rect.w * f.clamp(0.0, 1.0), rect.h),
            Progress::Busy => {
                self.animated = true;
                let at = (self.now % BUSY_PERIOD_MS) as f32 / BUSY_PERIOD_MS as f32;
                let w = rect.w / 4.0;
                Rect::new(rect.x + (rect.w - w) * at, rect.y, w, rect.h)
            }
        };
        if part.w > 0.0 {
            self.round_rect(part, radius, color::ACCENT);
        }
    }

    /// A turning arc of `radius` around `(x, y)`: work without a known end.
    pub fn spinner(&mut self, x: f32, y: f32, radius: f32) {
        use std::f32::consts::{PI, TAU};
        self.animated = true;
        let turn = (self.now % SPIN_PERIOD_MS) as f32 / SPIN_PERIOD_MS as f32;
        let width = (radius / 4.0).max(2.0);
        self.arc((x, y), radius, width, (0.0, TAU), color::STROKE);
        self.arc((x, y), radius, width, (turn * TAU, 1.5 * PI), color::ACCENT);
    }
}

/// The fill of a secondary button or row: a step above a panel, lighter
/// under the focus.
pub(super) fn secondary_fill(focused: bool) -> Color {
    if focused {
        color::STROKE.mix(color::SECONDARY, 0.12)
    } else {
        color::RAISED.mix(color::STROKE, 0.55)
    }
}

/// The fill of a destructive button, redder the further a hold is.
fn danger_tint(hold: f32) -> Color {
    color::RAISED.mix(color::DANGER, 0.18 + 0.5 * hold.clamp(0.0, 1.0))
}

/// Its text, white once the hold is done.
fn danger_ink(hold: f32) -> Color {
    color::DANGER.mix(color::WHITE, 0.4 + 0.6 * hold.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{Fill, Item, Shape};

    fn frame(now: u64, last: &Frame) -> Frame {
        let mut f = Frame::new(1280.0, 800.0, 0.0, now);
        f.motion = last.motion.clone().next();
        f
    }

    /// The alpha of the last focus ring drawn from item `from` on.
    fn ring_alpha(f: &Frame, from: usize) -> Option<f32> {
        f.items[from..].iter().rev().find_map(|i| match i {
            Item::Shape(Shape::Ring { .. }, Fill::Solid(p)) if p.color == color::ACCENT => {
                Some(p.alpha)
            }
            _ => None,
        })
    }

    #[test]
    fn test_an_overlay_focus_eases_beside_the_page_focus() {
        let row = Rect::new(0.0, 0.0, 200.0, 64.0);
        let page = |f: &mut Frame| f.button(row, 0, &Button::new("Page").focused(true));
        let mut f = Frame::new(1280.0, 800.0, 0.0, 0);
        page(&mut f);
        let mut f = frame(500, &f);
        page(&mut f);
        let mut f = frame(1000, &f);
        page(&mut f);
        assert_eq!(ring_alpha(&f, 0), Some(1.0), "the page's focus at rest");
        f.scrim();
        let overlay = f.items.len();
        f.button(row, 0, &Button::new("Panel").focused(true));
        assert_eq!(
            ring_alpha(&f, overlay),
            None,
            "the overlay's ring starts at 0"
        );
        assert!(f.animated);
    }

    #[test]
    fn test_a_scrim_fades_in_once() {
        let scrim = |f: &Frame| match f.items.last() {
            Some(Item::Fill(_, p)) => p.alpha,
            _ => panic!("a scrim"),
        };
        let mut f = Frame::new(1280.0, 800.0, 0.0, 0);
        f.scrim();
        assert_eq!(scrim(&f), 0.0, "it starts clear");
        assert!(f.animated);
        let mut f = frame(FADE_MS, &f);
        f.scrim();
        assert!((scrim(&f) - SCRIM_ALPHA).abs() < 1e-6);
        let mut f = frame(FADE_MS + 500, &f);
        f.scrim();
        assert!(!f.animated, "at rest");
        assert!((scrim(&f) - SCRIM_ALPHA).abs() < 1e-6);
    }

    #[test]
    fn test_a_short_column_sits_in_the_middle() {
        let column = |f: &mut Frame, y: f32| {
            f.button(Rect::new(0.0, y, 100.0, 100.0), 3, &Button::new("Go"));
            y + 100.0
        };
        let mut f = Frame::new(1280.0, 800.0, 0.0, 0);
        f.centred(0.0, 400.0, column);
        assert_eq!(f.targets[0].0.y, 150.0);
        assert!(matches!(f.items[0], Item::Shape(Shape::Round(r, _), _) if r.y == 150.0));
        // Too long for the room: it stays at the top.
        let mut f = Frame::new(1280.0, 800.0, 0.0, 0);
        f.centred(0.0, 50.0, column);
        assert_eq!(f.targets[0].0.y, 0.0);
    }
}

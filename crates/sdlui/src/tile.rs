//! Tiles with pictures, the placeholder of a tile without one, and the
//! status pill.

use crate::focus::{Grid, Rect};
use crate::theme::color::{self, Color};
use crate::theme::{BODY, CAPTION, FOCUS_SCALE, RADIUS, S8, S12};
use crate::widgets::{Align, Frame, Id, Image, Part, Target, Text};

/// Height of a tile's name and pill below its picture.
pub const LABEL_H: f32 = 44.0;
/// A pill's height.
pub const PILL_H: f32 = 28.0;
const PULSE_MS: u64 = 1200;

/// The state a pill names, which sets its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    Ready,
    /// Its dot pulses.
    Starting,
    Blocked,
    Failed,
    Stopped,
}

impl Status {
    pub fn color(self) -> Color {
        match self {
            Status::Running => color::SUCCESS,
            Status::Ready | Status::Starting => color::ACCENT,
            Status::Blocked => color::WARNING,
            Status::Failed => color::DANGER,
            Status::Stopped => color::FAINT,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pill {
    pub label: String,
    pub status: Status,
}

impl Pill {
    pub fn new(label: impl Into<String>, status: Status) -> Pill {
        Pill {
            label: label.into(),
            status,
        }
    }
}

/// One tile of a [`Grid`]: a 16:9 picture, its name and a pill.
#[derive(Debug, Clone)]
pub struct Tile {
    pub title: String,
    pub image: Option<Image>,
    pub pill: Option<Pill>,
    /// Its name is grey; still focusable.
    pub dimmed: bool,
    /// The tile that adds one: a plus instead of a picture.
    pub add: bool,
}

impl Tile {
    pub fn new(title: impl Into<String>) -> Tile {
        Tile {
            title: title.into(),
            image: None,
            pill: None,
            dimmed: false,
            add: false,
        }
    }

    pub fn pill(mut self, pill: Pill) -> Tile {
        self.pill = Some(pill);
        self
    }

    pub fn image(mut self, image: Image) -> Tile {
        self.image = Some(image);
        self
    }

    pub fn dimmed(mut self, dimmed: bool) -> Tile {
        self.dimmed = dimmed;
        self
    }

    pub fn add(mut self) -> Tile {
        self.add = true;
        self
    }
}

/// FNV-1a: the same name gives the same tint everywhere.
fn hash(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// Hue in degrees, saturation and lightness 0 to 1.
fn hsl(h: f32, s: f32, l: f32) -> Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let one = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color(one(r), one(g), one(b))
}

/// The placeholder's colours for `name`: gradient from, to, and the letter.
pub fn tint(name: &str) -> (Color, Color, Color) {
    let h = (hash(name) % 360) as f32;
    (hsl(h, 0.42, 0.22), hsl(h, 0.34, 0.10), hsl(h, 0.30, 0.38))
}

/// The pulse of a starting pill's dot, 0.35 to 1.
fn pulse(now: u64) -> f32 {
    let t = (now % PULSE_MS) as f32 / PULSE_MS as f32;
    0.675 + 0.325 * (t * std::f32::consts::TAU).cos()
}

impl Frame {
    /// The pill part of `pill`; a starting one keeps the frame moving.
    pub fn pill_part(&mut self, pill: &Pill) -> Part {
        let ink = pill.status.color();
        let alpha = if pill.status == Status::Starting {
            self.animate();
            pulse(self.now())
        } else {
            1.0
        };
        let label = Text::new(&*pill.label).size(CAPTION).semibold();
        Part::Pill {
            text: label.color(ink.mix(color::TEXT, 0.35)),
            tint: color::SURFACE.mix(ink, 0.2),
            dot: Some(ink.alpha(alpha)),
        }
    }

    /// `pill` at the left of `rect`, centred on its height.
    pub fn pill(&mut self, rect: Rect, pill: &Pill) {
        let part = self.pill_part(pill);
        self.inline(rect, Align::Left, vec![part]);
    }

    /// A tinted gradient with the first letter of `name`, large and faint:
    /// the picture of what has none.
    pub fn placeholder(&mut self, rect: Rect, radius: f32, name: &str) {
        let (from, to, ink) = tint(name);
        self.gradient(rect, radius, from, to);
        let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
        let size = (rect.h * 0.55).min(rect.w * 0.6).max(BODY);
        let text = Text::new(letter)
            .size(size)
            .semibold()
            .color(ink)
            .centered();
        self.text_mid(rect, &text);
    }

    /// The picture box of a tile: the picture, else `fallback`, grown and
    /// ringed while focused `t` of the way.
    fn picture_box(
        &mut self,
        rect: Rect,
        t: f32,
        image: Option<&Image>,
        fallback: &dyn Fn(&mut Frame, Rect),
    ) {
        let shown = rect.scaled(1.0 + (FOCUS_SCALE - 1.0) * t);
        match image {
            Some(image) => {
                self.round_rect(shown, RADIUS, color::SURFACE);
                self.image_round(shown, RADIUS, image);
            }
            None => fallback(self, shown),
        }
        self.focus_ring(shown, RADIUS, t);
    }

    /// Tiles of a 16:9 picture over their name and pill; tile `i` has the id
    /// `ids[i]`. A triangle under the last row says more follow.
    pub fn grid(&mut self, area: Rect, ids: &[Id], grid: &Grid, tiles: &[Tile]) {
        let cols = grid.columns() as f32;
        let gap = crate::theme::S16;
        let w = (area.w - gap * (cols - 1.0)) / cols;
        let height = w * 9.0 / 16.0 + LABEL_H;
        let cells = grid.cells(area, height, gap);
        if let Some((last, cell)) = cells.last()
            && last + 1 < grid.len()
        {
            let (cx, y) = (area.x + area.w / 2.0, cell.y + cell.h + gap / 2.0);
            let points = [(cx - 9.0, y - 4.0), (cx + 9.0, y - 4.0), (cx, y + 6.0)];
            self.triangle(points, color::SECONDARY);
        }
        for (i, cell) in cells {
            let (Some(tile), Some(&id)) = (tiles.get(i), ids.get(i)) else {
                continue;
            };
            let t = if i == grid.focus() && grid.shows_focus() {
                self.focus(id)
            } else {
                0.0
            };
            let art = Rect::new(cell.x, cell.y, cell.w, cell.w * 9.0 / 16.0);
            let name = tile.title.clone();
            if tile.add {
                self.picture_box(art, t, None, &|f, r| f.add_picture(r));
            } else {
                let fallback = move |f: &mut Frame, r: Rect| f.placeholder(r, RADIUS, &name);
                self.picture_box(art, t, tile.image.as_ref(), &fallback);
            }
            let ink = if tile.dimmed {
                color::FAINT
            } else {
                color::TEXT
            };
            let label = Rect::new(cell.x, art.y + art.h + S8, cell.w, LABEL_H - S8);
            let mut parts = vec![Part::Flex(Text::new(&*tile.title).semibold().color(ink))];
            if let Some(pill) = &tile.pill {
                parts.push(Part::Gap(S8));
                parts.push(self.pill_part(pill));
            }
            self.inline(label, Align::Left, parts);
            self.targets.push((cell, Target::Focus(id)));
        }
    }

    /// The picture of the tile that adds one: a plus on a quiet card.
    fn add_picture(&mut self, rect: Rect) {
        self.round_rect(rect, RADIUS, color::SURFACE);
        self.ring(rect, RADIUS, -1.0, 1.0, color::STROKE);
        let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        let (arm, bar) = ((rect.h * 0.18).max(S12), 4.0);
        let ink = color::SECONDARY;
        self.round_rect(
            Rect::new(cx - arm, cy - bar / 2.0, 2.0 * arm, bar),
            bar / 2.0,
            ink,
        );
        self.round_rect(
            Rect::new(cx - bar / 2.0, cy - arm, bar, 2.0 * arm),
            bar / 2.0,
            ink,
        );
    }

    /// A portrait tile of art with the id `id`.
    pub fn art_tile(&mut self, cell: Rect, id: Id, focused: bool, art: &Art) {
        let t = if focused { self.focus(id) } else { 0.0 };
        let label = art.name.clone();
        // The name in the lower part: the corner dot stays clear of it.
        let fallback = move |f: &mut Frame, r: Rect| {
            let (from, to, _) = tint(&label);
            f.gradient(r, RADIUS, from, to);
            let text = Text::new(&*label).semibold().wrapped();
            let top = r.y + r.h * 0.4;
            f.text(
                Rect::new(r.x + S12, top, r.w - 2.0 * S12, r.y + r.h - S12 - top),
                &text,
            );
        };
        self.picture_box(cell, t, art.image.as_ref(), &fallback);
        let shown = cell.scaled(1.0 + (FOCUS_SCALE - 1.0) * t);
        if art.dimmed {
            self.round_rect(shown, RADIUS, color::BACKGROUND.alpha(0.6));
        }
        if let Some(ink) = art.dot {
            let (x, y) = (shown.x + shown.w - 18.0, shown.y + 18.0);
            self.circle(x, y, 9.0, color::BACKGROUND.alpha(0.8));
            self.circle(x, y, 6.0, ink);
        }
        self.targets.push((cell, Target::Focus(id)));
    }
}

/// What an [`art_tile`](Frame::art_tile) shows: the art, else the name over
/// the placeholder; a dimmed one under a veil, a dot in its corner.
#[derive(Debug, Clone, Default)]
pub struct Art {
    pub image: Option<Image>,
    pub name: String,
    pub dimmed: bool,
    pub dot: Option<Color>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_name_keeps_its_tint_and_names_differ() {
        assert_eq!(tint("stream-a"), tint("stream-a"));
        assert_ne!(tint("stream-a").0, tint("stream-b").0);
        let (from, to, ink) = tint("example-game");
        // Dark, darker toward the corner, the letter lighter than both.
        let light = |c: Color| u32::from(c.0) + u32::from(c.1) + u32::from(c.2);
        assert!(light(to) < light(from) && light(from) < light(ink));
        assert!(light(ink) < 3 * 140, "faint, not bright");
    }
}

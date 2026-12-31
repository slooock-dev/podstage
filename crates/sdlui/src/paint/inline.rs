//! A row of [`Part`]s laid out with the font's own widths, in pixels: a
//! layout in logical units could only guess them, and a pill or key cap
//! too narrow for its text cuts it.

use std::f32::consts::{FRAC_PI_2, TAU};

use sdl3::render::{FRect, WindowCanvas};

use super::mesh::solid;
use super::{Cache, TextKey};
use crate::focus::Rect;
use crate::hints::Glyph;
use crate::shape::{self, Mesh};
use crate::theme::color::{self, Paint};
use crate::ui::{Error, failed};
use crate::widgets::{Align, Part, Text};

/// Inner margin of a pill, and its height in logical units.
const PILL_PAD: f32 = 10.0;
const PILL_H: f32 = 28.0;
const PILL_DOT: f32 = 8.0;

impl Cache<'_> {
    /// The width of `text` in pixels at `k`.
    fn width_of(&mut self, text: &Text, k: f32) -> f32 {
        if text.text.is_empty() {
            return 0.0;
        }
        let size = (text.size * k).round().max(1.0) as u16;
        let line = text.text.replace('\n', " ");
        match self.font(size, text.bold) {
            Ok(font) => font.size_of(&line).map_or(0.0, |(w, _)| w as f32),
            Err(_) => 0.0,
        }
    }

    /// The text of a glyph's key cap and its width.
    fn key_text(name: &str, size: f32) -> Text {
        Text::new(name)
            .size(size * 0.5)
            .semibold()
            .color(color::TEXT)
    }

    fn part_width(&mut self, part: &Part, k: f32) -> f32 {
        match part {
            Part::Text(t) => self.width_of(t, k),
            Part::Flex(_) => 0.0,
            Part::Gap(g) => g * k,
            Part::Dot(_, d) => d * k,
            Part::Glyph { glyph, size, .. } => match glyph {
                Glyph::Pad(_) | Glyph::PadMenu => size * k,
                Glyph::Key(name) => {
                    let w = self.width_of(&Cache::key_text(name, *size), k);
                    (w + 0.7 * size * k).max(size * k)
                }
            },
            Part::Pill { text, dot, .. } => {
                let dot = if dot.is_some() { PILL_DOT + 6.0 } else { 0.0 };
                self.width_of(text, k) + (2.0 * PILL_PAD + dot) * k
            }
        }
    }

    pub(super) fn inline(
        &mut self,
        canvas: &mut WindowCanvas,
        r: Rect,
        align: Align,
        parts: &[Part],
        k: f32,
    ) -> Result<(), Error> {
        let px = Rect::new(r.x * k, r.y * k, r.w * k, r.h * k);
        let mut widths: Vec<f32> = parts.iter().map(|p| self.part_width(p, k)).collect();
        let fixed: f32 = widths.iter().sum();
        let flex = parts.iter().position(|p| matches!(p, Part::Flex(_)));
        if let Some(at) = flex {
            widths[at] = (px.w - fixed).max(0.0);
        }
        let total: f32 = widths.iter().sum();
        let mut x = match align {
            Align::Left => px.x,
            Align::Center => px.x + (px.w - total) / 2.0,
            Align::Right => px.x + px.w - total,
        };
        let mid = px.y + px.h / 2.0;
        for (part, w) in parts.iter().zip(widths) {
            match part {
                Part::Text(t) => self.centred(canvas, TextKey::of(t, w + 1.0, k), x, mid)?,
                Part::Flex(t) => self.centred(canvas, TextKey::of(t, w, k), x, mid)?,
                Part::Gap(_) => {}
                Part::Dot(p, _) => self.dot(canvas, x + w / 2.0, mid, w / 2.0, *p)?,
                Part::Glyph { glyph, size, hold } => {
                    self.glyph(canvas, *glyph, (x, mid), (w, size * k), *hold, k)?;
                }
                Part::Pill { text, tint, dot: d } => {
                    let h = PILL_H * k;
                    let capsule = Rect::new(x, mid - h / 2.0, w, h);
                    self.solid(canvas, &shape::round_rect(capsule, h / 2.0), (*tint).into())?;
                    let mut at = x + PILL_PAD * k;
                    if let Some(p) = d {
                        self.dot(canvas, at + PILL_DOT * k / 2.0, mid, PILL_DOT * k / 2.0, *p)?;
                        at += (PILL_DOT + 6.0) * k;
                    }
                    let tw = self.width_of(text, k);
                    self.centred(canvas, TextKey::of(text, tw + 1.0, k), at, mid)?;
                }
            }
            x += w;
        }
        Ok(())
    }

    /// The text of `key` from `x`, centred on the height `mid`.
    fn centred(
        &mut self,
        canvas: &mut WindowCanvas,
        key: TextKey,
        x: f32,
        mid: f32,
    ) -> Result<(), Error> {
        if key.text.is_empty() {
            return Ok(());
        }
        let Some((texture, w, h)) = self.texture(key) else {
            return Ok(());
        };
        canvas
            .copy(
                texture,
                FRect::new(0.0, 0.0, w, h),
                FRect::new(x, mid - h / 2.0, w, h),
            )
            .map_err(failed)
    }

    /// A badge `w` x `h` pixels from `x`, centred on `mid`.
    fn glyph(
        &mut self,
        canvas: &mut WindowCanvas,
        glyph: Glyph,
        (x, mid): (f32, f32),
        (w, h): (f32, f32),
        hold: Option<f32>,
        k: f32,
    ) -> Result<(), Error> {
        let (cx, d) = (x + w / 2.0, h);
        let ink = color::BACKGROUND;
        match glyph {
            Glyph::Pad(letter) => {
                self.dot(canvas, cx, mid, d / 2.0, color::TEXT.into())?;
                let t = Text::new(letter.to_string())
                    .size(d * 0.58 / k)
                    .semibold()
                    .color(ink);
                let tw = self.width_of(&t, k);
                self.centred(canvas, TextKey::of(&t, tw + 1.0, k), cx - tw / 2.0, mid)?;
            }
            Glyph::PadMenu => {
                self.dot(canvas, cx, mid, d / 2.0, color::TEXT.into())?;
                let (bw, bh) = (d * 0.44, (d * 0.08).max(1.5));
                for i in [-1.0, 0.0, 1.0] {
                    let y = mid + i * d * 0.17 - bh / 2.0;
                    let bar = Rect::new(cx - bw / 2.0, y, bw, bh);
                    self.solid(canvas, &shape::round_rect(bar, bh / 2.0), ink.into())?;
                }
            }
            Glyph::Key(name) => {
                let cap = Rect::new(x, mid - d / 2.0, w, d);
                let fill = color::RAISED.mix(color::STROKE, 0.6);
                self.solid(canvas, &shape::round_rect(cap, d * 0.25), fill.into())?;
                self.solid(
                    canvas,
                    &shape::ring(cap, d * 0.25, -1.0, 1.0),
                    color::FAINT.into(),
                )?;
                let t = Cache::key_text(name, d / k);
                let tw = self.width_of(&t, k);
                self.centred(canvas, TextKey::of(&t, tw + 1.0, k), cx - tw / 2.0, mid)?;
            }
        }
        if let Some(done) = hold {
            let (r, width) = (d / 2.0 + 4.0 * k, 3.0 * k);
            let track = shape::arc(cx, mid, r, width, 0.0, TAU);
            self.solid(canvas, &track, color::STROKE.into())?;
            if done > 0.0 {
                let arc = shape::arc(cx, mid, r, width, -FRAC_PI_2, done.min(1.0) * TAU);
                self.solid(canvas, &arc, color::DANGER.into())?;
            }
        }
        Ok(())
    }

    /// `mesh`, in pixels, in one paint at the opacity drawn with.
    fn solid(&self, canvas: &mut WindowCanvas, mesh: &Mesh, p: Paint) -> Result<(), Error> {
        solid(canvas, mesh, self.dimmed(p))
    }

    fn dot(
        &self,
        canvas: &mut WindowCanvas,
        x: f32,
        y: f32,
        r: f32,
        p: Paint,
    ) -> Result<(), Error> {
        let rect = Rect::new(x - r, y - r, 2.0 * r, 2.0 * r);
        self.solid(canvas, &shape::round_rect(rect, r), p)
    }
}

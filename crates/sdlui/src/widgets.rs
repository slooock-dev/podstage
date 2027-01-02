//! What a screen draws. A [`Frame`] is a list of shapes, texts and pictures
//! plus the places the pointer can hit; no SDL, the drawing is in
//! [`paint`](crate::paint). Buttons and the other controls add to it in
//! `controls`, tiles and pills in [`tile`](crate::tile), the screen's
//! chrome in [`chrome`](crate::chrome).

use std::rc::Rc;

use crate::focus::Rect;
use crate::hints::{Glyph, Source};
use crate::paint::line_height;
use crate::theme::{BODY, CAPTION, DISPLAY, FOCUS_MS, TITLE, ease};

pub use crate::theme::color;
pub use crate::theme::{GAP, ROW};

use color::{Color, Paint};

/// Identifies a focusable widget of one screen; see
/// [`Screen::point`](crate::Screen::point).
pub type Id = usize;

mod controls;
mod field;

pub use field::TextField;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A line of text, cut with an ellipsis, or a wrapped block.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub text: String,
    pub size: f32,
    pub color: Color,
    pub align: Align,
    pub wrap: bool,
    /// Set in the SemiBold face.
    pub bold: bool,
}

impl Text {
    /// Body text.
    pub fn new(text: impl Into<String>) -> Text {
        Text {
            text: text.into(),
            size: BODY,
            color: color::TEXT,
            align: Align::Left,
            wrap: false,
            bold: false,
        }
    }

    pub fn title(text: impl Into<String>) -> Text {
        Text::new(text).size(TITLE).semibold()
    }

    pub fn display(text: impl Into<String>) -> Text {
        Text::new(text).size(DISPLAY).semibold()
    }

    /// Secondary text.
    pub fn caption(text: impl Into<String>) -> Text {
        Text::new(text).size(CAPTION).color(color::SECONDARY)
    }

    pub fn size(mut self, size: f32) -> Text {
        self.size = size;
        self
    }

    pub fn semibold(mut self) -> Text {
        self.bold = true;
        self
    }

    pub fn color(mut self, color: Color) -> Text {
        self.color = color;
        self
    }

    pub fn centered(mut self) -> Text {
        self.align = Align::Center;
        self
    }

    pub fn right(mut self) -> Text {
        self.align = Align::Right;
        self
    }

    pub fn wrapped(mut self) -> Text {
        self.wrap = true;
        self
    }
}

/// What a button does, which sets its colours. One primary per screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    Primary,
    #[default]
    Secondary,
    Destructive,
}

#[derive(Debug, Clone)]
pub struct Button {
    pub label: String,
    pub focused: bool,
    /// A disabled button is grey and not hit.
    pub enabled: bool,
    pub kind: Kind,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Button {
        Button {
            label: label.into(),
            focused: false,
            enabled: true,
            kind: Kind::Secondary,
        }
    }

    pub fn focused(mut self, focused: bool) -> Button {
        self.focused = focused;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Button {
        self.enabled = enabled;
        self
    }

    pub fn kind(mut self, kind: Kind) -> Button {
        self.kind = kind;
        self
    }

    pub fn primary(self) -> Button {
        self.kind(Kind::Primary)
    }
}

/// A decoded picture; a clone shares the pixels.
#[derive(Debug, Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Rc<[u8]>,
}

/// Larger pictures are refused: a picture file from the host or a game folder
/// must not exhaust the memory or exceed what a renderer takes as a texture.
pub const MAX_SIDE: u32 = 4096;

impl Image {
    pub fn from_png(bytes: &[u8]) -> Result<Image, String> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let (width, height) = (reader.info().width, reader.info().height);
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(format!("picture of {width}x{height} is too large"));
        }
        let size = reader.output_buffer_size().ok_or("picture is too large")?;
        let mut data = vec![0; size];
        let info = reader.next_frame(&mut data).map_err(|e| e.to_string())?;
        data.truncate(info.buffer_size());
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => data,
            png::ColorType::Rgb => data
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|&[r, g, b]| [r, g, b, 255])
                .collect(),
            png::ColorType::GrayscaleAlpha => data
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|&[g, a]| [g, g, g, a])
                .collect(),
            png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::Indexed => return Err("palette was not expanded".to_owned()),
        };
        Ok(Image {
            width,
            height,
            rgba: rgba.into(),
        })
    }
}

/// The part of a `width` x `height` picture that fills `to` without
/// distortion, cut evenly from both sides.
pub fn cover(width: u32, height: u32, to: Rect) -> Rect {
    let (w, h) = (width as f32, height as f32);
    let k = (to.w / w).max(to.h / h);
    let (cw, ch) = (to.w / k, to.h / k);
    Rect::new((w - cw) / 2.0, (h - ch) / 2.0, cw, ch)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// 0 to 1.
    Done(f32),
    /// Unknown how much is left: a moving block.
    Busy,
}

/// One piece of a row the painter lays out with the font's widths, left to
/// right in the row's [`Align`], each centred on the row's middle.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(Text),
    /// Takes the width the others leave, cut with an ellipsis.
    Flex(Text),
    Gap(f32),
    /// A filled circle of this diameter.
    Dot(Paint, f32),
    /// A button's badge `size` high; `hold` draws the ring of a running
    /// hold, 0 to 1.
    Glyph {
        glyph: Glyph,
        size: f32,
        hold: Option<f32>,
    },
    /// A capsule tinted with `tint` around a text and an optional dot.
    Pill {
        text: Text,
        tint: Color,
        dot: Option<Paint>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Shape {
    Round(Rect, f32),
    Ring {
        rect: Rect,
        radius: f32,
        gap: f32,
        width: f32,
    },
    Arc {
        cx: f32,
        cy: f32,
        radius: f32,
        width: f32,
        from: f32,
        sweep: f32,
    },
    Triangle([(f32, f32); 3]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Fill {
    Solid(Paint),
    /// From the top left corner of the shape's box to its bottom right.
    Gradient(Color, Color),
}

#[derive(Debug, Clone)]
pub(crate) enum Item {
    Fill(Rect, Paint),
    Shape(Shape, Fill),
    Label(Rect, Text),
    /// A picture cropped to its box, with corners of the radius.
    Picture(Rect, Image, f32),
    Inline(Rect, Align, Vec<Part>),
    /// How much of the items after it shows, 0 to 1.
    Opacity(f32),
}

impl Item {
    /// The item `dy` lower.
    fn lower(&mut self, dy: f32) {
        match self {
            Item::Fill(r, _) | Item::Label(r, _) | Item::Picture(r, ..) | Item::Inline(r, ..) => {
                r.y += dy;
            }
            Item::Shape(shape, _) => match shape {
                Shape::Round(r, _) | Shape::Ring { rect: r, .. } => r.y += dy,
                Shape::Arc { cy, .. } => *cy += dy,
                Shape::Triangle(points) => points.iter_mut().for_each(|p| p.1 += dy),
            },
            Item::Opacity(_) => {}
        }
    }
}

/// A place the pointer can hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Target {
    Focus(Id),
    Hold,
}

/// The focus from frame to frame, for its ring to ease in: each focused
/// widget by its layer and id and since when, `None` for a focus at rest.
/// A page under an overlay keeps its own focus beside the overlay's, also
/// on the same id.
#[derive(Debug, Clone, Default)]
pub(crate) struct Motion {
    /// The focus the last frame drew.
    pub(crate) last: Vec<((usize, Id), Option<u64>)>,
    /// The focus this frame drew.
    pub(crate) seen: Vec<((usize, Id), Option<u64>)>,
    /// Since when the last frame drew a scrim, for its fade; `None` without
    /// one or at rest.
    pub(crate) scrim: Option<Option<u64>>,
    /// The scrim this frame drew.
    pub(crate) scrim_seen: Option<Option<u64>>,
    /// Draws every motion as ended.
    pub(crate) settled: bool,
}

impl Motion {
    /// The motion the next frame starts from.
    pub(crate) fn next(&mut self) -> Motion {
        Motion {
            last: std::mem::take(&mut self.seen),
            seen: Vec::new(),
            scrim: self.scrim_seen.take(),
            scrim_seen: None,
            settled: false,
        }
    }

    /// Since when a motion keyed in `last` runs: new now, `None` at rest.
    fn since(&self, last: Option<Option<u64>>, now: u64) -> Option<u64> {
        match last {
            _ if self.settled => None,
            Some(since) => since,
            None => Some(now),
        }
    }
}

/// One picture of a screen.
#[derive(Debug)]
pub struct Frame {
    width: f32,
    height: f32,
    hold: f32,
    now: u64,
    pub(crate) source: Source,
    pub(crate) motion: Motion,
    pub(crate) items: Vec<Item>,
    pub(crate) targets: Vec<(Rect, Target)>,
    /// Something moves: draw again soon.
    pub(crate) animated: bool,
    /// Scrims drawn so far: what follows one lies on an overlay.
    pub(crate) layer: usize,
}

impl Frame {
    pub(crate) fn new(width: f32, height: f32, hold: f32, now: u64) -> Frame {
        Frame {
            width,
            height,
            hold,
            now,
            source: Source::default(),
            motion: Motion::default(),
            items: Vec::new(),
            targets: Vec::new(),
            animated: false,
            layer: 0,
        }
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    /// The texts on the frame in the order drawn: what a test reads off a
    /// page.
    pub fn texts(&self) -> Vec<&str> {
        let mut all = Vec::new();
        for item in &self.items {
            match item {
                Item::Label(_, text) => all.push(&*text.text),
                Item::Inline(_, _, parts) => all.extend(parts.iter().filter_map(|p| match p {
                    Part::Text(text) | Part::Flex(text) | Part::Pill { text, .. } => {
                        Some(&*text.text)
                    }
                    _ => None,
                })),
                _ => {}
            }
        }
        all
    }

    /// Milliseconds of the router's clock.
    pub fn now(&self) -> u64 {
        self.now
    }

    /// Where the last input came from.
    pub fn source(&self) -> Source {
        self.source
    }

    /// How much of a running hold is done, 0 to 1.
    pub fn hold(&self) -> f32 {
        self.hold
    }

    /// Draw again soon: something on the frame moves.
    pub fn animate(&mut self) {
        self.animated = true;
    }

    /// What `draw` adds, `opacity` of it showing, 0 to 1. For fills, shapes,
    /// texts and rows of parts; a picture shows in full.
    pub fn faded(&mut self, opacity: f32, draw: impl FnOnce(&mut Frame)) {
        self.items.push(Item::Opacity(opacity));
        draw(self);
        self.items.push(Item::Opacity(1.0));
    }

    /// How far the focus on `id` has eased in, 0 to 1. A focus new to this
    /// frame or to its layer starts at 0.
    pub fn focus(&mut self, id: Id) -> f32 {
        let key = (self.layer, id);
        let last = self.motion.last.iter().find(|(at, _)| *at == key);
        let since = self.motion.since(last.map(|(_, s)| *s), self.now);
        let t = self.eased(since, FOCUS_MS);
        self.motion.seen.push((key, since.filter(|_| t < 1.0)));
        ease(t)
    }

    /// How far a motion running `since` has come over `ms`, 0 to 1; asks
    /// for the next frame until it ends.
    pub(crate) fn eased(&mut self, since: Option<u64>, ms: u64) -> f32 {
        let t = since.map_or(1.0, |at| {
            (self.now.saturating_sub(at) as f32 / ms as f32).min(1.0)
        });
        if t < 1.0 {
            self.animated = true;
        }
        t
    }

    /// A column `draw` lays out from `top` and returns the end of, lowered
    /// to the middle of `top..bottom` when it is shorter.
    pub fn centred(&mut self, top: f32, bottom: f32, draw: impl FnOnce(&mut Frame, f32) -> f32) {
        let (items, targets) = (self.items.len(), self.targets.len());
        let end = draw(self, top);
        let dy = ((bottom - end) / 2.0).floor();
        if dy > 0.0 {
            for item in self.items.iter_mut().skip(items) {
                item.lower(dy);
            }
            for (rect, _) in self.targets.iter_mut().skip(targets) {
                rect.y += dy;
            }
        }
    }

    pub fn fill(&mut self, rect: Rect, paint: impl Into<Paint>) {
        self.items.push(Item::Fill(rect, paint.into()));
    }

    pub fn text(&mut self, rect: Rect, text: &Text) {
        self.items.push(Item::Label(rect, text.clone()));
    }

    /// A line of `text` centred on the height of `rect`.
    pub fn text_mid(&mut self, rect: Rect, text: &Text) {
        let h = line_height(text.size);
        let line = Rect::new(rect.x, rect.y + (rect.h - h) / 2.0, rect.w, h);
        self.text(line, text);
    }

    pub fn round_rect(&mut self, rect: Rect, radius: f32, paint: impl Into<Paint>) {
        let fill = Fill::Solid(paint.into());
        self.items
            .push(Item::Shape(Shape::Round(rect, radius), fill));
    }

    /// `rect` rounded, filled from `from` at its top left to `to` at its
    /// bottom right.
    pub fn gradient(&mut self, rect: Rect, radius: f32, from: Color, to: Color) {
        let fill = Fill::Gradient(from, to);
        self.items
            .push(Item::Shape(Shape::Round(rect, radius), fill));
    }

    /// A ring `width` wide, `gap` outside `rect`.
    pub fn ring(&mut self, rect: Rect, radius: f32, gap: f32, width: f32, paint: impl Into<Paint>) {
        let shape = Shape::Ring {
            rect,
            radius,
            gap,
            width,
        };
        self.items
            .push(Item::Shape(shape, Fill::Solid(paint.into())));
    }

    /// A filled circle around `(x, y)`.
    pub fn circle(&mut self, x: f32, y: f32, radius: f32, paint: impl Into<Paint>) {
        let rect = Rect::new(x - radius, y - radius, 2.0 * radius, 2.0 * radius);
        self.round_rect(rect, radius, paint);
    }

    pub fn triangle(&mut self, points: [(f32, f32); 3], paint: impl Into<Paint>) {
        let shape = Shape::Triangle(points);
        self.items
            .push(Item::Shape(shape, Fill::Solid(paint.into())));
    }

    /// A stroke `width` wide along the circle of `radius` around `centre`,
    /// from `from` radians (0 is right, clockwise) over `sweep`.
    pub fn arc(
        &mut self,
        centre: (f32, f32),
        radius: f32,
        width: f32,
        turn: (f32, f32),
        paint: impl Into<Paint>,
    ) {
        let shape = Shape::Arc {
            cx: centre.0,
            cy: centre.1,
            radius,
            width,
            from: turn.0,
            sweep: turn.1,
        };
        self.items
            .push(Item::Shape(shape, Fill::Solid(paint.into())));
    }

    /// Fills `rect`, cropped to the centre.
    pub fn image(&mut self, rect: Rect, image: &Image) {
        self.items.push(Item::Picture(rect, image.clone(), 0.0));
    }

    /// Fills `rect` with rounded corners, cropped to the centre.
    pub fn image_round(&mut self, rect: Rect, radius: f32, image: &Image) {
        self.items.push(Item::Picture(rect, image.clone(), radius));
    }

    /// A row of parts laid out by the painter; see [`Part`].
    pub fn inline(&mut self, rect: Rect, align: Align, parts: Vec<Part>) {
        self.items.push(Item::Inline(rect, align, parts));
    }
}

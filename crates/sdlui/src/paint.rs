//! A [`Frame`] onto an SDL canvas. Pictures and rasterised texts are kept as
//! textures from frame to frame; what a frame no longer shows is dropped.
//! Shapes go through SDL's geometry call ([`mesh`]), rows of parts are laid
//! out with the font's widths ([`inline`]).

mod inline;
mod mesh;

use std::collections::HashMap;

use sdl3::iostream::IOStream;
use sdl3::pixels::{Color as SdlColor, PixelFormat};
use sdl3::render::{BlendMode, FRect, Texture, TextureCreator, WindowCanvas};
use sdl3::ttf::{Font, Sdl3TtfContext};
use sdl3::video::WindowContext;

use crate::focus::Rect;
use crate::text::elide;
use crate::theme::color::{self, Paint};
use crate::ui::{Error, failed};
use crate::widgets::{Align, Frame, Image, Item, Text};

const REGULAR: &[u8] = include_bytes!("../assets/NotoSans-Regular.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../assets/NotoSans-SemiBold.ttf");

/// The height of one line of text of `size`, from the font's ascender and
/// descender (the same in both faces). A box lower than this cuts the
/// glyphs at its bottom.
pub fn line_height(size: f32) -> f32 {
    // Without the tables the guess errs high: a box too high cuts nothing.
    (size * em_height(REGULAR).unwrap_or(1.5)).ceil() + 1.0
}

/// Ascender to descender of the font, in em.
pub(crate) fn em_height(font: &[u8]) -> Option<f32> {
    let word = |at: usize| Some(u16::from_be_bytes(font.get(at..at + 2)?.try_into().ok()?));
    let table = |tag: &[u8; 4]| {
        let entry = (0..usize::from(word(4)?))
            .map(|i| 12 + 16 * i)
            .find(|at| font.get(*at..at + 4) == Some(tag))?;
        Some((usize::from(word(entry + 8)?) << 16) | usize::from(word(entry + 10)?))
    };
    let (head, hhea) = (table(b"head")?, table(b"hhea")?);
    let units = f32::from(word(head + 18)?);
    let ascender = f32::from(word(hhea + 4)? as i16);
    let descender = f32::from(word(hhea + 6)? as i16);
    (units > 0.0).then_some((ascender - descender) / units)
}

/// Both faces, for a test that they keep one line height.
pub fn faces() -> [&'static [u8]; 2] {
    [REGULAR, SEMIBOLD]
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct TextKey {
    text: String,
    size: u16,
    width: u32,
    color: (u8, u8, u8),
    wrap: bool,
    bold: bool,
}

impl TextKey {
    /// `text` at `k` pixels per unit, at most `width` pixels wide.
    fn of(text: &Text, width: f32, k: f32) -> TextKey {
        TextKey {
            text: text.text.clone(),
            size: (text.size * k).round().max(1.0) as u16,
            width: width.max(1.0) as u32,
            color: (text.color.0, text.color.1, text.color.2),
            wrap: text.wrap,
            bold: text.bold,
        }
    }
}

/// `None`: it could not be made, which is not tried again while it is shown.
struct Kept<T> {
    made: Option<T>,
    used: bool,
}

struct Picture<'c> {
    /// Held so the address of its pixels, the key, is not taken by another.
    _pixels: Image,
    texture: Option<Texture<'c>>,
}

/// The textures of one window, made by its
/// [`textures`](crate::Ui::textures).
pub struct Cache<'c> {
    creator: &'c TextureCreator<WindowContext>,
    ttf: Sdl3TtfContext,
    /// By pixel size and face.
    fonts: HashMap<(u16, bool), Font<'static>>,
    texts: HashMap<TextKey, Kept<(Texture<'c>, u32, u32)>>,
    pictures: HashMap<usize, Kept<Picture<'c>>>,
    made: usize,
    /// Of what is drawn now ([`Item::Opacity`]).
    opacity: f32,
}

impl<'c> Cache<'c> {
    pub fn new(creator: &'c TextureCreator<WindowContext>) -> Result<Cache<'c>, Error> {
        Ok(Cache {
            creator,
            ttf: sdl3::ttf::init().map_err(failed)?,
            fonts: HashMap::new(),
            texts: HashMap::new(),
            pictures: HashMap::new(),
            made: 0,
            opacity: 1.0,
        })
    }

    /// How many textures were made or tried so far.
    pub fn made(&self) -> usize {
        self.made
    }

    /// Forgets every texture: the renderer lost them.
    pub fn clear(&mut self) {
        self.texts.clear();
        self.pictures.clear();
    }

    /// The window's background, then [`paint_over`](Cache::paint_over).
    pub(crate) fn paint(
        &mut self,
        canvas: &mut WindowCanvas,
        frame: &Frame,
        k: f32,
    ) -> Result<(), Error> {
        canvas.set_draw_color(sdl_color(color::BACKGROUND.into()));
        canvas.clear();
        self.paint_over(canvas, frame, k)
    }

    /// `frame` over what the canvas holds, at its top left corner. `k` is
    /// pixels per logical unit. A text or picture that cannot become a
    /// texture is left out or replaced, never an error: one bad cover file
    /// must not end the client.
    pub fn paint_over(
        &mut self,
        canvas: &mut WindowCanvas,
        frame: &Frame,
        k: f32,
    ) -> Result<(), Error> {
        canvas.set_blend_mode(BlendMode::Blend);
        self.opacity = 1.0;
        for item in &frame.items {
            match item {
                Item::Fill(r, p) => fill(canvas, *r, self.dimmed(*p), k)?,
                Item::Shape(shape, paint) => self.shape(canvas, shape, *paint, k)?,
                Item::Label(r, text) => self.label(canvas, *r, text, k)?,
                Item::Picture(r, image, radius) => self.picture(canvas, *r, image, *radius, k)?,
                Item::Inline(r, align, parts) => self.inline(canvas, *r, *align, parts, k)?,
                Item::Opacity(o) => self.opacity = *o,
            }
        }
        self.texts.retain(|_, t| std::mem::take(&mut t.used));
        self.pictures.retain(|_, p| std::mem::take(&mut p.used));
        Ok(())
    }

    /// `p` at the opacity drawn with.
    fn dimmed(&self, p: Paint) -> Paint {
        p.color.alpha(p.alpha * self.opacity)
    }

    fn label(
        &mut self,
        canvas: &mut WindowCanvas,
        r: Rect,
        text: &Text,
        k: f32,
    ) -> Result<(), Error> {
        let key = TextKey::of(text, r.w * k, k);
        let (x, y, w) = (r.x * k, r.y * k, r.w * k);
        self.text_at(canvas, key, (x, y), (w, r.h * k), text.align)
    }

    /// The text of `key` in the box at `at`, `size` pixels large, aligned
    /// in it. A block higher than its box is cut at the bottom.
    fn text_at(
        &mut self,
        canvas: &mut WindowCanvas,
        key: TextKey,
        at: (f32, f32),
        size: (f32, f32),
        align: Align,
    ) -> Result<(), Error> {
        // SDL_ttf refuses an empty string.
        if key.text.is_empty() {
            return Ok(());
        }
        let Some((texture, w, h)) = self.texture(key) else {
            return Ok(());
        };
        let x = match align {
            Align::Left => at.0,
            Align::Center => at.0 + (size.0 - w) / 2.0,
            Align::Right => at.0 + size.0 - w,
        };
        let shown = h.min(size.1).max(1.0);
        canvas
            .copy(
                texture,
                FRect::new(0.0, 0.0, w, shown),
                FRect::new(x, at.1, w, shown),
            )
            .map_err(failed)
    }

    /// The texture of `key` at the opacity drawn with and its size, made on
    /// first use.
    fn texture(&mut self, key: TextKey) -> Option<(&Texture<'c>, f32, f32)> {
        if !self.texts.contains_key(&key) {
            self.made += 1;
            let made = self
                .rasterise(&key)
                .inspect_err(|e| log::warn!("text not drawn: {e}"))
                .ok();
            self.texts.insert(key.clone(), Kept { made, used: false });
        }
        let kept = self.texts.get_mut(&key)?;
        kept.used = true;
        let (texture, w, h) = kept.made.as_mut()?;
        texture.set_alpha_mod(alpha_byte(self.opacity));
        Some((texture, *w as f32, *h as f32))
    }

    /// The face of `size` pixels, loaded on first use.
    fn font(&mut self, size: u16, bold: bool) -> Result<&Font<'static>, Error> {
        match self.fonts.entry((size, bold)) {
            std::collections::hash_map::Entry::Occupied(e) => Ok(e.into_mut()),
            std::collections::hash_map::Entry::Vacant(e) => {
                let bytes = if bold { SEMIBOLD } else { REGULAR };
                let stream = IOStream::from_bytes(bytes).map_err(failed)?;
                let font = self
                    .ttf
                    .load_font_from_iostream(stream, f32::from(size))
                    .map_err(failed)?;
                Ok(e.insert(font))
            }
        }
    }

    fn rasterise(&mut self, key: &TextKey) -> Result<(Texture<'c>, u32, u32), Error> {
        let font = self.font(key.size, key.bold)?;
        let (r, g, b) = key.color;
        let ink = SdlColor::RGB(r, g, b);
        let surface = if key.wrap {
            font.render(&key.text)
                .blended_wrapped(ink, key.width as i32)
        } else {
            let line = elide(&key.text.replace('\n', " "), |s| {
                font.size_of(s).is_ok_and(|(w, _)| w <= key.width)
            });
            font.render(&line).blended(ink)
        }
        .map_err(failed)?;
        let texture = self
            .creator
            .create_texture_from_surface(&surface)
            .map_err(failed)?;
        Ok((texture, surface.width(), surface.height()))
    }

    /// The texture of `image`, uploaded on first use; none when it cannot
    /// be one.
    fn picture_texture(&mut self, image: &Image) -> Option<&Texture<'c>> {
        let creator = self.creator;
        let made = &mut self.made;
        let kept = self
            .pictures
            .entry(image.rgba.as_ptr() as usize)
            .or_insert_with(|| {
                *made += 1;
                let texture = upload(creator, image)
                    .inspect_err(|e| log::warn!("picture not drawn: {e}"))
                    .ok();
                Kept {
                    made: Some(Picture {
                        _pixels: image.clone(),
                        texture,
                    }),
                    used: false,
                }
            });
        kept.used = true;
        kept.made.as_ref().and_then(|p| p.texture.as_ref())
    }
}

fn upload<'c>(
    creator: &'c TextureCreator<WindowContext>,
    image: &Image,
) -> Result<Texture<'c>, Error> {
    let bytes = u64::from(image.width) * u64::from(image.height) * 4;
    if bytes == 0 || image.rgba.len() as u64 != bytes {
        return Err(failed("size and pixels of the picture differ"));
    }
    let mut texture = creator
        .create_texture_static(PixelFormat::RGBA32, image.width, image.height)
        .map_err(failed)?;
    texture
        .update(None, &image.rgba, image.width as usize * 4)
        .map_err(failed)?;
    texture.set_blend_mode(BlendMode::Blend);
    Ok(texture)
}

fn fill(canvas: &mut WindowCanvas, r: Rect, p: Paint, k: f32) -> Result<(), Error> {
    canvas.set_draw_color(sdl_color(p));
    canvas
        .fill_rect(FRect::new(r.x * k, r.y * k, r.w * k, r.h * k))
        .map_err(failed)
}

fn sdl_color(p: Paint) -> SdlColor {
    SdlColor::RGBA(p.color.0, p.color.1, p.color.2, alpha_byte(p.alpha))
}

fn alpha_byte(alpha: f32) -> u8 {
    (alpha.clamp(0.0, 1.0) * 255.0).round() as u8
}

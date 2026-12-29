//! The decoded art copies: shrunk to about the size drawn and kept for the
//! last [`CAP`] used. A library has hundreds of games and one Steam hero is
//! tens of megabytes decoded, so neither full size nor keep-all is bounded.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use podstage_sdlui::widgets::{Image, MAX_SIDE};

use crate::games;

/// More than the pictures of one screen: two rows of tiles and the hero.
pub const CAP: usize = 48;
/// The largest a tile's picture is kept, width and height.
pub const TILE: (u32, u32) = (320, 480);
/// The same of the hero.
pub const HERO: (u32, u32) = (1920, 620);

/// None: the file does not read; kept so it is not read every frame.
type Key = (PathBuf, (u32, u32));

#[derive(Default)]
pub struct ArtCache {
    kept: HashMap<Key, (Option<Image>, u64)>,
    uses: u64,
}

impl ArtCache {
    pub fn len(&self) -> usize {
        self.kept.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    /// The art copy `rel` of `home`, within `max`.
    pub fn get(&mut self, home: &Path, rel: &Path, max: (u32, u32)) -> Option<Image> {
        self.uses += 1;
        let key = (rel.to_path_buf(), max);
        if let Some((image, used)) = self.kept.get_mut(&key) {
            *used = self.uses;
            return image.clone();
        }
        if self.kept.len() >= CAP {
            let oldest = self.kept.iter().min_by_key(|(_, (_, used))| *used);
            if let Some(oldest) = oldest.map(|(k, _)| k.clone()) {
                self.kept.remove(&oldest);
            }
        }
        let image = games::art_bytes(home, rel).and_then(|b| decode(&b, max));
        self.kept.insert(key, (image.clone(), self.uses));
        image
    }
}

/// A PNG or JPEG as RGBA within `max`, None when it does not read or a
/// side passes [`MAX_SIDE`].
pub fn decode(bytes: &[u8], max: (u32, u32)) -> Option<Image> {
    let image = if bytes.starts_with(&[0x89, b'P']) {
        Image::from_png(bytes).ok()?
    } else {
        jpeg(bytes)?
    };
    shrink(image, max)
}

fn jpeg(bytes: &[u8]) -> Option<Image> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    let side = MAX_SIDE as usize;
    let options = DecoderOptions::default()
        .set_max_width(side)
        .set_max_height(side)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let rgba = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    // A colour space the decoder does not turn into RGBA.
    if rgba.len() != width.checked_mul(height)?.checked_mul(4)? {
        return None;
    }
    Some(Image {
        width: u32::try_from(width).ok()?,
        height: u32::try_from(height).ok()?,
        rgba: rgba.into(),
    })
}

/// Box average by the smallest whole factor that fits `image` into `max`.
/// None for pixels short of the size: the average would index past them,
/// and the art copies lie in the game-writable HOME.
fn shrink(image: Image, max: (u32, u32)) -> Option<Image> {
    let pixels = (image.width as usize).checked_mul(image.height as usize)?;
    if image.rgba.len() != pixels.checked_mul(4)? {
        return None;
    }
    let by = image
        .width
        .div_ceil(max.0)
        .max(image.height.div_ceil(max.1));
    if by <= 1 {
        return Some(image);
    }
    let (w, h) = (image.width as usize, image.height as usize);
    let by = by as usize;
    let (nw, nh) = ((w / by).max(1), (h / by).max(1));
    let mut rgba = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u64; 4];
            let mut n = 0u64;
            for row in (y * by)..((y + 1) * by).min(h) {
                for col in (x * by)..((x + 1) * by).min(w) {
                    let at = (row * w + col) * 4;
                    for (s, v) in sum.iter_mut().zip(&image.rgba[at..at + 4]) {
                        *s += u64::from(*v);
                    }
                    n += 1;
                }
            }
            rgba.extend(sum.map(|s| (s / n.max(1)) as u8));
        }
    }
    Some(Image {
        width: nw as u32,
        height: nh as u32,
        rgba: rgba.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_picture_short_of_its_size_is_no_picture() {
        podstage_testkit::covers!("F-LCH-02");
        let image = |len: usize| Image {
            width: 8,
            height: 8,
            rgba: vec![0; len].into(),
        };
        assert!(shrink(image(8 * 8 * 4 - 1), (4, 4)).is_none());
        assert!(shrink(image(8 * 8 * 4), (4, 4)).is_some());
    }
}

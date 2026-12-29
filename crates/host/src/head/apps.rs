//! The app list as `apps.set` last sent it, and the tile Moonlight shows
//! for an app: the sandbox name on a colour of its app id.

use std::collections::HashSet;
use std::io::Cursor;
use std::sync::{PoisonError, RwLock};

use image::{ImageFormat, Rgb, RgbImage};
use podstage_proto::host::HeadApp;
use tokio::sync::Notify;

/// The box art size Moonlight lays its grid out for.
const TILE_WIDTH: u32 = 600;
const TILE_HEIGHT: u32 = 801;
/// Room left and right of the text, in pixels.
const MARGIN: u32 = 40;
/// Characters a tile shows of a title; the rest is cut.
const TILE_CHARS: usize = 48;

#[derive(Default)]
pub struct Apps {
    apps: RwLock<Vec<HeadApp>>,
    /// Wakes every waiter after each [`Apps::set`].
    changed: Notify,
}

impl Apps {
    /// Replaces the whole list; refuses one that names an app id twice and
    /// keeps the old list then.
    pub fn set(&self, apps: Vec<HeadApp>) -> Result<(), String> {
        let mut seen = HashSet::new();
        if let Some(twice) = apps.iter().find(|a| !seen.insert(a.app_id)) {
            return Err(format!("app id {} is listed twice", twice.app_id));
        }
        *self.apps.write().unwrap_or_else(PoisonError::into_inner) = apps;
        self.changed.notify_waiters();
        Ok(())
    }

    /// Wakes its waiters at the next [`Apps::set`]; a waiter enables its
    /// `notified()` before it reads the list, or it misses a set in between.
    pub fn changed(&self) -> &Notify {
        &self.changed
    }

    pub fn all(&self) -> Vec<HeadApp> {
        self.apps
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The app `device` (a `cert_sha256`) streams now.
    pub fn streamed_by(&self, device: &str) -> Option<i32> {
        self.apps
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|a| a.streaming.as_deref() == Some(device))
            .map(|a| a.app_id)
    }

    pub fn title(&self, app_id: i32) -> Option<String> {
        self.apps
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|a| a.app_id == app_id)
            .map(|a| a.title.clone())
    }
}

/// The tile of an app: its title in capitals, white on a colour of its id,
/// as PNG. None only if the encoder fails.
pub fn tile(app_id: i32, title: &str) -> Option<Vec<u8>> {
    let mut image = RgbImage::from_pixel(TILE_WIDTH, TILE_HEIGHT, background(app_id));
    let text: Vec<char> = title
        .chars()
        .take(TILE_CHARS)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let (lines, scale) = layout(&text);
    let line_height = (GLYPH_HEIGHT + 3) * scale;
    let block = line_height * lines.len() as u32;
    let mut y = TILE_HEIGHT.saturating_sub(block) / 2;
    for line in lines {
        let width = line.len() as u32 * (GLYPH_WIDTH + 1) * scale;
        let mut x = TILE_WIDTH.saturating_sub(width) / 2;
        for c in line {
            draw_glyph(&mut image, glyph(*c), x, y, scale);
            x += (GLYPH_WIDTH + 1) * scale;
        }
        y += line_height;
    }
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

/// The lines and scale of the text: one line at the largest scale that
/// holds it, else wrapped at the largest scale whose lines fit the tile.
fn layout(text: &[char]) -> (Vec<&[char]>, u32) {
    let per_line = |scale: u32| ((TILE_WIDTH - 2 * MARGIN) / ((GLYPH_WIDTH + 1) * scale)) as usize;
    if let Some(scale) = (6..=12).rev().find(|s| text.len() <= per_line(*s)) {
        return (vec![text], scale);
    }
    for scale in (3..=12).rev() {
        let lines: Vec<&[char]> = text.chunks(per_line(scale).max(1)).collect();
        if lines.len() as u32 * (GLYPH_HEIGHT + 3) * scale <= TILE_HEIGHT - 2 * MARGIN {
            return (lines, scale);
        }
    }
    (text.chunks(per_line(3).max(1)).collect(), 3)
}

/// A dark, saturated colour that differs between neighbouring app ids.
fn background(app_id: i32) -> Rgb<u8> {
    let hue = (app_id.unsigned_abs().wrapping_mul(2_654_435_761) >> 16) % 360;
    let (r, g, b) = hue_to_rgb(hue);
    Rgb([r, g, b])
}

/// Hue (degrees) at saturation 0.6, value 0.45.
fn hue_to_rgb(hue: u32) -> (u8, u8, u8) {
    let (value, low) = (115u32, 46u32);
    let rise = |t: u32| low + (value - low) * t / 60;
    let (r, g, b) = match hue / 60 {
        0 => (value, rise(hue % 60), low),
        1 => (rise(60 - hue % 60), value, low),
        2 => (low, value, rise(hue % 60)),
        3 => (low, rise(60 - hue % 60), value),
        4 => (rise(hue % 60), low, value),
        _ => (value, low, rise(60 - hue % 60)),
    };
    (r as u8, g as u8, b as u8)
}

fn draw_glyph(image: &mut RgbImage, rows: [u8; 7], x: u32, y: u32, scale: u32) {
    let white = Rgb([255, 255, 255]);
    for (row, bits) in rows.iter().enumerate() {
        for col in 0..GLYPH_WIDTH {
            if bits & (1 << (GLYPH_WIDTH - 1 - col)) == 0 {
                continue;
            }
            let (px, py) = (x + col * scale, y + row as u32 * scale);
            for dy in 0..scale {
                for dx in 0..scale {
                    if px + dx < TILE_WIDTH && py + dy < TILE_HEIGHT {
                        image.put_pixel(px + dx, py + dy, white);
                    }
                }
            }
        }
    }
}

const GLYPH_WIDTH: u32 = 5;
const GLYPH_HEIGHT: u32 = 7;

/// A 5x7 glyph, one row per byte, the leftmost pixel in bit 4. Characters
/// outside the font draw as a box.
fn glyph(c: char) -> [u8; 7] {
    match c {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ' ' => [0x00; 7],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_title_wraps_and_stays_inside_the_tile() {
        podstage_testkit::covers!("F-HST-04");
        let short: Vec<char> = "STREAM-A".chars().collect();
        let (lines, scale) = layout(&short);
        assert_eq!(lines.len(), 1);
        assert!(scale >= 8, "{scale}");
        let long: Vec<char> = "X".repeat(TILE_CHARS).chars().collect();
        let (lines, scale) = layout(&long);
        for line in &lines {
            assert!(line.len() as u32 * (GLYPH_WIDTH + 1) * scale <= TILE_WIDTH - 2 * MARGIN);
        }
        assert!(lines.len() as u32 * (GLYPH_HEIGHT + 3) * scale <= TILE_HEIGHT);
    }

    #[test]
    fn neighbouring_app_ids_get_other_colours() {
        podstage_testkit::covers!("F-HST-04");
        assert_ne!(background(1001), background(1002));
        assert!(tile(1001, "stream-a").is_some());
    }
}

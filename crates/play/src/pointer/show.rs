//! SDL's pointer with the look of the session's cursor.

use podstage_sdlui::sdl3::mouse::{Cursor, MouseUtil, SystemCursor};
use podstage_sdlui::sdl3::pixels::PixelFormat;
use podstage_sdlui::sdl3::surface::Surface;

use super::Shows;

/// What a look needs to be set again for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Set {
    Arrow,
    Nothing,
    /// The image, and the bits of its scale.
    Image(u32, u32),
}

/// The pointer as it was set last. SDL's own arrow until then.
pub struct Shown {
    set: Set,
    /// SDL reads it while it shows.
    cursor: Option<Cursor>,
}

impl Default for Shown {
    fn default() -> Shown {
        Shown {
            set: Set::Arrow,
            cursor: None,
        }
    }
}

impl Shown {
    /// Shows `what`; `scale`: the length of a pixel of the stream in the
    /// window. A look that fails is not tried again.
    pub fn show(&mut self, mouse: &MouseUtil, what: &Shows, scale: f32) -> Result<(), String> {
        let set = match what {
            Shows::Arrow => Set::Arrow,
            Shows::Nothing => Set::Nothing,
            Shows::Image(image) => Set::Image(image.id, scale.to_bits()),
        };
        if set == self.set {
            return Ok(());
        }
        self.set = set;
        mouse.show_cursor(set != Set::Nothing);
        let cursor = match what {
            Shows::Nothing => return Ok(()),
            Shows::Arrow => Cursor::from_system(SystemCursor::Arrow),
            Shows::Image(image) => {
                let mut s = image.scaled(scale);
                let (w, h) = s.size;
                Surface::from_data(&mut s.rgba, w, h, w * 4, PixelFormat::RGBA32).and_then(
                    |surface| Cursor::from_surface(surface, s.hot.0 as i32, s.hot.1 as i32),
                )
            }
        }
        .map_err(|e| e.to_string())?;
        cursor.set();
        self.cursor = Some(cursor);
        Ok(())
    }
}

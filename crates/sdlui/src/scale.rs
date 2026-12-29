//! One layout for every screen size.

/// Height of the logical window: the Deck's 1280x800.
pub const BASE_HEIGHT: f32 = 800.0;

/// Pixels per logical unit of a window `height` pixels high.
pub fn scale(height: u32) -> f32 {
    height as f32 / BASE_HEIGHT
}

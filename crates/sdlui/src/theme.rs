//! The console look: colours, type, shape, spacing and motion of every
//! screen. Sizes are logical units at the 1280x800 reference; [`scale`]
//! makes them pixels. Dark only.
//!
//! [`scale`]: crate::scale

/// The palette of `design/tokens.toml`, its `console-*` keys.
pub mod color {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Color(pub u8, pub u8, pub u8);

    impl PartialEq<Color> for (u8, u8, u8) {
        fn eq(&self, c: &Color) -> bool {
            *self == (c.0, c.1, c.2)
        }
    }

    /// A colour and how much of it covers what lies below, 0 to 1.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Paint {
        pub color: Color,
        pub alpha: f32,
    }

    impl From<Color> for Paint {
        fn from(color: Color) -> Paint {
            Paint { color, alpha: 1.0 }
        }
    }

    impl Color {
        pub const fn alpha(self, alpha: f32) -> Paint {
            Paint { color: self, alpha }
        }

        /// `t` of the way to `other`.
        pub fn mix(self, other: Color, t: f32) -> Color {
            let t = t.clamp(0.0, 1.0);
            let one =
                |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
            Color(
                one(self.0, other.0),
                one(self.1, other.1),
                one(self.2, other.2),
            )
        }
    }

    pub const BACKGROUND: Color = Color(0x0e, 0x10, 0x14);
    pub const SURFACE: Color = Color(0x17, 0x1a, 0x20);
    pub const RAISED: Color = Color(0x1f, 0x23, 0x2b);
    pub const STROKE: Color = Color(0x2a, 0x2f, 0x38);
    pub const TEXT: Color = Color(0xf1, 0xf3, 0xf6);
    pub const SECONDARY: Color = Color(0xa3, 0xab, 0xb8);
    pub const FAINT: Color = Color(0x5d, 0x65, 0x73);
    pub const ACCENT: Color = Color(0x4c, 0x8d, 0xff);
    pub const SUCCESS: Color = Color(0x3f, 0xb9, 0x50);
    pub const WARNING: Color = Color(0xd2, 0x99, 0x22);
    pub const DANGER: Color = Color(0xf0, 0x5d, 0x6c);
    /// Under [`super::SCRIM_ALPHA`] over a picture.
    pub const SCRIM: Color = Color(0x08, 0x0a, 0x0e);
    /// The text of a primary button.
    pub const WHITE: Color = Color(0xff, 0xff, 0xff);

    /// Each constant with its name in `design/tokens.toml`.
    pub const NAMED: [(&str, Color); 13] = [
        ("console-background", BACKGROUND),
        ("console-surface", SURFACE),
        ("console-raised", RAISED),
        ("console-stroke", STROKE),
        ("console-text", TEXT),
        ("console-text-secondary", SECONDARY),
        ("console-text-faint", FAINT),
        ("console-accent", ACCENT),
        ("console-success", SUCCESS),
        ("console-warning", WARNING),
        ("console-danger", DANGER),
        ("console-scrim", SCRIM),
        ("console-white", WHITE),
    ];
}

/// Type sizes; display and title are set SemiBold.
pub const DISPLAY: f32 = 40.0;
pub const TITLE: f32 = 28.0;
pub const BODY: f32 = 22.0;
pub const CAPTION: f32 = 17.0;

/// Tiles, cards and panels.
pub const RADIUS: f32 = 12.0;
pub const BUTTON_RADIUS: f32 = 10.0;

/// The spacing steps.
pub const S4: f32 = 4.0;
pub const S8: f32 = 8.0;
pub const S12: f32 = 12.0;
pub const S16: f32 = 16.0;
pub const S24: f32 = 24.0;
pub const S32: f32 = 32.0;
pub const S48: f32 = 48.0;

/// Screen margin left and right, and at the top.
pub const SIDE: f32 = S48;
pub const TOP: f32 = S32;

/// Smallest target, and the height of buttons and rows.
pub const ROW: f32 = 64.0;
/// Between rows, buttons and tiles of a list.
pub const GAP: f32 = S12;
/// The hint bar at the foot of a screen.
pub const HINT_BAR: f32 = 52.0;

pub const SCRIM_ALPHA: f32 = 0.72;
pub const PANEL_ALPHA: f32 = 0.94;
/// A panel's inner margin.
pub const PANEL_PAD: f32 = S24;

/// The focus ring: its width and its distance from the widget.
pub const RING: f32 = 3.0;
pub const RING_GAP: f32 = 3.0;
/// The focused tile's picture grows by this.
pub const FOCUS_SCALE: f32 = 1.04;
pub const FOCUS_MS: u64 = 120;
pub const FADE_MS: u64 = 150;

/// `t` from 0 to 1 eased out: fast at first, settling at the end.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

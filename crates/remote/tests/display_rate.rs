//! The display's own mode: its exact rate, what SDL names of it and when the
//! client asks the host for it, and its size in pixels.

use podstage_proto::api::StreamMode;
use podstage_remote::stream::{Field, Shift, StreamSettings};
use podstage_testkit::covers;

const DEVICE: StreamMode = StreamMode {
    width: 1280,
    height: 800,
    fps: 60,
};

#[test]
fn test_the_display_rate_is_taken_from_sdls_fraction() {
    covers!("F-RMT-07");
    let rate = podstage_remote::stream::display_rate;
    assert_eq!(rate(60_000, 1001, 59.94), (60, Some(59_940)));
    assert_eq!(rate(120_000, 1001, 119.88), (120, Some(119_880)));
    assert_eq!(rate(24_000, 1001, 23.98), (24, Some(23_976)));
    assert_eq!(rate(60, 1, 60.0), (60, None));
    assert_eq!(rate(144_000, 1000, 144.0), (144, None));
    // No fraction: SDL's rounded value.
    assert_eq!(rate(0, 0, 59.94), (60, Some(59_940)));
    // No rate, or nonsense: the caller's default.
    for (n, d, r) in [
        (0, 0, 0.0),
        (-60, 1, -60.0),
        (1, 0, f32::NAN),
        (2_000, 1, 2000.0),
        (1, 2, 0.5),
    ] {
        assert_eq!(rate(n, d, r), (0, None), "{n}/{d} {r}");
    }
}

/// On a scaled Wayland desktop SDL names a size in points: asked as it is, the
/// stream would be drawn larger than it was encoded.
#[test]
fn test_the_display_size_is_in_pixels() {
    covers!("F-RMT-07");
    let pixels = podstage_remote::stream::display_pixels;
    let size = |w, h, density| (pixels(w, density), pixels(h, density));
    let k4 = (Some(3840), Some(2160));
    assert_eq!(size(3840, 2160, 1.0), k4);
    assert_eq!(size(2560, 1440, 1.5), k4);
    assert_eq!(size(1920, 1080, 2.0), k4);
    // The points are rounded, 2194.3 x 1234.3 and 2258.8 x 1270.6 here.
    assert_eq!(size(2194, 1234, 1.75), k4);
    assert_eq!(size(2259, 1271, 1.7), k4);
    assert_eq!(size(1280, 800, 1.0), (Some(1280), Some(800)));
    // No density, or nonsense: the size as it is.
    assert_eq!(size(1366, 768, 0.0), (Some(1366), Some(768)));
    assert_eq!(size(1366, 768, f32::NAN), (Some(1366), Some(768)));
    assert_eq!(pixels(-1, 1.0), None);
}

#[test]
fn test_the_exact_rate_goes_with_the_automatic_frame_rate_alone() {
    covers!("F-RMT-07");
    let mut settings = StreamSettings::default();
    assert_eq!(settings.fps_millihz(Some(59_940)), Some(59_940));
    assert_eq!(settings.fps_millihz(None), None);
    settings.shift(Field::FrameRate, Shift::On, &DEVICE, &[]);
    assert!(settings.fps.fps().is_some(), "a chosen rate");
    assert_eq!(settings.fps_millihz(Some(59_940)), None);
}

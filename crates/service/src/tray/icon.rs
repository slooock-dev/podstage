//! The pixels of the item: the monochrome mark for a panel without the
//! themed name, and the state badge, drawn as a filled dot (running) or a
//! ring (attention). The shapes are those of
//! `packaging/podstage-symbolic.svg`.

use ksni::Icon;

use super::model::IconState;

/// The sizes a host picks from.
pub const SIZES: [i32; 6] = [16, 22, 24, 32, 48, 64];

/// One mid-tone grey: a tray host takes no palette from the service, and
/// this reads on a light panel as on a dark one.
const RGB: [u8; 3] = [0x8C, 0x8C, 0x8C];

/// Samples per pixel edge; the coverage gives the alpha.
const SAMPLES: i32 = 4;

/// The badge in the unit square of the mark: centre and radius.
const BADGE: (f32, f32, f32) = (0.76, 0.76, 0.23);

/// The margin the mark keeps off the badge, so it reads at 16 px.
const GAP: f32 = 0.08;

/// The inner radius of the attention ring, of the outer.
const HOLE: f32 = 0.52;

fn disc(x: f32, y: f32, c: (f32, f32), r: f32) -> bool {
    (x - c.0).powi(2) + (y - c.1).powi(2) <= r * r
}

/// `(x, y)`, the badge's own coordinates with its radius as 1, lies on it.
fn badge(x: f32, y: f32, state: IconState) -> bool {
    let d = x.hypot(y);
    match state {
        IconState::Idle => false,
        IconState::Running => d <= 1.0,
        IconState::Attention => (HOLE..=1.0).contains(&d),
    }
}

/// Lamp, light cone with the play triangle cut out, stage floor, in the
/// coordinates of the SVG (256 square).
fn mark(x: f32, y: f32) -> bool {
    let lamp = disc(x, y, (128.0, 38.0), 20.0);
    let cone = (70.0..=176.0).contains(&y) && (x - 128.0).abs() <= (y - 70.0) * 68.0 / 106.0;
    let play = (116.0..=152.0).contains(&x) && (y - 134.0).abs() <= (152.0 - x) * 22.0 / 36.0;
    let floor = ((x - 128.0) / 104.0).powi(2) + ((y - 214.0) / 22.0).powi(2) <= 1.0;
    lamp || (cone && !play) || floor
}

/// ARGB32 in network byte order, as `IconPixmap` wants it: the coverage of
/// `inside` over the unit square.
fn draw(size: i32, inside: impl Fn(f32, f32) -> bool) -> Icon {
    let n = usize::try_from(size).unwrap_or(0);
    let mut data = Vec::with_capacity(n * n * 4);
    for py in 0..size {
        for px in 0..size {
            let mut hit = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    hit += i32::from(inside(x, y));
                }
            }
            let alpha = u8::try_from(hit * 255 / (SAMPLES * SAMPLES)).unwrap_or(u8::MAX);
            data.extend_from_slice(&[alpha, RGB[0], RGB[1], RGB[2]]);
        }
    }
    Icon {
        width: size,
        height: size,
        data,
    }
}

/// The mark at every size, the state's badge baked into the bottom right
/// for a host that shows no overlay.
pub fn pixmaps(state: IconState) -> Vec<Icon> {
    let (cx, cy, r) = BADGE;
    SIZES
        .iter()
        .map(|&size| {
            draw(size, |x, y| {
                if state != IconState::Idle && disc(x, y, (cx, cy), r + GAP) {
                    return badge((x - cx) / r, (y - cy) / r, state);
                }
                mark(x * 256.0, y * 256.0)
            })
        })
        .collect()
}

/// The badge alone, filling its square: a host draws an overlay into the
/// bottom right quarter of the icon. None while idle.
pub fn overlay(state: IconState) -> Vec<Icon> {
    if state == IconState::Idle {
        return Vec::new();
    }
    SIZES
        .iter()
        .map(|&size| draw(size, |x, y| badge(x * 2.0 - 1.0, y * 2.0 - 1.0, state)))
        .collect()
}

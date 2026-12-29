//! Triangle meshes of the shapes the painter fills: rounded rectangles,
//! rings around them, arcs and triangles. Plain geometry in pixels, no SDL.
//!
//! Every edge carries a band one pixel wide whose coverage falls from 1 to
//! 0: SDL's geometry call draws no smooth edges itself, without the band a
//! curve shows steps.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::focus::Rect;

/// The width of the band of falling coverage along an edge.
pub const FEATHER: f32 = 1.0;
/// The longest straight piece of a curve, in pixels.
const SEGMENT: f32 = 3.0;

/// A point of a mesh: where, and how much of the paint covers it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vert {
    pub x: f32,
    pub y: f32,
    pub cover: f32,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Mesh {
    pub verts: Vec<Vert>,
    pub tris: Vec<[u32; 3]>,
}

/// A point on a path and its outward unit normal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub x: f32,
    pub y: f32,
    pub nx: f32,
    pub ny: f32,
}

/// The radius `r` takes on a `w` x `h` box: at most half the shorter side.
pub fn clamp_radius(w: f32, h: f32, r: f32) -> f32 {
    r.clamp(0.0, w.min(h).max(0.0) / 2.0)
}

/// Pieces of a quarter circle of radius `r`, each at most [`SEGMENT`] long.
fn steps(r: f32) -> usize {
    ((r * FRAC_PI_2 / SEGMENT).ceil() as usize).clamp(1, 24)
}

/// The outline of `rect` with corners of `radius`, clockwise on screen from
/// the left end of the top left corner, each point with its normal. A corner is a
/// quarter circle whose points share its centre; a radius of 0 still gives
/// each corner its normals, so a band around it rounds it by its width.
pub fn outline(rect: Rect, radius: f32) -> Vec<Edge> {
    let r = clamp_radius(rect.w, rect.h, radius);
    let n = steps(r.max(1.0));
    let corners = [
        (rect.x + r, rect.y + r, PI),
        (rect.x + rect.w - r, rect.y + r, PI + FRAC_PI_2),
        (rect.x + rect.w - r, rect.y + rect.h - r, 0.0),
        (rect.x + r, rect.y + rect.h - r, FRAC_PI_2),
    ];
    let mut out = Vec::with_capacity(4 * (n + 1));
    for (cx, cy, start) in corners {
        for i in 0..=n {
            let a = start + FRAC_PI_2 * i as f32 / n as f32;
            let (s, c) = a.sin_cos();
            out.push(Edge {
                x: cx + r * c,
                y: cy + r * s,
                nx: c,
                ny: s,
            });
        }
    }
    out
}

/// Rings of vertices at `offsets` along `path` (each an offset along the
/// normal and its coverage), joined to bands. `closed` joins the last point
/// to the first.
fn bands(mesh: &mut Mesh, path: &[Edge], closed: bool, offsets: &[(f32, f32)]) {
    let first = mesh.verts.len() as u32;
    let len = path.len() as u32;
    for &(d, cover) in offsets {
        mesh.verts.extend(path.iter().map(|e| Vert {
            x: e.x + e.nx * d,
            y: e.y + e.ny * d,
            cover,
        }));
    }
    let pieces = if closed { len } else { len.saturating_sub(1) };
    for ring in 0..offsets.len().saturating_sub(1) as u32 {
        let (a, b) = (first + ring * len, first + (ring + 1) * len);
        for i in 0..pieces {
            let j = (i + 1) % len;
            mesh.tris.push([a + i, b + i, b + j]);
            mesh.tris.push([a + i, b + j, a + j]);
        }
    }
}

/// `rect` with rounded corners, filled.
pub fn round_rect(rect: Rect, radius: f32) -> Mesh {
    let mut mesh = Mesh::default();
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return mesh;
    }
    let path = outline(rect, radius);
    mesh.verts.push(Vert {
        x: rect.x + rect.w / 2.0,
        y: rect.y + rect.h / 2.0,
        cover: 1.0,
    });
    let half = FEATHER / 2.0;
    bands(&mut mesh, &path, true, &[(-half, 1.0), (half, 0.0)]);
    let len = path.len() as u32;
    for i in 0..len {
        mesh.tris.push([0, 1 + i, 1 + (i + 1) % len]);
    }
    mesh
}

/// A ring `width` wide around `rect`, `gap` away from its edge, following
/// its corners of `radius`.
pub fn ring(rect: Rect, radius: f32, gap: f32, width: f32) -> Mesh {
    let mut mesh = Mesh::default();
    if rect.w <= 0.0 || rect.h <= 0.0 || width <= 0.0 {
        return mesh;
    }
    let path = outline(rect, radius);
    let half = FEATHER / 2.0;
    let (inner, outer) = (gap, gap + width);
    let offsets = [
        (inner - half, 0.0),
        (inner + half, 1.0),
        (outer - half, 1.0),
        (outer + half, 0.0),
    ];
    bands(&mut mesh, &path, true, &offsets);
    mesh
}

/// A stroke `width` wide along the circle of `radius` around `(cx, cy)`,
/// from the angle `from` (0 is right, growing clockwise on screen) over
/// `sweep` radians.
pub fn arc(cx: f32, cy: f32, radius: f32, width: f32, from: f32, sweep: f32) -> Mesh {
    let mut mesh = Mesh::default();
    let sweep = sweep.clamp(-TAU, TAU);
    if radius <= 0.0 || width <= 0.0 || sweep == 0.0 {
        return mesh;
    }
    let n = ((radius * sweep.abs() / SEGMENT).ceil() as usize).clamp(2, 96);
    let path: Vec<Edge> = (0..=n)
        .map(|i| {
            let (s, c) = (from + sweep * i as f32 / n as f32).sin_cos();
            Edge {
                x: cx + radius * c,
                y: cy + radius * s,
                nx: c,
                ny: s,
            }
        })
        .collect();
    let (half, w) = (FEATHER / 2.0, width / 2.0);
    let offsets = [
        (-w - half, 0.0),
        (-w + half, 1.0),
        (w - half, 1.0),
        (w + half, 0.0),
    ];
    bands(&mut mesh, &path, false, &offsets);
    mesh
}

/// The triangle of `points`, in either winding.
pub fn triangle(points: [(f32, f32); 3]) -> Mesh {
    let [a, b, c] = points;
    let turn = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    if turn.abs() < f32::EPSILON {
        return Mesh::default();
    }
    // Clockwise on screen, as `outline`.
    let points = if turn > 0.0 { [a, b, c] } else { [a, c, b] };
    let (mx, my) = ((a.0 + b.0 + c.0) / 3.0, (a.1 + b.1 + c.1) / 3.0);
    let path: Vec<Edge> = points
        .iter()
        .map(|&(x, y)| {
            let (dx, dy) = (x - mx, y - my);
            let len = dx.hypot(dy).max(f32::EPSILON);
            Edge {
                x,
                y,
                nx: dx / len,
                ny: dy / len,
            }
        })
        .collect();
    let mut mesh = Mesh::default();
    mesh.verts.push(Vert {
        x: mx,
        y: my,
        cover: 1.0,
    });
    let half = FEATHER / 2.0;
    bands(&mut mesh, &path, true, &[(-half, 1.0), (half, 0.0)]);
    mesh.tris.extend([[0, 1, 2], [0, 2, 3], [0, 3, 1]]);
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn test_outline_corners_lie_on_their_circles() {
        let rect = Rect::new(10.0, 20.0, 200.0, 100.0);
        let path = outline(rect, 12.0);
        let n = steps(12.0);
        assert_eq!(path.len(), 4 * (n + 1));
        let centres = [(22.0, 32.0), (198.0, 32.0), (198.0, 108.0), (22.0, 108.0)];
        for (corner, (cx, cy)) in path.chunks(n + 1).zip(centres) {
            for e in corner {
                assert!(near((e.x - cx).hypot(e.y - cy), 12.0), "{e:?}");
                assert!(near(e.nx.hypot(e.ny), 1.0), "{e:?}");
                // The normal points away from the centre.
                assert!(near(e.x - cx, 12.0 * e.nx) && near(e.y - cy, 12.0 * e.ny));
            }
        }
        // The straight sides join the corners' ends.
        assert!(near(path[0].x, 10.0) && near(path[0].y, 32.0));
        assert!(near(path[n].x, 22.0) && near(path[n].y, 20.0));
        for e in &path {
            assert!(rect.inset(-1e-3).contains(e.x, e.y) || near(e.x, 210.0) || near(e.y, 120.0));
        }
    }

    #[test]
    fn test_radius_is_at_most_half_the_shorter_side() {
        assert_eq!(clamp_radius(100.0, 30.0, 40.0), 15.0);
        assert_eq!(clamp_radius(100.0, 30.0, -1.0), 0.0);
        // A circle: every point is as far from the centre.
        let path = outline(Rect::new(0.0, 0.0, 30.0, 30.0), 99.0);
        assert!(
            path.iter()
                .all(|e| near((e.x - 15.0).hypot(e.y - 15.0), 15.0))
        );
    }

    #[test]
    fn test_a_filled_rect_is_opaque_inside_and_feathered_outside() {
        let rect = Rect::new(0.0, 0.0, 100.0, 40.0);
        let mesh = round_rect(rect, 10.0);
        let edge = outline(rect, 10.0).len();
        assert_eq!(mesh.verts.len(), 1 + 2 * edge);
        // A fan of the inner ring, two triangles per piece of the band.
        assert_eq!(mesh.tris.len(), edge + 2 * edge);
        let inside = rect.inset(-FEATHER / 2.0 - 1e-3);
        assert!(mesh.verts.iter().all(|v| inside.contains(v.x, v.y)));
        let opaque = mesh.verts.iter().filter(|v| v.cover == 1.0).count();
        assert_eq!(opaque, 1 + edge);
        let n = mesh.verts.len() as u32;
        assert!(mesh.tris.iter().flatten().all(|&i| i < n));
        assert!(
            round_rect(Rect::new(0.0, 0.0, 0.0, 10.0), 4.0)
                .verts
                .is_empty()
        );
    }

    /// How far `(x, y)` is outside the rounded rectangle.
    fn outside(rect: Rect, r: f32, x: f32, y: f32) -> f32 {
        let inner = rect.inset(r);
        let dx = (inner.x - x).max(x - inner.x - inner.w).max(0.0);
        let dy = (inner.y - y).max(y - inner.y - inner.h).max(0.0);
        dx.hypot(dy) - r
    }

    #[test]
    fn test_a_ring_keeps_its_gap_and_width() {
        let rect = Rect::new(50.0, 50.0, 100.0, 100.0);
        let mesh = ring(rect, 12.0, 3.0, 3.0);
        let edge = outline(rect, 12.0).len();
        assert_eq!(mesh.verts.len(), 4 * edge);
        assert_eq!(mesh.tris.len(), 3 * 2 * edge);
        // Each ring of points follows the corners at its distance: the gap
        // and the gap plus the width, each give or take half the feather.
        let half = FEATHER / 2.0;
        let rings = [
            (3.0 - half, 0.0),
            (3.0 + half, 1.0),
            (6.0 - half, 1.0),
            (6.0 + half, 0.0),
        ];
        for (points, (d, cover)) in mesh.verts.chunks(edge).zip(rings) {
            for v in points {
                assert!(near(outside(rect, 12.0, v.x, v.y), d), "{v:?} not at {d}");
                assert_eq!(v.cover, cover);
            }
        }
    }

    #[test]
    fn test_an_arc_spans_its_sweep() {
        let mesh = arc(0.0, 0.0, 20.0, 4.0, -FRAC_PI_2, PI);
        assert!(!mesh.verts.is_empty());
        // Opaque points sit within half the width of the circle.
        for v in mesh.verts.iter().filter(|v| v.cover == 1.0) {
            let r = v.x.hypot(v.y);
            assert!((18.0..=22.0).contains(&r), "{v:?}");
            // Half a turn from the top, clockwise: the right half.
            assert!(v.x >= -1e-3, "{v:?}");
        }
        assert!(arc(0.0, 0.0, 20.0, 4.0, 0.0, 0.0).verts.is_empty());
    }

    #[test]
    fn test_a_triangle_in_either_winding() {
        let a = triangle([(0.0, 0.0), (10.0, 0.0), (5.0, 8.0)]);
        let b = triangle([(0.0, 0.0), (5.0, 8.0), (10.0, 0.0)]);
        assert_eq!(a.verts.len(), 7);
        assert_eq!(a.tris.len(), 3 + 6);
        assert_eq!(a.verts[0], b.verts[0]);
        assert!(
            triangle([(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)])
                .verts
                .is_empty()
        );
    }
}

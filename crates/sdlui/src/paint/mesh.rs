//! Shapes and rounded pictures through SDL's geometry call: the meshes of
//! [`shape`](crate::shape), coloured per vertex, textured for a picture.

use sdl3::pixels::FColor;
use sdl3::render::{FPoint, FRect, Texture, Vertex, WindowCanvas};

use super::{Cache, fill};
use crate::focus::Rect;
use crate::shape::{self, Mesh};
use crate::theme::color::{self, Color, Paint};
use crate::ui::{Error, failed};
use crate::widgets::{Fill, Image, Shape, cover};

fn channel(v: u8) -> f32 {
    f32::from(v) / 255.0
}

/// The colour of `fill` at `(x, y)` of the box `b`, all in pixels.
fn color_at(fill: Fill, b: Rect, x: f32, y: f32) -> (Color, f32) {
    match fill {
        Fill::Solid(p) => (p.color, p.alpha),
        Fill::Gradient(from, to) => {
            let tx = if b.w > 0.0 { (x - b.x) / b.w } else { 0.0 };
            let ty = if b.h > 0.0 { (y - b.y) / b.h } else { 0.0 };
            (from.mix(to, (tx + ty) / 2.0), 1.0)
        }
    }
}

fn scaled(r: Rect, k: f32) -> Rect {
    Rect::new(r.x * k, r.y * k, r.w * k, r.h * k)
}

/// The mesh of `shape` in pixels and the box a gradient spans.
fn mesh_of(shape: &Shape, k: f32) -> (Mesh, Rect) {
    match *shape {
        Shape::Round(r, radius) => {
            let r = scaled(r, k);
            (shape::round_rect(r, radius * k), r)
        }
        Shape::Ring {
            rect,
            radius,
            gap,
            width,
        } => {
            let r = scaled(rect, k);
            (shape::ring(r, radius * k, gap * k, width * k), r)
        }
        Shape::Arc {
            cx,
            cy,
            radius,
            width,
            from,
            sweep,
        } => {
            let mesh = shape::arc(cx * k, cy * k, radius * k, width * k, from, sweep);
            let r = radius * k;
            (mesh, Rect::new(cx * k - r, cy * k - r, 2.0 * r, 2.0 * r))
        }
        Shape::Triangle(points) => {
            let p = points.map(|(x, y)| (x * k, y * k));
            let (x0, y0) = p
                .iter()
                .fold((f32::MAX, f32::MAX), |a, b| (a.0.min(b.0), a.1.min(b.1)));
            let (x1, y1) = p
                .iter()
                .fold((f32::MIN, f32::MIN), |a, b| (a.0.max(b.0), a.1.max(b.1)));
            (shape::triangle(p), Rect::new(x0, y0, x1 - x0, y1 - y0))
        }
    }
}

/// The triangles of `mesh` as SDL draws them: vertex `i` of triangle after
/// triangle.
fn draw(
    canvas: &mut WindowCanvas,
    mesh: &Mesh,
    verts: &[Vertex],
    texture: Option<&Texture>,
) -> Result<(), Error> {
    if mesh.tris.is_empty() {
        return Ok(());
    }
    let indices: Vec<i32> = mesh.tris.iter().flatten().map(|&i| i as i32).collect();
    canvas
        .render_geometry(verts, texture, indices.as_slice())
        .map_err(failed)
}

impl Cache<'_> {
    pub(super) fn shape(
        &mut self,
        canvas: &mut WindowCanvas,
        shape: &Shape,
        fill: Fill,
        k: f32,
    ) -> Result<(), Error> {
        let (mesh, b) = mesh_of(shape, k);
        let opacity = self.opacity;
        let verts: Vec<Vertex> = mesh
            .verts
            .iter()
            .map(|v| {
                let (c, a) = color_at(fill, b, v.x, v.y);
                let a = a * opacity;
                Vertex {
                    position: FPoint::new(v.x, v.y),
                    color: FColor::RGBA(channel(c.0), channel(c.1), channel(c.2), a * v.cover),
                    tex_coord: FPoint::new(0.0, 0.0),
                }
            })
            .collect();
        draw(canvas, &mesh, &verts, None)
    }

    /// `image` cropped to fill `r`; with a `radius`, as a rounded mesh whose
    /// texture coordinates follow the crop.
    pub(super) fn picture(
        &mut self,
        canvas: &mut WindowCanvas,
        r: Rect,
        image: &Image,
        radius: f32,
        k: f32,
    ) -> Result<(), Error> {
        if r.w <= 0.0 || r.h <= 0.0 {
            return Ok(());
        }
        let Some(texture) = self.picture_texture(image) else {
            return fallback(canvas, r, radius, k);
        };
        let from = cover(image.width, image.height, r);
        let px = scaled(r, k);
        let drawn = if radius <= 0.0 {
            canvas
                .copy(
                    texture,
                    FRect::new(from.x, from.y, from.w, from.h),
                    FRect::new(px.x, px.y, px.w, px.h),
                )
                .map_err(failed)
        } else {
            let mesh = shape::round_rect(px, radius * k);
            let (w, h) = (image.width as f32, image.height as f32);
            let verts: Vec<Vertex> = mesh
                .verts
                .iter()
                .map(|v| {
                    // The feather lies just outside the box: clamp it onto
                    // the picture's edge.
                    let u = ((v.x - px.x) / px.w).clamp(0.0, 1.0);
                    let t = ((v.y - px.y) / px.h).clamp(0.0, 1.0);
                    Vertex {
                        position: FPoint::new(v.x, v.y),
                        color: FColor::RGBA(1.0, 1.0, 1.0, v.cover),
                        tex_coord: FPoint::new(
                            (from.x + u * from.w) / w,
                            (from.y + t * from.h) / h,
                        ),
                    }
                })
                .collect();
            draw(canvas, &mesh, &verts, Some(texture))
        };
        if let Err(e) = drawn {
            log::warn!("picture not drawn: {e}");
            return fallback(canvas, r, radius, k);
        }
        Ok(())
    }
}

/// What shows where a picture could not be drawn.
fn fallback(canvas: &mut WindowCanvas, r: Rect, radius: f32, k: f32) -> Result<(), Error> {
    if radius <= 0.0 {
        return fill(canvas, r, color::SURFACE.into(), k);
    }
    solid(
        canvas,
        &shape::round_rect(scaled(r, k), radius * k),
        color::SURFACE.into(),
    )
}

/// `mesh`, in pixels, in one paint.
pub(super) fn solid(canvas: &mut WindowCanvas, mesh: &Mesh, p: Paint) -> Result<(), Error> {
    let c = p.color;
    let verts: Vec<Vertex> = mesh
        .verts
        .iter()
        .map(|v| Vertex {
            position: FPoint::new(v.x, v.y),
            color: FColor::RGBA(channel(c.0), channel(c.1), channel(c.2), p.alpha * v.cover),
            tex_coord: FPoint::new(0.0, 0.0),
        })
        .collect();
    draw(canvas, mesh, &verts, None)
}

//! The picture on the window: which renderer the stream gets, how a decoded
//! picture reaches its texture, and the copy that stands in when that fails.
//!
//! A VAAPI picture is exported as DRM PRIME planes and bound as EGLImages to
//! the textures of SDL's GLES2 renderer on EGL (SDL's `test/testffmpeg.c`).
//! A Vulkan picture is sampled by SDL's Vulkan renderer, which draws on
//! FFmpeg's device (SDL's `test/testffmpeg_vulkan.c`): FFmpeg's decode
//! images are optimally tiled and do not export as dma-bufs. Either way no
//! copy, the GPU samples the decoder's memory. A software picture, and a
//! hardware picture on a renderer that cannot take it or whose import
//! failed, is copied into a streaming texture; the decoding thread reads a
//! hardware one back to system memory first ([`Route`]). The first failed
//! import ends the zero-copy path for the stream: it is logged once, the
//! copy carries on. An HDR stream has no copy and ends ([`Plan::Hdr`]).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use podstage_sdlui::Rect;

mod sdl;

pub use sdl::{Import, Opened, SdlScreen, named, open, prepare, vulkan_device};

/// A renderer to set up, tried in order until one runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// SDL's GLES2 renderer on EGL, for VAAPI pictures.
    Egl,
    /// SDL's Vulkan renderer on FFmpeg's Vulkan device, for Vulkan
    /// pictures.
    Vulkan,
    /// The same with an extended-range output, for an HDR stream
    /// ([`crate::hdr`]): tried alone, no other plan shows its colours.
    Hdr,
    /// SDL's own choice, or the renderer `SDL_RENDER_DRIVER` names: every
    /// picture is copied.
    Sdl,
}

impl Plan {
    /// The pictures this renderer takes without a copy.
    pub fn zero_copy(self) -> Option<Path> {
        match self {
            Plan::Egl => Some(Path::Egl),
            Plan::Vulkan | Plan::Hdr => Some(Path::Vulkan),
            Plan::Sdl => None,
        }
    }
}

/// The renderers to try: the one the first hardware decoder of `video.rs`'s
/// order that opens wants, then SDL's choice. `named`: the environment names
/// a renderer, which SDL takes as it is. `vaapi`: a VAAPI device opens, its
/// pictures want EGL. `vulkan`: a Vulkan device SDL can draw with opens,
/// asked only without VAAPI.
pub fn plans(named: bool, vaapi: bool, vulkan: bool) -> Vec<Plan> {
    match (named, vaapi, vulkan) {
        (true, _, _) | (false, false, false) => vec![Plan::Sdl],
        (false, true, _) => vec![Plan::Egl, Plan::Sdl],
        (false, false, true) => vec![Plan::Vulkan, Plan::Sdl],
    }
}

/// How one picture reaches the texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    /// DRM PRIME planes bound as EGLImages.
    Egl,
    /// The decoder's Vulkan image sampled by the Vulkan renderer.
    Vulkan,
    /// Planes in system memory uploaded into a streaming texture.
    Copy,
}

/// How a picture's planes lie in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Luma, then interleaved chroma (hardware decoders).
    Nv12,
    /// Luma, then each chroma plane (software decoders).
    Yuv420,
}

/// What a decoded picture is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    /// A VAAPI surface.
    Vaapi,
    /// A Vulkan image.
    Vulkan,
    /// Planes in system memory a texture here takes.
    Memory(Layout),
    /// Planes in system memory no texture here takes (10-bit, 4:4:4).
    Unusable,
}

impl Frame {
    pub fn hardware(self) -> bool {
        matches!(self, Frame::Vaapi | Frame::Vulkan)
    }
}

/// A decoded picture as the presenter sees it.
pub trait Decoded: Sized {
    fn frame(&self) -> Frame;
    /// The size it shows at, in pixels.
    fn size(&self) -> (u32, u32);
    /// A hardware picture's planes, copied to system memory.
    fn read_back(&self) -> Result<Self, String>;
}

/// Which path pictures take, shared by the presenter and the decoding
/// thread: the renderer's import for its decoder's pictures until an import
/// failed, a copy otherwise. The decoding thread reads a hardware picture
/// that goes by copy back to system memory itself ([`Route::copies`]): the
/// copy stays off the main loop, which pumps input, and counts in the
/// decode time of the stats line. The presenter copies only the pictures
/// decoded before a failed import reached that thread.
#[derive(Debug, Default)]
pub struct Route {
    import: Option<Path>,
    failed: AtomicBool,
}

impl Route {
    /// `import`: the zero-copy path of the renderer that runs.
    pub fn new(import: Option<Path>) -> Route {
        Route {
            import,
            failed: AtomicBool::new(false),
        }
    }

    /// The path a picture of `frame` takes now.
    pub fn path(&self, frame: Frame) -> Path {
        if self.failed.load(Ordering::Relaxed) {
            return Path::Copy;
        }
        match (self.import, frame) {
            (Some(Path::Egl), Frame::Vaapi) => Path::Egl,
            (Some(Path::Vulkan), Frame::Vulkan) => Path::Vulkan,
            _ => Path::Copy,
        }
    }

    /// The decoding thread reads a picture of `frame` back.
    pub fn copies(&self, frame: Frame) -> bool {
        frame.hardware() && self.path(frame) == Path::Copy
    }

    /// An import failed: every picture is copied from now on.
    pub fn fail(&self) {
        self.failed.store(true, Ordering::Relaxed);
    }

    /// Whether an import failed: an HDR stream ends here, its pictures go
    /// by no copy.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

/// The texture side of the presenter.
pub trait Screen {
    type Picture: Decoded;
    /// Puts `picture` into the texture on `path` without a copy. The
    /// texture then samples the picture's own memory: the presenter keeps
    /// the picture until the next one replaces it. A Vulkan picture is
    /// drawn only while bound.
    fn import(&mut self, picture: &Self::Picture, path: Path) -> Result<(), String>;
    /// Binds the held Vulkan picture for the frame about to be drawn.
    fn bind(&mut self, picture: &Self::Picture) -> Result<(), String>;
    /// Copies a picture in system memory into the texture.
    fn upload(&mut self, picture: &Self::Picture, layout: Layout) -> Result<(), String>;
    /// The renderer lost its textures.
    fn lost(&mut self);
    /// The frame is presented, or was not drawn: a bound Vulkan picture
    /// goes back to its decoder.
    fn presented(&mut self);
}

/// The newest picture on the window.
pub struct Presenter<S: Screen> {
    screen: S,
    route: Arc<Route>,
    /// The picture an imported texture samples. Dropped only after the
    /// next picture replaced it in the texture: before that the decoder
    /// could reuse its memory while it is shown.
    held: Option<S::Picture>,
    size: Option<(u32, u32)>,
    /// A picture no texture takes was reported once.
    refused: bool,
}

impl<S: Screen> Presenter<S> {
    pub fn new(screen: S, route: Arc<Route>) -> Presenter<S> {
        Presenter {
            screen,
            route,
            held: None,
            size: None,
            refused: false,
        }
    }

    /// The path a picture of `frame` takes now.
    pub fn path(&self, frame: Frame) -> Path {
        self.route.path(frame)
    }

    /// Size of the shown picture in pixels; `None` before the first.
    pub fn size(&self) -> Option<(u32, u32)> {
        self.size
    }

    /// Takes `picture` as the one to draw. A failed import is logged once
    /// and the same picture is copied: the stream shows no gap.
    pub fn show(&mut self, picture: S::Picture) -> Result<(), String> {
        let path = self.path(picture.frame());
        if path != Path::Copy {
            match self.screen.import(&picture, path) {
                Ok(()) => {
                    self.size = Some(picture.size());
                    self.held = Some(picture);
                    return Ok(());
                }
                Err(e) => self.fail(path, &e),
            }
        }
        self.copy(picture)
    }

    /// One frame: drawn by `draw` unless the window is hidden or minimized,
    /// then presented. SDL keeps the draws of a hidden renderer unsubmitted
    /// (`SDL_RenderPresent` skips it): a Vulkan picture bound for such a
    /// frame would go back to the decoder at the present while SDL's reads
    /// of it still wait, and the decoder would overwrite it, silently. A
    /// frame not drawn binds nothing.
    pub fn frame(
        &mut self,
        visible: bool,
        draw: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let drawn = if visible {
            self.ready().and_then(|()| draw(self))
        } else {
            Ok(())
        };
        self.screen.presented();
        drawn
    }

    /// Binds a held Vulkan picture for the frame about to be drawn. A
    /// failed bind ends zero copy as a failed import does: logged once, the
    /// picture copied.
    fn ready(&mut self) -> Result<(), String> {
        let Some(picture) = &self.held else {
            return Ok(());
        };
        if self.route.path(picture.frame()) != Path::Vulkan {
            return Ok(());
        }
        let Err(e) = self.screen.bind(picture) else {
            return Ok(());
        };
        self.fail(Path::Vulkan, &e);
        match self.held.take() {
            Some(picture) => self.copy(picture),
            None => Ok(()),
        }
    }

    /// The renderer lost its textures.
    pub fn lost(&mut self) {
        self.screen.lost();
        self.held = None;
        self.size = None;
    }

    pub fn screen(&self) -> &S {
        &self.screen
    }

    /// Reached only while zero copy runs, so it logs once.
    fn fail(&self, path: Path, e: &str) {
        eprintln!("podstage-play: {path:?} import failed, pictures are copied from now on: {e}");
        self.route.fail();
    }

    /// Uploads `picture`, read back first if it is a hardware one.
    fn copy(&mut self, picture: S::Picture) -> Result<(), String> {
        let picture = if picture.frame().hardware() {
            // The surface goes back to the decoder as soon as it is copied.
            let copy = picture.read_back();
            drop(picture);
            copy?
        } else {
            picture
        };
        let Frame::Memory(layout) = picture.frame() else {
            if !std::mem::replace(&mut self.refused, true) {
                eprintln!("podstage-play: a picture in a format no texture takes is skipped");
            }
            return Ok(());
        };
        self.screen.upload(&picture, layout)?;
        self.size = Some(picture.size());
        self.held = None;
        Ok(())
    }
}

/// The renderer side of Vulkan pictures.
pub trait VkSide {
    type Picture;
    type Texture;
    /// Locks `picture`'s image for the frame being drawn and queues the
    /// wait for its decode; the image's handle. Nothing stays locked on an
    /// error.
    fn begin(&mut self, picture: &Self::Picture) -> Result<u64, String>;
    /// Hands the image `begin` locked back to the decoder.
    fn finish(&mut self);
    /// A texture that samples `image`, which holds `picture`.
    fn texture(&mut self, picture: &Self::Picture, image: u64) -> Result<Self::Texture, String>;
    /// The decoder's pool `picture` comes from.
    fn pool(&self, picture: &Self::Picture) -> usize;
}

/// Vulkan pictures on the Vulkan renderer: one texture per image of the
/// decoder's pool, made once and drawn whenever that image holds the
/// picture (SDL waits for the whole GPU on every texture it destroys).
pub struct VkBinds<V: VkSide> {
    side: V,
    /// The pool the textures belong to; another pool (a new stream size)
    /// drops them.
    pool: usize,
    textures: HashMap<u64, V::Texture>,
    /// The bound image: locked, the queue waits for its decode.
    bound: Option<u64>,
}

impl<V: VkSide> VkBinds<V> {
    pub fn new(side: V) -> VkBinds<V> {
        VkBinds {
            side,
            pool: 0,
            textures: HashMap::new(),
            bound: None,
        }
    }

    /// Binds `picture` for the frame about to be drawn, its texture made on
    /// first use. A bound image is released first.
    pub fn bind(&mut self, picture: &V::Picture) -> Result<(), String> {
        self.release();
        let image = self.side.begin(picture)?;
        let pool = self.side.pool(picture);
        if pool != self.pool {
            self.textures.clear();
            self.pool = pool;
        }
        if let Entry::Vacant(slot) = self.textures.entry(image) {
            match self.side.texture(picture, image) {
                Ok(t) => {
                    slot.insert(t);
                }
                Err(e) => {
                    self.side.finish();
                    return Err(e);
                }
            }
        }
        self.bound = Some(image);
        Ok(())
    }

    /// Hands a bound image back: its frame is presented, or nothing drew it.
    pub fn release(&mut self) {
        if self.bound.take().is_some() {
            self.side.finish();
        }
    }

    /// Releases and drops every texture: the pictures that follow are not
    /// Vulkan's, or the renderer lost its textures. A kept texture would
    /// outlive its pool's images.
    pub fn clear(&mut self) {
        self.release();
        self.textures.clear();
    }

    /// The texture of the bound image: an image not bound is not drawn.
    pub fn shown(&self) -> Option<&V::Texture> {
        self.bound.and_then(|image| self.textures.get(&image))
    }
}

/// One dma-buf of an exported picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrmObject {
    pub fd: i32,
    pub modifier: u64,
}

/// One plane of a layer: where it lies in which object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrmPlane {
    pub object: usize,
    pub offset: u32,
    pub pitch: u32,
}

/// One layer: a DRM format and its planes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrmLayer {
    pub format: u32,
    pub planes: Vec<DrmPlane>,
}

/// An exported picture as FFmpeg describes it (`AVDRMFrameDescriptor`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrmDesc {
    pub objects: Vec<DrmObject>,
    pub layers: Vec<DrmLayer>,
}

/// One plane as one EGL image takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plane {
    /// A DRM format of one plane.
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub fd: i32,
    pub offset: u32,
    pub pitch: u32,
    pub modifier: u64,
}

const fn fourcc(c: &[u8; 4]) -> u32 {
    c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16 | (c[3] as u32) << 24
}

pub const DRM_FORMAT_R8: u32 = fourcc(b"R8  ");
pub const DRM_FORMAT_GR88: u32 = fourcc(b"GR88");
pub const DRM_FORMAT_RG88: u32 = fourcc(b"RG88");
pub const DRM_FORMAT_NV12: u32 = fourcc(b"NV12");

/// The luma (R8) and chroma (half size) planes of an 8-bit 4:2:0 picture
/// whose surface is `width` by `height`: from two layers of one plane each,
/// R8 and GR88 or RG88 (VAAPI's separate layers; the chroma format is the
/// exporter's and goes to EGL unchanged, as its own EGL reads it), or one
/// NV12 layer of two planes. Anything else is refused, the import fails
/// and the picture is copied.
pub fn nv12_planes(desc: &DrmDesc, width: u32, height: u32) -> Result<[Plane; 2], String> {
    let parts: [(u32, &DrmPlane); 2] = match desc.layers.as_slice() {
        [y, uv]
            if y.format == DRM_FORMAT_R8
                && (uv.format == DRM_FORMAT_GR88 || uv.format == DRM_FORMAT_RG88)
                && y.planes.len() == 1
                && uv.planes.len() == 1 =>
        {
            [(DRM_FORMAT_R8, &y.planes[0]), (uv.format, &uv.planes[0])]
        }
        [l] if l.format == DRM_FORMAT_NV12 && l.planes.len() == 2 => [
            (DRM_FORMAT_R8, &l.planes[0]),
            (DRM_FORMAT_GR88, &l.planes[1]),
        ],
        layers => {
            let formats: Vec<String> = layers
                .iter()
                .map(|l| {
                    let b = l.format.to_le_bytes();
                    format!(
                        "{}/{}",
                        String::from_utf8_lossy(&b).trim_end(),
                        l.planes.len()
                    )
                })
                .collect();
            return Err(format!("no NV12 layout: layers {formats:?}"));
        }
    };
    let mut out = [Plane {
        format: 0,
        width: 0,
        height: 0,
        fd: -1,
        offset: 0,
        pitch: 0,
        modifier: 0,
    }; 2];
    for (i, (format, p)) in parts.into_iter().enumerate() {
        let Some(o) = desc.objects.get(p.object) else {
            return Err(format!(
                "plane {i} names object {}, of {}",
                p.object,
                desc.objects.len()
            ));
        };
        let (w, h) = if i == 0 {
            (width, height)
        } else {
            (width.div_ceil(2), height.div_ceil(2))
        };
        out[i] = Plane {
            format,
            width: w,
            height: h,
            fd: o.fd,
            offset: p.offset,
            pitch: p.pitch,
            modifier: o.modifier,
        };
    }
    Ok(out)
}

/// `width` by `height` scaled into `out`, centred, its aspect kept.
pub fn fit(width: u32, height: u32, out: (f32, f32)) -> Rect {
    if width == 0 || height == 0 {
        return Rect::new(0.0, 0.0, out.0, out.1);
    }
    let k = (out.0 / width as f32).min(out.1 / height as f32);
    let (w, h) = (width as f32 * k, height as f32 * k);
    Rect::new((out.0 - w) / 2.0, (out.1 - h) / 2.0, w, h)
}

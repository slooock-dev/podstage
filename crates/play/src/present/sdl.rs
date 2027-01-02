//! The presenter on SDL's renderers: building the renderer of a plan and
//! the video texture each path fills.

use podstage_sdlui::sdl3::hint::{self, Hint};
use podstage_sdlui::sdl3::pixels::Color;
use podstage_sdlui::sdl3::render::{FRect, Texture, TextureCreator, WindowCanvas};
use podstage_sdlui::sdl3::video::{Window, WindowBuilder, WindowContext};

use super::{Decoded, Layout, Path, Presenter, Screen, VkBinds, VkSide, fit, nv12_planes};
use crate::ffi::{self, Device, Picture};
use crate::hdr;

/// Whether the environment names the renderer: SDL takes that one.
pub fn named() -> bool {
    hint::get("SDL_RENDER_DRIVER").is_some_and(|v| !v.is_empty())
}

/// Sets a hint over the environment's value: a wrong one of these shows
/// wrong colours or loses the import, silently.
fn force(name: &str, value: &str) -> Result<(), String> {
    if hint::set_with_priority(name, value, &Hint::Override) {
        Ok(())
    } else {
        Err(format!("SDL refused the hint {name}={value}"))
    }
}

/// SDL's X11 driver gives GLES2 a GLX context unless told otherwise, and
/// dma-bufs import only into EGL.
fn force_egl() -> Result<(), String> {
    force("SDL_VIDEO_FORCE_EGL", "1")
}

/// Sets `window` up for the first plan before it is built (an OpenGL
/// window on EGL for [`super::Plan::Egl`], a Vulkan window for
/// [`super::Plan::Vulkan`] and [`super::Plan::Hdr`]), so SDL does not make
/// it again.
pub fn prepare(window: &mut WindowBuilder, plans: &[super::Plan]) {
    match plans.first() {
        Some(super::Plan::Egl) => {
            if let Err(e) = force_egl() {
                eprintln!("podstage-play: {e}");
            }
            window.opengl();
        }
        Some(super::Plan::Vulkan | super::Plan::Hdr) => {
            window.vulkan();
        }
        Some(super::Plan::Sdl) | None => {}
    }
}

/// A Vulkan device SDL's Vulkan renderer can draw with: FFmpeg's choice of
/// GPU and queues, with the instance extensions of SDL's window surfaces
/// and the extensions SDL's renderer calls into. SDL looks for the YCbCr
/// conversion extensions among those the GPU offers and then calls their
/// functions: on a device that did not enable them it calls a null
/// pointer. The Vulkan decoders open on this device. `hdr`: also what an
/// extended-range output needs.
pub fn vulkan_device(hdr: bool) -> Result<Device, String> {
    let mut instance = ffi::vulkan_instance_extensions()?;
    instance.push("VK_KHR_get_physical_device_properties2".to_owned());
    if hdr {
        instance.push("VK_EXT_swapchain_colorspace".to_owned());
    }
    let device = [
        "VK_KHR_swapchain",
        "VK_KHR_sampler_ycbcr_conversion",
        "VK_KHR_maintenance1",
        "VK_KHR_bind_memory2",
        "VK_KHR_get_memory_requirements2",
    ];
    Device::vulkan(&instance.join("+"), &device.join("+"))
}

/// What imports pictures on the renderer `open` built.
pub enum Import {
    None,
    Egl(ffi::Egl),
    Vulkan(ffi::Vk),
}

/// The renderer `open` built.
pub struct Opened {
    pub canvas: WindowCanvas,
    /// Its zero-copy path.
    pub zero_copy: Option<Path>,
    pub import: Import,
    /// The Vulkan renderer's window surface. It must go after the renderer
    /// (its swapchain) and before FFmpeg's instance, which it keeps.
    pub surface: Option<ffi::Surface>,
}

/// Builds the renderer of the first plan that runs on `window`. `vulkan`:
/// the device [`super::Plan::Vulkan`] and [`super::Plan::Hdr`] draw on. A
/// plan that does not run is logged and the next one is tried.
pub fn open(
    mut window: Window,
    plans: &[super::Plan],
    vulkan: Option<&Device>,
) -> Result<Opened, String> {
    let mut last = "no renderer to try".to_owned();
    for plan in plans {
        let built = match plan {
            super::Plan::Egl => match force_egl() {
                Ok(()) => ffi::create_renderer(window, Some(c"opengles2")).and_then(|canvas| {
                    match ffi::Egl::new() {
                        Ok(egl) => Ok((canvas, Import::Egl(egl), None)),
                        Err(e) => Err((canvas.into_window(), e)),
                    }
                }),
                Err(e) => Err((window, e)),
            },
            super::Plan::Vulkan | super::Plan::Hdr => match vulkan {
                Some(device) => ffi::vulkan_renderer(window, device, *plan == super::Plan::Hdr)
                    .map(|(canvas, vk, surface)| (canvas, Import::Vulkan(vk), Some(surface))),
                None => Err((window, "no Vulkan device".to_owned())),
            },
            super::Plan::Sdl => ffi::create_renderer(window, None).map(|c| (c, Import::None, None)),
        };
        match built {
            Ok((canvas, import, surface)) => {
                return Ok(Opened {
                    canvas,
                    zero_copy: plan.zero_copy(),
                    import,
                    surface,
                });
            }
            Err((w, e)) => {
                eprintln!("podstage-play: renderer {plan:?}: {e}");
                (window, last) = (w, e);
            }
        }
    }
    Err(last)
}

/// What the video texture holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fill {
    Copy(Layout),
    Egl,
}

struct Video<'a> {
    texture: Texture<'a>,
    fill: Fill,
    width: u32,
    height: u32,
}

/// FFmpeg's Vulkan pictures on SDL's Vulkan renderer.
struct SdlVk<'a> {
    vk: ffi::Vk,
    creator: &'a TextureCreator<WindowContext>,
    /// The brightest of the PQ pictures ([`hdr::peak`]).
    peak: u32,
}

impl<'a> VkSide for SdlVk<'a> {
    type Picture = Picture;
    type Texture = Texture<'a>;
    fn begin(&mut self, picture: &Picture) -> Result<u64, String> {
        self.vk.begin(picture)
    }
    fn finish(&mut self) {
        self.vk.finish();
    }
    fn texture(&mut self, picture: &Picture, image: u64) -> Result<Texture<'a>, String> {
        let (w, h) = picture.surface_size();
        ffi::vulkan_texture(self.creator, image, w, h, picture.color(), self.peak)
    }
    /// With the colours: a texture keeps those it was made with. A pool is
    /// an address, whose top 16 bits are free for them.
    fn pool(&self, picture: &Picture) -> usize {
        let pq = picture.color().pq;
        picture.pool().rotate_left(16) ^ if pq { self.peak as usize } else { 0 }
    }
}

/// The video texture on an SDL renderer.
pub struct SdlScreen<'a> {
    creator: &'a TextureCreator<WindowContext>,
    video: Option<Video<'a>>,
    egl: Option<ffi::Egl>,
    vk: Option<VkBinds<SdlVk<'a>>>,
}

impl<'a> SdlScreen<'a> {
    pub fn new(creator: &'a TextureCreator<WindowContext>, import: Import) -> SdlScreen<'a> {
        let (egl, vk) = match import {
            Import::None => (None, None),
            Import::Egl(egl) => (Some(egl), None),
            Import::Vulkan(vk) => (
                None,
                Some(VkBinds::new(SdlVk {
                    vk,
                    creator,
                    peak: hdr::peak(0, 0),
                })),
            ),
        };
        SdlScreen {
            creator,
            video: None,
            egl,
            vk,
        }
    }
}

/// The texture for `fill` at `width` by `height`, made anew when the one in
/// `video` holds something else.
fn texture<'v, 'a>(
    video: &'v mut Option<Video<'a>>,
    creator: &'a TextureCreator<WindowContext>,
    fill: Fill,
    width: u32,
    height: u32,
) -> Result<&'v mut Texture<'a>, String> {
    let fits = video
        .as_ref()
        .is_some_and(|v| (v.fill, v.width, v.height) == (fill, width, height));
    if !fits {
        *video = None;
        let (layout, streaming) = match fill {
            Fill::Copy(layout) => (layout, true),
            Fill::Egl => (Layout::Nv12, false),
        };
        // The GLES2 renderer samples NV12 chroma as luminance and alpha,
        // SDL's own upload; an imported two-channel chroma plane needs red
        // and green. The renderer reads this when it draws, and one video
        // texture exists at a time.
        force(
            "SDL_RENDER_OPENGL_NV12_RG_SHADER",
            if fill == Fill::Egl { "1" } else { "0" },
        )?;
        let texture = ffi::video_texture(creator, layout, width, height, streaming)?;
        *video = Some(Video {
            texture,
            fill,
            width,
            height,
        });
    }
    match video.as_mut() {
        Some(v) => Ok(&mut v.texture),
        None => Err("no video texture".to_owned()),
    }
}

impl Screen for SdlScreen<'_> {
    type Picture = Picture;

    fn import(&mut self, picture: &Picture, path: Path) -> Result<(), String> {
        match path {
            Path::Egl => {
                let Some(egl) = &self.egl else {
                    return Err(format!("no {path:?} import on this renderer"));
                };
                let drm = picture.map_drm()?;
                let (w, h) = picture.surface_size();
                let planes = nv12_planes(&drm.desc()?, w, h)?;
                let t = texture(&mut self.video, self.creator, Fill::Egl, w, h)?;
                egl.bind(self.creator, t, &planes)
            }
            // Bound by `bind` for each frame that draws it.
            Path::Vulkan => match &mut self.vk {
                Some(vk) => {
                    vk.release();
                    self.video = None;
                    Ok(())
                }
                None => Err(format!("no {path:?} import on this renderer")),
            },
            Path::Copy => Err("a copy is no import".to_owned()),
        }
    }

    fn bind(&mut self, picture: &Picture) -> Result<(), String> {
        match &mut self.vk {
            Some(vk) => vk.bind(picture),
            None => Err("no Vulkan import on this renderer".to_owned()),
        }
    }

    fn upload(&mut self, picture: &Picture, layout: Layout) -> Result<(), String> {
        if let Some(vk) = &mut self.vk {
            vk.clear();
        }
        let (w, h) = picture.size();
        let t = texture(&mut self.video, self.creator, Fill::Copy(layout), w, h)?;
        ffi::upload(t, picture, layout)
    }

    fn lost(&mut self) {
        if let Some(vk) = &mut self.vk {
            vk.clear();
        }
        self.video = None;
    }

    fn presented(&mut self) {
        if let Some(vk) = &mut self.vk {
            vk.release();
        }
    }
}

impl Presenter<SdlScreen<'_>> {
    /// The PQ pictures from now on get no brighter than `nits`.
    pub fn peak(&mut self, nits: u32) {
        if let Some(vk) = &mut self.screen.vk {
            vk.side.peak = nits;
        }
    }

    /// Black, then the picture fitted into the output. An imported texture
    /// is the surface's size, which can exceed the picture (coded height):
    /// only the picture's part is drawn.
    pub fn draw(&self, canvas: &mut WindowCanvas) -> Result<(), String> {
        canvas.set_draw_color(Color::RGB(0, 0, 0));
        canvas.clear();
        let Some((w, h)) = self.size else {
            return Ok(());
        };
        let shown = self.screen.vk.as_ref().and_then(VkBinds::shown);
        let Some(texture) = shown.or(self.screen.video.as_ref().map(|v| &v.texture)) else {
            return Ok(());
        };
        let out = canvas.output_size().map_err(|e| e.to_string())?;
        let r = fit(w, h, (out.0 as f32, out.1 as f32));
        let src = FRect::new(0.0, 0.0, w as f32, h as f32);
        canvas
            .copy(texture, src, FRect::new(r.x, r.y, r.w, r.h))
            .map_err(|e| e.to_string())
    }
}

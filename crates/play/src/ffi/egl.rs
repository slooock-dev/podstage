//! DRM PRIME planes into the textures of SDL's GLES2 renderer on EGL, as
//! SDL's `test/testffmpeg.c` does. EGL and GL are SDL's own: every function
//! is looked up through SDL at run time, nothing links libEGL or libGLESv2.

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::ptr::null_mut;

use podstage_sdlui::sdl3;
use sdl3::render::{Texture, TextureCreator};
use sdl3::sys as sdl;
use sdl3::video::WindowContext;

use crate::present::Plane;

// From EGL/egl.h, EGL/eglext.h and GLES2/gl2.h.
const EGL_NONE: c_int = 0x3038;
const EGL_WIDTH: c_int = 0x3057;
const EGL_HEIGHT: c_int = 0x3056;
const EGL_EXTENSIONS: c_int = 0x3055;
const EGL_LINUX_DMA_BUF_EXT: c_uint = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: c_int = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: c_int = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: c_int = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: c_int = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: c_int = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: c_int = 0x3444;
const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_TEXTURE0: c_uint = 0x84C0;
const GL_NO_ERROR: c_uint = 0;
/// GL error flags drained before an import: one per flag a driver keeps.
const STALE_GL_ERRORS: usize = 16;
/// DRM_FORMAT_MOD_INVALID: no modifier is passed for it.
const MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

type Display = *mut c_void;
type Image = *mut c_void;
/// What SDL's lookups return.
type Proc = unsafe extern "C" fn();
type QueryString = unsafe extern "C" fn(Display, c_int) -> *const c_char;
type CreateImage =
    unsafe extern "C" fn(Display, *mut c_void, c_uint, *mut c_void, *const c_int) -> Image;
type DestroyImage = unsafe extern "C" fn(Display, Image) -> c_uint;
type GetError = unsafe extern "C" fn() -> c_int;
type TargetTexture = unsafe extern "C" fn(c_uint, Image);
type ActiveTexture = unsafe extern "C" fn(c_uint);
type BindTexture = unsafe extern "C" fn(c_uint, c_uint);
type GlError = unsafe extern "C" fn() -> c_uint;

/// The EGL and GL entry points the import needs, of the renderer's EGL
/// display.
pub struct Egl {
    display: Display,
    /// `EGL_EXT_image_dma_buf_import_modifiers`: tiled planes carry their
    /// modifier.
    modifiers: bool,
    query_string: QueryString,
    create_image: CreateImage,
    destroy_image: DestroyImage,
    get_error: GetError,
    target_texture: TargetTexture,
    active_texture: ActiveTexture,
    bind_texture: BindTexture,
    gl_error: GlError,
}

/// `name` from SDL's EGL library, or an error naming it.
fn egl_proc(name: &CStr) -> Result<Proc, String> {
    // SAFETY: SDL looks a name up in the EGL library it loaded.
    unsafe { sdl::video::SDL_EGL_GetProcAddress(name.as_ptr()) }
        .ok_or_else(|| format!("no {}", name.to_string_lossy()))
}

/// `name` from SDL's GL library, or an error naming it.
fn gl_proc(name: &CStr) -> Result<Proc, String> {
    // SAFETY: SDL looks a name up in the GL library of its context.
    unsafe { sdl::video::SDL_GL_GetProcAddress(name.as_ptr()) }
        .ok_or_else(|| format!("no {}", name.to_string_lossy()))
}

impl Egl {
    /// After SDL made a GLES2 renderer: its EGL display and the entry
    /// points of the import. Refused when the renderer does not run on EGL
    /// or the driver cannot import dma-bufs.
    pub fn new() -> Result<Egl, String> {
        // SAFETY: each pointer is SDL's lookup of the named function,
        // transmuted to that function's C signature from the EGL and GLES2
        // headers; the display is SDL's, live while its renderer is.
        unsafe {
            let display = sdl::video::SDL_EGL_GetCurrentDisplay();
            if display.is_null() {
                return Err("the renderer does not run on EGL".to_owned());
            }
            let egl = Egl {
                display,
                modifiers: false,
                query_string: std::mem::transmute::<Proc, QueryString>(egl_proc(
                    c"eglQueryString",
                )?),
                create_image: std::mem::transmute::<Proc, CreateImage>(egl_proc(
                    c"eglCreateImageKHR",
                )?),
                destroy_image: std::mem::transmute::<Proc, DestroyImage>(egl_proc(
                    c"eglDestroyImageKHR",
                )?),
                get_error: std::mem::transmute::<Proc, GetError>(egl_proc(c"eglGetError")?),
                target_texture: std::mem::transmute::<Proc, TargetTexture>(gl_proc(
                    c"glEGLImageTargetTexture2DOES",
                )?),
                active_texture: std::mem::transmute::<Proc, ActiveTexture>(gl_proc(
                    c"glActiveTexture",
                )?),
                bind_texture: std::mem::transmute::<Proc, BindTexture>(gl_proc(c"glBindTexture")?),
                gl_error: std::mem::transmute::<Proc, GlError>(gl_proc(c"glGetError")?),
            };
            let ext = (egl.query_string)(display, EGL_EXTENSIONS);
            let ext = if ext.is_null() {
                String::new()
            } else {
                CStr::from_ptr(ext).to_string_lossy().into_owned()
            };
            let has = |name: &str| ext.split_ascii_whitespace().any(|e| e == name);
            if !has("EGL_EXT_image_dma_buf_import") {
                return Err("EGL imports no dma-buf".to_owned());
            }
            if !sdl::video::SDL_GL_ExtensionSupported(c"GL_OES_EGL_image".as_ptr()) {
                return Err("GLES2 binds no EGL image".to_owned());
            }
            Ok(Egl {
                modifiers: has("EGL_EXT_image_dma_buf_import_modifiers"),
                ..egl
            })
        }
    }

    /// Binds `planes` (luma, chroma) to the two GL textures of `texture`,
    /// an NV12 texture of the planes' size made on `creator`'s renderer.
    pub fn bind(
        &self,
        creator: &TextureCreator<WindowContext>,
        texture: &Texture,
        planes: &[Plane; 2],
    ) -> Result<(), String> {
        // SAFETY: the renderer and texture are live SDL objects; the GL
        // context is the renderer's, current on this (the main) thread. SDL
        // is flushed first and its cached GL state is invalidated by that
        // flush, so its next draw binds every texture again; the active
        // unit goes back to 0, where SDL binds single-plane textures
        // without selecting it. Each EGL image is destroyed once bound: the
        // texture keeps the buffer.
        unsafe {
            if sdl::video::SDL_GL_GetCurrentContext().is_null() {
                return Err("no current GL context".to_owned());
            }
            if !sdl::render::SDL_FlushRenderer(creator.raw()) {
                return Err(sdl3::get_error().to_string());
            }
            let props = sdl::render::SDL_GetTextureProperties(texture.raw());
            let ids = [
                sdl::render::SDL_PROP_TEXTURE_OPENGLES2_TEXTURE_NUMBER,
                sdl::render::SDL_PROP_TEXTURE_OPENGLES2_TEXTURE_UV_NUMBER,
            ]
            .map(|name| sdl::properties::SDL_GetNumberProperty(props, name, 0) as c_uint);
            if ids.contains(&0) {
                return Err("the texture has no NV12 GL textures".to_owned());
            }
            // An error an earlier GL call left (SDL checks only in its
            // debug mode) would read as this import's and end zero copy.
            for _ in 0..STALE_GL_ERRORS {
                if (self.gl_error)() == GL_NO_ERROR {
                    break;
                }
            }
            let mut result = Ok(());
            for (i, (plane, id)) in planes.iter().zip(ids).enumerate() {
                let attribs = self.attribs(plane);
                let image = (self.create_image)(
                    self.display,
                    null_mut(),
                    EGL_LINUX_DMA_BUF_EXT,
                    null_mut(),
                    attribs.as_ptr(),
                );
                if image.is_null() {
                    result = Err(format!(
                        "eglCreateImage of plane {i}: 0x{:x}",
                        (self.get_error)()
                    ));
                    break;
                }
                (self.active_texture)(GL_TEXTURE0 + i as c_uint);
                (self.bind_texture)(GL_TEXTURE_2D, id);
                (self.target_texture)(GL_TEXTURE_2D, image);
                (self.destroy_image)(self.display, image);
                let e = (self.gl_error)();
                if e != GL_NO_ERROR {
                    result = Err(format!(
                        "glEGLImageTargetTexture2DOES of plane {i}: 0x{e:x}"
                    ));
                    break;
                }
            }
            (self.active_texture)(GL_TEXTURE0);
            result
        }
    }

    /// The attribute list of one plane's EGL image, ended by `EGL_NONE`.
    fn attribs(&self, p: &Plane) -> Vec<c_int> {
        let mut a = vec![
            EGL_LINUX_DRM_FOURCC_EXT,
            p.format as c_int,
            EGL_WIDTH,
            p.width as c_int,
            EGL_HEIGHT,
            p.height as c_int,
            EGL_DMA_BUF_PLANE0_FD_EXT,
            p.fd,
            EGL_DMA_BUF_PLANE0_OFFSET_EXT,
            p.offset as c_int,
            EGL_DMA_BUF_PLANE0_PITCH_EXT,
            p.pitch as c_int,
        ];
        if self.modifiers && p.modifier != MOD_INVALID {
            a.extend([
                EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                (p.modifier & 0xffff_ffff) as u32 as c_int,
                EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
                (p.modifier >> 32) as u32 as c_int,
            ]);
        }
        a.push(EGL_NONE);
        a
    }
}

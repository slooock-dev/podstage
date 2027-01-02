//! SDL calls the sdl3 crate does not offer.

use std::ffi::{CStr, c_int, c_void};
use std::ptr::null;

use podstage_sdlui::sdl3;
use sdl3::render::{Canvas, Texture, TextureCreator, WindowCanvas};
use sdl3::sys as sdl;
use sdl3::video::{Window, WindowContext};

use super::Picture;
use crate::hdr::{self, Color};
use crate::present::{Decoded, Frame, Layout};

/// The renderer `name` (SDL's own choice for `None`, which follows
/// `SDL_RENDER_DRIVER`) on `window`. A renderer that does not open hands
/// the window back with the error.
pub fn create_renderer(
    window: Window,
    name: Option<&CStr>,
) -> Result<WindowCanvas, (Window, String)> {
    // SAFETY: a live window; a renderer SDL made is owned by the canvas
    // alone from here on.
    unsafe {
        let raw = sdl::render::SDL_CreateRenderer(window.raw(), name.map_or(null(), CStr::as_ptr));
        if raw.is_null() {
            return Err((window, sdl3::get_error().to_string()));
        }
        Ok(Canvas::from_window_and_renderer(window, raw))
    }
}

/// A texture for pictures of `layout` and size, in the stream's colour
/// space (BT.709, limited range; SDL's default for YUV is another).
/// `streaming`: filled by uploads; else static, for imported planes.
pub fn video_texture(
    creator: &TextureCreator<WindowContext>,
    layout: Layout,
    width: u32,
    height: u32,
    streaming: bool,
) -> Result<Texture<'_>, String> {
    use sdl::render::*;
    let format = match layout {
        Layout::Nv12 => sdl::pixels::SDL_PIXELFORMAT_NV12,
        Layout::Yuv420 => sdl::pixels::SDL_PIXELFORMAT_IYUV,
    };
    let access = if streaming {
        SDL_TEXTUREACCESS_STREAMING
    } else {
        SDL_TEXTUREACCESS_STATIC
    };
    texture_with(
        creator,
        format,
        access,
        (width, height),
        Color::SDR,
        0,
        None,
    )
}

/// A texture of the Vulkan renderer that samples `image`, an NV12 or P010
/// VkImage of `width` by `height` on the renderer's device, in the
/// picture's `color`, its PQ values up to `peak` cd/m². The image stays its
/// owner's; it must be in shader-read layout whenever the texture is drawn.
pub fn vulkan_texture(
    creator: &TextureCreator<WindowContext>,
    image: u64,
    width: u32,
    height: u32,
    color: Color,
    peak: u32,
) -> Result<Texture<'_>, String> {
    // SDL reads the number back as the handle's bits.
    let image = i64::from_ne_bytes(image.to_ne_bytes());
    texture_with(
        creator,
        if color.ten_bit {
            sdl::pixels::SDL_PIXELFORMAT_P010
        } else {
            sdl::pixels::SDL_PIXELFORMAT_NV12
        },
        sdl::render::SDL_TEXTUREACCESS_STATIC,
        (width, height),
        color,
        peak,
        Some(image),
    )
}

/// The instance extensions SDL's window surfaces need, after loading the
/// Vulkan loader.
pub fn vulkan_instance_extensions() -> Result<Vec<String>, String> {
    // SAFETY: SDL's video subsystem runs (the caller made it); the array of
    // `n` names is SDL's and lives until the loader is unloaded, which
    // nothing here does.
    unsafe {
        if !sdl::vulkan::SDL_Vulkan_LoadLibrary(null()) {
            return Err(sdl3::get_error().to_string());
        }
        let mut n = 0u32;
        let names = sdl::vulkan::SDL_Vulkan_GetInstanceExtensions(&mut n);
        if names.is_null() {
            return Err(sdl3::get_error().to_string());
        }
        Ok(std::slice::from_raw_parts(names, n as usize)
            .iter()
            .filter(|p| !p.is_null())
            .map(|p| CStr::from_ptr(*p).to_string_lossy().into_owned())
            .collect())
    }
}

/// A texture of `format` and size in the stream's colour space; with
/// `vulkan_image`, one that samples that VkImage.
fn texture_with(
    creator: &TextureCreator<WindowContext>,
    format: sdl::pixels::SDL_PixelFormat,
    access: sdl::render::SDL_TextureAccess,
    (width, height): (u32, u32),
    color: Color,
    peak: u32,
    vulkan_image: Option<i64>,
) -> Result<Texture<'_>, String> {
    use sdl::render::*;
    let mut props = vec![
        (SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER, i64::from(format.0)),
        (SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER, i64::from(access.0)),
        (SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, i64::from(width)),
        (SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, i64::from(height)),
        (
            SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
            i64::from(if color.pq {
                sdl::pixels::SDL_COLORSPACE_BT2020_LIMITED.0
            } else {
                sdl::pixels::SDL_COLORSPACE_BT709_LIMITED.0
            }),
        ),
    ];
    if let Some(image) = vulkan_image {
        props.push((SDL_PROP_TEXTURE_CREATE_VULKAN_TEXTURE_NUMBER, image));
    }
    // SAFETY: a property set made, filled and destroyed here; the renderer
    // is the creator's and outlives the texture, which the returned wrapper
    // alone owns.
    unsafe {
        let set = sdl::properties::SDL_CreateProperties();
        if set.0 == 0 {
            return Err(sdl3::get_error().to_string());
        }
        for (name, value) in props {
            sdl::properties::SDL_SetNumberProperty(set, name, value);
        }
        if color.pq {
            sdl::properties::SDL_SetFloatProperty(
                set,
                SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT,
                hdr::headroom(peak),
            );
        }
        let raw = SDL_CreateTextureWithProperties(creator.raw(), set);
        sdl::properties::SDL_DestroyProperties(set);
        if raw.is_null() {
            return Err(sdl3::get_error().to_string());
        }
        Ok(Texture::from_raw(raw))
    }
}

/// Copies `picture` into `texture`, made by [`video_texture`] for its
/// layout and size. Another size or layout is refused: SDL would read past
/// the picture's planes.
pub fn upload(texture: &mut Texture, picture: &Picture, layout: Layout) -> Result<(), String> {
    let size = picture.size();
    if (texture.width(), texture.height()) != size || picture.frame() != Frame::Memory(layout) {
        return Err(format!(
            "a {:?} picture of {size:?} does not fit the {layout:?} texture",
            picture.frame()
        ));
    }
    // SAFETY: the planes and line sizes are FFmpeg's for this layout and
    // the texture's size, both checked above; SDL copies them before it
    // returns.
    let ok = unsafe {
        let f = &*picture.0;
        let (d, l) = (f.data, f.linesize);
        match layout {
            Layout::Nv12 => {
                sdl::render::SDL_UpdateNVTexture(texture.raw(), null(), d[0], l[0], d[1], l[1])
            }
            Layout::Yuv420 => sdl::render::SDL_UpdateYUVTexture(
                texture.raw(),
                null(),
                d[0],
                l[0],
                d[1],
                l[1],
                d[2],
                l[2],
            ),
        }
    };
    if ok {
        Ok(())
    } else {
        Err(sdl3::get_error().to_string())
    }
}

/// The default playback device, fed with interleaved signed 16-bit samples
/// from a callback on SDL's audio thread.
pub struct Sink {
    stream: *mut sdl::audio::SDL_AudioStream,
    /// The callback's state, freed after the stream.
    feed: *mut Feed,
}

/// Writes the samples the device takes next.
type Fill = Box<dyn FnMut(&mut [i16]) + Send>;

struct Feed {
    fill: Fill,
    pcm: Vec<i16>,
    channels: usize,
}

// SAFETY: SDL audio streams lock themselves; `feed` is touched only by the
// callback, under that lock, until the stream is destroyed.
unsafe impl Send for Sink {}

unsafe extern "C" fn feed(
    userdata: *mut c_void,
    stream: *mut sdl::audio::SDL_AudioStream,
    needed: c_int,
    _total: c_int,
) {
    // SAFETY: `userdata` is the Sink's Feed, alive as long as the stream;
    // SDL runs one callback of a stream at a time.
    let feed = unsafe { &mut *userdata.cast::<Feed>() };
    let frames = (needed.max(0) as usize).div_ceil(2 * feed.channels);
    if frames == 0 {
        return;
    }
    feed.pcm.resize(frames * feed.channels, 0);
    (feed.fill)(&mut feed.pcm);
    // SAFETY: SDL copies the samples.
    unsafe {
        sdl::audio::SDL_PutAudioStreamData(
            stream,
            feed.pcm.as_ptr().cast(),
            (feed.pcm.len() * 2) as c_int,
        )
    };
}

impl Sink {
    /// Needs SDL's audio subsystem running. `fill` writes every sample it is
    /// given, as the device needs them.
    pub fn open(
        rate: i32,
        channels: i32,
        fill: impl FnMut(&mut [i16]) + Send + 'static,
    ) -> Result<Sink, String> {
        use sdl::audio::*;
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_S16,
            channels,
            freq: rate,
        };
        // SDL writes this much in every graph cycle. PipeWire runs powers of
        // two only and at least 512 on the Deck: another size starves or
        // overfills the device where the jitter buffer cannot see it.
        sdl3::hint::set("SDL_AUDIO_DEVICE_SAMPLE_FRAMES", "512");
        let state = Box::into_raw(Box::new(Feed {
            fill: Box::new(fill),
            // More than a device asks for at once: the audio thread does
            // not allocate.
            pcm: Vec::with_capacity(8192 * channels.max(1) as usize),
            channels: channels.max(1) as usize,
        }));
        // SAFETY: the spec is read during the call; the stream and `state`
        // belong to the returned Sink alone.
        unsafe {
            let stream = SDL_OpenAudioDeviceStream(
                SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK,
                &spec,
                Some(feed),
                state.cast(),
            );
            if stream.is_null() {
                let e = sdl3::get_error().to_string();
                drop(Box::from_raw(state));
                return Err(e);
            }
            SDL_ResumeAudioStreamDevice(stream);
            Ok(Sink {
                stream,
                feed: state,
            })
        }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // SAFETY: owned, destroyed once; closes the device opened with it,
        // after which no callback runs and the state is free.
        unsafe {
            sdl::audio::SDL_DestroyAudioStream(self.stream);
            drop(Box::from_raw(self.feed));
        }
    }
}

/// A user event type for waking the main loop from other threads.
pub fn register_event(events: &sdl3::EventSubsystem) -> Result<u32, String> {
    // SAFETY: SDL runs (the subsystem exists); this reserves an id.
    unsafe { events.register_event() }.map_err(|e| e.to_string())
}

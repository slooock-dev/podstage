//! FFmpeg decoding, hardware devices, pictures and their export, and Opus
//! decoding.

use std::ffi::{CString, c_int, c_void};
use std::ptr::{null, null_mut};

use super::{OpusConfig, PADDING, sys};
use crate::events::Codec;
use crate::present::{Decoded, DrmDesc, DrmLayer, DrmObject, DrmPlane, Frame, Layout};
use crate::video::{Failure, Kind, decoder_name};

/// `AVERROR(EAGAIN)` and `AVERROR_EOF`, macros bindgen cannot evaluate.
const AVERROR_EAGAIN: c_int = -11;
const AVERROR_EOF: c_int = -0x2046_4F45;
const SOFTWARE_THREADS: c_int = 4;

/// An FFmpeg hardware device context, shared by reference count: the
/// presenter's probe and every decoder on it use the same device.
pub struct Device(*mut sys::AVBufferRef);

// SAFETY: the device context is not changed after its creation, and the
// reference count of an AVBufferRef is atomic.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

impl Device {
    /// The default VAAPI device (the first render node, or what
    /// `LIBVA_DRIVER_NAME` and `LIBVA_DRM_DEVICE` say to libva).
    pub fn vaapi() -> Result<Device, String> {
        Device::create(sys::AV_HWDEVICE_TYPE_VAAPI).map_err(|rc| format!("no Vaapi device ({rc})"))
    }

    /// A Vulkan device on FFmpeg's choice of GPU with the `+`-separated
    /// instance and device extensions a renderer needs beside FFmpeg's own.
    pub fn vulkan(instance_extensions: &str, device_extensions: &str) -> Result<Device, String> {
        let instance = CString::new(instance_extensions).map_err(|e| e.to_string())?;
        let device = CString::new(device_extensions).map_err(|e| e.to_string())?;
        let mut opts = null_mut();
        let mut r = null_mut();
        // SAFETY: a dictionary made, read by FFmpeg and freed here; an out
        // pointer FFmpeg fills on success.
        let rc = unsafe {
            sys::av_dict_set(
                &mut opts,
                c"instance_extensions".as_ptr(),
                instance.as_ptr(),
                0,
            );
            sys::av_dict_set(&mut opts, c"device_extensions".as_ptr(), device.as_ptr(), 0);
            let rc =
                sys::av_hwdevice_ctx_create(&mut r, sys::AV_HWDEVICE_TYPE_VULKAN, null(), opts, 0);
            sys::av_dict_free(&mut opts);
            rc
        };
        if rc < 0 || r.is_null() {
            return Err(format!("no Vulkan device ({rc})"));
        }
        Ok(Device(r))
    }

    /// The Vulkan handles of a Vulkan device.
    pub(super) fn vulkan_context(&self) -> Option<&sys::AVVulkanDeviceContext> {
        // SAFETY: the reference holds an AVHWDeviceContext whose hwctx is
        // the AVVulkanDeviceContext for a Vulkan device; both live as long
        // as the reference.
        unsafe {
            let ctx = ((*self.0).data as *const sys::AVHWDeviceContext).as_ref()?;
            if ctx.type_ != sys::AV_HWDEVICE_TYPE_VULKAN {
                return None;
            }
            (ctx.hwctx as *const sys::AVVulkanDeviceContext).as_ref()
        }
    }

    /// FFmpeg's error code when the device does not open.
    fn create(kind: sys::AVHWDeviceType) -> Result<Device, c_int> {
        let mut r = null_mut();
        // SAFETY: an out pointer FFmpeg fills on success; no options.
        let rc = unsafe { sys::av_hwdevice_ctx_create(&mut r, kind, null(), null_mut(), 0) };
        if rc < 0 || r.is_null() {
            return Err(rc);
        }
        Ok(Device(r))
    }

    /// A new reference for a decoder's context.
    fn new_ref(&self) -> Result<*mut sys::AVBufferRef, String> {
        // SAFETY: a valid reference; FFmpeg returns null when out of memory.
        let r = unsafe { sys::av_buffer_ref(self.0) };
        if r.is_null() {
            return Err("FFmpeg allocation failed".to_owned());
        }
        Ok(r)
    }

    /// Another handle of the same device; `None` when out of memory.
    pub fn try_clone(&self) -> Option<Device> {
        self.new_ref().ok().map(Device)
    }

    /// The reference, for a context that frees it.
    fn into_raw(self) -> *mut sys::AVBufferRef {
        std::mem::ManuallyDrop::new(self).0
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: owned reference, released once.
        unsafe { sys::av_buffer_unref(&mut self.0) };
    }
}

/// An FFmpeg decoder of one codec on one [`Kind`] of decoder.
pub struct AvDecoder {
    ctx: *mut sys::AVCodecContext,
    pkt: *mut sys::AVPacket,
    frame: *mut sys::AVFrame,
}

// SAFETY: the decoder is used by one thread at a time (the library's
// decoder thread, behind a lock); FFmpeg contexts may move between threads.
unsafe impl Send for AvDecoder {}

impl AvDecoder {
    /// `device`: the hardware device to decode on; a hardware kind without
    /// one opens its own.
    pub fn open(codec: Codec, kind: Kind, device: Option<&Device>) -> Result<AvDecoder, String> {
        let id = codec_id(codec);
        let device_type = match kind {
            Kind::Vaapi => Some(sys::AV_HWDEVICE_TYPE_VAAPI),
            Kind::Vulkan => Some(sys::AV_HWDEVICE_TYPE_VULKAN),
            Kind::Software => None,
        };
        // SAFETY: FFmpeg's setup calls in their documented order; on every
        // early return Drop frees what was allocated so far.
        unsafe {
            let dec = match decoder_name(codec, kind) {
                Some(name) => sys::avcodec_find_decoder_by_name(name.as_ptr()),
                None => sys::avcodec_find_decoder(id),
            };
            if dec.is_null() {
                return Err(format!("FFmpeg has no {codec:?} decoder"));
            }
            let d = AvDecoder {
                ctx: sys::avcodec_alloc_context3(dec),
                pkt: sys::av_packet_alloc(),
                frame: sys::av_frame_alloc(),
            };
            let Some(ctx) = d.ctx.as_mut() else {
                return Err("FFmpeg allocation failed".to_owned());
            };
            if d.pkt.is_null() || d.frame.is_null() {
                return Err("FFmpeg allocation failed".to_owned());
            }
            ctx.flags |= sys::AV_CODEC_FLAG_LOW_DELAY as c_int;
            ctx.flags2 |= sys::AV_CODEC_FLAG2_SHOW_ALL as c_int;
            // Without it the HEVC decoder drops an invalid frame in silence:
            // no key frame is asked for, and with reference frame
            // invalidation the corruption stays on screen.
            ctx.err_recognition = sys::AV_EF_EXPLODE as c_int;
            if let Some(device_type) = device_type {
                let mut i = 0;
                let format = loop {
                    let Some(cfg) = sys::avcodec_get_hw_config(dec, i).as_ref() else {
                        return Err(format!("{kind:?} does not decode {codec:?}"));
                    };
                    let method = sys::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as c_int;
                    if cfg.methods & method != 0 && cfg.device_type == device_type {
                        break cfg.pix_fmt;
                    }
                    i += 1;
                };
                ctx.hw_device_ctx = match device {
                    Some(d) => d.new_ref()?,
                    None => Device::create(device_type)
                        .map_err(|rc| format!("no {kind:?} device ({rc})"))?
                        .into_raw(),
                };
                // get_format reads the wanted format here.
                ctx.opaque = format as isize as *mut c_void;
                ctx.get_format = Some(get_format);
            } else {
                ctx.thread_type = sys::FF_THREAD_SLICE as c_int;
                ctx.thread_count = SOFTWARE_THREADS;
            }
            let r = sys::avcodec_open2(d.ctx, dec, null_mut());
            if r < 0 {
                return Err(format!(
                    "the {kind:?} {codec:?} decoder does not open ({r})"
                ));
            }
            Ok(d)
        }
    }

    /// Decodes one frame's data. The newest picture it yields, a hardware
    /// one as the decoder's own surface.
    pub fn decode(&mut self, data: &mut Vec<u8>, idr: bool) -> Result<Option<Picture>, Failure> {
        let len = data.len();
        data.resize(len + PADDING, 0);
        // SAFETY: the packet borrows `data` (with FFmpeg's zeroed padding)
        // for the send only and is reset before `data` can move; frames are
        // FFmpeg's, the picture owns its own.
        unsafe {
            let pkt = &mut *self.pkt;
            pkt.data = data.as_mut_ptr();
            pkt.size = len as c_int;
            pkt.flags = if idr {
                sys::AV_PKT_FLAG_KEY as c_int
            } else {
                0
            };
            let r = sys::avcodec_send_packet(self.ctx, self.pkt);
            (pkt.data, pkt.size) = (null_mut(), 0);
            if r < 0 {
                return Err(Failure::send_packet(r));
            }
            let mut newest = None;
            loop {
                let r = sys::avcodec_receive_frame(self.ctx, self.frame);
                if r == AVERROR_EAGAIN || r == AVERROR_EOF {
                    return Ok(newest);
                }
                if r < 0 {
                    return Err(format!("receive_frame {r}").into());
                }
                let out = Picture(sys::av_frame_alloc());
                if out.0.is_null() {
                    sys::av_frame_unref(self.frame);
                    return Err("FFmpeg allocation failed".to_owned().into());
                }
                sys::av_frame_move_ref(out.0, self.frame);
                newest = Some(out);
            }
        }
    }
}

impl Drop for AvDecoder {
    fn drop(&mut self) {
        // SAFETY: each pointer is FFmpeg's own or null, freed once here.
        unsafe {
            sys::av_frame_free(&mut self.frame);
            sys::av_packet_free(&mut self.pkt);
            sys::avcodec_free_context(&mut self.ctx);
        }
    }
}

/// Takes the hardware format the decoder was opened for, or nothing.
unsafe extern "C" fn get_format(
    ctx: *mut sys::AVCodecContext,
    formats: *const sys::AVPixelFormat,
) -> sys::AVPixelFormat {
    // SAFETY: FFmpeg passes its context and a list ended by NONE.
    unsafe {
        let want = (*ctx).opaque as isize as sys::AVPixelFormat;
        let mut f = formats;
        while *f != sys::AV_PIX_FMT_NONE {
            if *f == want {
                return want;
            }
            f = f.add(1);
        }
    }
    sys::AV_PIX_FMT_NONE
}

/// A decoded picture: planes in system memory, or a hardware decoder's
/// surface (`Frame::Vaapi`, `Frame::Vulkan`) that holds the decoder's
/// memory until it is dropped.
pub struct Picture(pub(super) *mut sys::AVFrame);

// SAFETY: a frame nothing else references; FFmpeg frames may move between
// threads.
unsafe impl Send for Picture {}

impl Picture {
    fn frame_ref(&self) -> &sys::AVFrame {
        // SAFETY: a valid frame for the picture's life.
        unsafe { &*self.0 }
    }

    /// The hardware frames context of a hardware picture.
    fn frames(&self) -> Option<&sys::AVHWFramesContext> {
        let f = self.frame_ref();
        // SAFETY: a hardware frame's hw_frames_ctx holds an
        // AVHWFramesContext; null for one in memory.
        unsafe {
            f.hw_frames_ctx
                .as_ref()
                .and_then(|b| (b.data as *const sys::AVHWFramesContext).as_ref())
        }
    }

    /// The pool a hardware picture comes from, as an identity: its images
    /// change with it. 0 for a picture in memory.
    pub fn pool(&self) -> usize {
        self.frames()
            .map_or(0, |fc| fc as *const sys::AVHWFramesContext as usize)
    }

    /// A Vulkan picture's frames context, its Vulkan part and its image.
    pub(super) fn vulkan_parts(
        &self,
    ) -> Result<
        (
            *mut sys::AVHWFramesContext,
            &sys::AVVulkanFramesContext,
            *mut sys::AVVkFrame,
        ),
        String,
    > {
        let f = self.frame_ref();
        if f.format != sys::AV_PIX_FMT_VULKAN as c_int {
            return Err("not a Vulkan picture".to_owned());
        }
        let fc = self.frames().ok_or("a Vulkan picture without frames")?;
        let image = f.data[0] as *mut sys::AVVkFrame;
        // SAFETY: a Vulkan frames context's hwctx is its
        // AVVulkanFramesContext, and a Vulkan frame's data[0] its AVVkFrame;
        // both live as long as the picture.
        let vk = unsafe { (fc.hwctx as *const sys::AVVulkanFramesContext).as_ref() }
            .ok_or("a Vulkan picture without its frames context")?;
        if image.is_null() {
            return Err("a Vulkan picture without its image".to_owned());
        }
        Ok((fc as *const sys::AVHWFramesContext as *mut _, vk, image))
    }

    /// The size of the surface behind a hardware picture (the coded size,
    /// at least the picture's); the picture's own size for one in memory.
    pub fn surface_size(&self) -> (u32, u32) {
        match self.frames() {
            Some(fc) => (fc.width.max(0) as u32, fc.height.max(0) as u32),
            None => self.size(),
        }
    }

    /// A hardware picture's planes copied to system memory.
    pub fn read_back(&self) -> Result<Picture, String> {
        // SAFETY: a fresh frame FFmpeg fills from the valid source; freed
        // by the returned Picture's Drop on every path.
        unsafe {
            let out = Picture(sys::av_frame_alloc());
            if out.0.is_null() {
                return Err("FFmpeg allocation failed".to_owned());
            }
            let r = sys::av_hwframe_transfer_data(out.0, self.0, 0);
            if r < 0 {
                return Err(format!("hwframe_transfer_data {r}"));
            }
            Ok(out)
        }
    }

    /// A hardware picture exported as DRM PRIME dma-bufs, read-only. The
    /// export waits until the decoder has written the surface (VAAPI syncs
    /// it first).
    pub fn map_drm(&self) -> Result<Drm, String> {
        // SAFETY: a fresh frame of format DRM_PRIME that FFmpeg maps the
        // valid source into; it keeps a reference to the source and closes
        // its dma-buf fds when freed by Drm's Drop.
        unsafe {
            let out = Drm(sys::av_frame_alloc());
            if out.0.is_null() {
                return Err("FFmpeg allocation failed".to_owned());
            }
            (*out.0).format = sys::AV_PIX_FMT_DRM_PRIME as c_int;
            let r = sys::av_hwframe_map(out.0, self.0, sys::AV_HWFRAME_MAP_READ as c_int);
            if r < 0 {
                return Err(format!("hwframe_map to DRM PRIME {r}"));
            }
            Ok(out)
        }
    }
}

impl Decoded for Picture {
    fn frame(&self) -> Frame {
        match self.frame_ref().format {
            x if x == sys::AV_PIX_FMT_VAAPI as c_int => Frame::Vaapi,
            x if x == sys::AV_PIX_FMT_VULKAN as c_int => Frame::Vulkan,
            x if x == sys::AV_PIX_FMT_NV12 as c_int => Frame::Memory(Layout::Nv12),
            x if x == sys::AV_PIX_FMT_YUV420P as c_int
                || x == sys::AV_PIX_FMT_YUVJ420P as c_int =>
            {
                Frame::Memory(Layout::Yuv420)
            }
            _ => Frame::Unusable,
        }
    }

    fn size(&self) -> (u32, u32) {
        let f = self.frame_ref();
        (f.width.max(0) as u32, f.height.max(0) as u32)
    }

    fn read_back(&self) -> Result<Picture, String> {
        Picture::read_back(self)
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: owned, freed once.
        unsafe { sys::av_frame_free(&mut self.0) };
    }
}

/// A picture mapped to DRM PRIME: its dma-buf fds stay open until this is
/// dropped.
pub struct Drm(*mut sys::AVFrame);

impl Drm {
    /// The export as FFmpeg describes it; counts beyond FFmpeg's own
    /// arrays are refused.
    pub fn desc(&self) -> Result<DrmDesc, String> {
        // SAFETY: a mapped DRM_PRIME frame's data[0] holds an
        // AVDRMFrameDescriptor for the frame's life; the counts are checked
        // against the arrays before any entry is read.
        let d = unsafe {
            match ((*self.0).data[0] as *const sys::AVDRMFrameDescriptor).as_ref() {
                Some(d) => d,
                None => return Err("no DRM descriptor".to_owned()),
            }
        };
        let bounded = |n: c_int, max: usize| usize::try_from(n).ok().filter(|n| *n <= max);
        let Some(nb_objects) = bounded(d.nb_objects, d.objects.len()) else {
            return Err(format!("{} DRM objects", d.nb_objects));
        };
        let Some(nb_layers) = bounded(d.nb_layers, d.layers.len()) else {
            return Err(format!("{} DRM layers", d.nb_layers));
        };
        let objects = d.objects[..nb_objects]
            .iter()
            .map(|o| DrmObject {
                fd: o.fd,
                modifier: o.format_modifier,
            })
            .collect();
        let mut layers = Vec::with_capacity(nb_layers);
        for l in &d.layers[..nb_layers] {
            let Some(nb_planes) = bounded(l.nb_planes, l.planes.len()) else {
                return Err(format!("{} planes in a DRM layer", l.nb_planes));
            };
            let mut planes = Vec::with_capacity(nb_planes);
            for p in &l.planes[..nb_planes] {
                let (Ok(object), Ok(offset), Ok(pitch)) = (
                    usize::try_from(p.object_index),
                    u32::try_from(p.offset),
                    u32::try_from(p.pitch),
                ) else {
                    return Err("a DRM plane out of range".to_owned());
                };
                planes.push(DrmPlane {
                    object,
                    offset,
                    pitch,
                });
            }
            layers.push(DrmLayer {
                format: l.format,
                planes,
            });
        }
        Ok(DrmDesc { objects, layers })
    }
}

impl Drop for Drm {
    fn drop(&mut self) {
        // SAFETY: owned, freed once; this unmaps and closes the fds.
        unsafe { sys::av_frame_free(&mut self.0) };
    }
}

/// Opus' longest frame: 120 ms at 48 kHz, in samples per channel.
const OPUS_MAX_FRAME: i32 = 5760;

/// An Opus multistream decoder with the channel count and frame size it was
/// made for: every decode is bounded by them, never by the caller.
pub struct Opus {
    dec: *mut sys::OpusMSDecoder,
    channels: usize,
    frame: usize,
}

// SAFETY: used by one thread at a time (the library's audio thread, behind
// a lock).
unsafe impl Send for Opus {}

impl Opus {
    /// Refuses a configuration with more channels than its mapping holds
    /// (libopus reads one mapping entry per channel) or a frame Opus does
    /// not have.
    pub fn new(c: &OpusConfig) -> Result<Opus, String> {
        if c.channels < 1 || c.channels as usize > c.mapping.len() {
            return Err(format!("opus: {} channels", c.channels));
        }
        if !(1..=OPUS_MAX_FRAME).contains(&c.samples_per_frame) {
            return Err(format!("opus: {} samples per frame", c.samples_per_frame));
        }
        let mut err = 0;
        // SAFETY: plain values and the mapping array, of which libopus reads
        // `channels` entries, checked above.
        let dec = unsafe {
            sys::opus_multistream_decoder_create(
                c.rate,
                c.channels,
                c.streams,
                c.coupled,
                c.mapping.as_ptr(),
                &mut err,
            )
        };
        if dec.is_null() {
            return Err(format!("opus decoder ({err})"));
        }
        Ok(Opus {
            dec,
            channels: c.channels as usize,
            frame: c.samples_per_frame as usize,
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Samples a decode needs room for: one frame of every channel.
    pub fn buffer_len(&self) -> usize {
        self.frame * self.channels
    }

    /// Decodes a packet, or conceals a lost one (`None`), into `pcm`,
    /// interleaved; samples per channel. A `pcm` shorter than
    /// [`buffer_len`](Opus::buffer_len) is refused before libopus sees it.
    pub fn decode(&mut self, packet: Option<&[u8]>, pcm: &mut [i16]) -> Result<usize, String> {
        if pcm.len() < self.buffer_len() {
            return Err(format!(
                "opus: room for {} samples, {} needed",
                pcm.len(),
                self.buffer_len()
            ));
        }
        let (data, len) = match packet {
            None => (null(), 0),
            Some(p) => match i32::try_from(p.len()) {
                Ok(len) => (p.as_ptr(), len),
                Err(_) => return Err("opus: packet too large".to_owned()),
            },
        };
        // SAFETY: `pcm` holds `frame` samples of each of the decoder's
        // channels (checked above); `data` holds `len` bytes or is null.
        let n = unsafe {
            sys::opus_multistream_decode(
                self.dec,
                data,
                len,
                pcm.as_mut_ptr(),
                self.frame as c_int,
                0,
            )
        };
        if n < 0 {
            Err(format!("opus decode failed ({n})"))
        } else {
            Ok(n as usize)
        }
    }
}

impl Drop for Opus {
    fn drop(&mut self) {
        // SAFETY: owned, freed once.
        unsafe { sys::opus_multistream_decoder_destroy(self.dec) };
    }
}

pub(super) fn codec_id(codec: Codec) -> sys::AVCodecID {
    match codec {
        Codec::H264 => sys::AV_CODEC_ID_H264,
        Codec::Hevc => sys::AV_CODEC_ID_HEVC,
        Codec::Av1 => sys::AV_CODEC_ID_AV1,
    }
}

/// Silences FFmpeg below warnings; its log goes to stderr.
pub fn quiet_ffmpeg() {
    // SAFETY: sets a level.
    unsafe { sys::av_log_set_level(sys::AV_LOG_WARNING as c_int) };
}

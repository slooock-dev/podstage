//! HDR: a stream in 10 bit whose pictures are PQ or BT.709, each as the host
//! says. One path shows it: Vulkan Video into SDL's Vulkan renderer with an
//! extended-range output. Nothing stands in for it: on any other path the
//! colours are wrong without an error, so a stream that loses it ends.

use podstage_sdlui::sdl3;

use crate::events::Codec;
use crate::ffi::{self, consts};
use crate::present::{self, Plan};
use crate::video::{Ffmpeg, Kind, Open, shows};

/// A grey HEVC key frame of 256x256, Main 10 with PQ and BT.2020, as
/// `libx265` writes it.
pub const HEVC_PICTURE: &[u8] = &[
    0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00,
    0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x3c, 0x92, 0x80, 0x90, 0x00, 0x00, 0x00, 0x01,
    0x42, 0x01, 0x01, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03,
    0x00, 0x3c, 0xa0, 0x08, 0x08, 0x04, 0x04, 0xd9, 0x64, 0xa9, 0x24, 0xca, 0xf0, 0x16, 0xa1, 0x22,
    0x01, 0x20, 0x80, 0x00, 0x00, 0x03, 0x00, 0x80, 0x00, 0x00, 0x03, 0x00, 0x84, 0x00, 0x00, 0x00,
    0x01, 0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40, 0x00, 0x00, 0x01, 0x28, 0x01, 0xaf, 0x13, 0x21,
    0x60, 0x83, 0x40, 0xe6, 0x68, 0xe3, 0xff, 0x1c, 0xfc, 0x7f, 0x64, 0x02, 0xd5, 0x89, 0x8e, 0xda,
    0xef, 0x80, 0x43, 0xc0, 0xa5, 0xef, 0x72, 0xb8, 0x05, 0xc0, 0x1f, 0x24, 0x5c, 0x93, 0x02, 0x84,
    0x2a, 0x40, 0x0b, 0x48, 0x87, 0x00, 0x00, 0x03, 0x00, 0x26, 0xa0,
];

/// The same in AV1, as `libaom-av1` writes it.
pub const AV1_PICTURE: &[u8] = &[
    0x12, 0x00, 0x0a, 0x0e, 0x00, 0x00, 0x00, 0x03, 0xbf, 0xff, 0xf9, 0xf5, 0xf3, 0xa1, 0x22, 0x01,
    0x20, 0x80, 0x32, 0x13, 0x10, 0x00, 0x94, 0x00, 0x00, 0x00, 0xa0, 0x00, 0x00, 0x80, 0x01, 0xa0,
    0xc6, 0x90, 0x1c, 0x5c, 0x84, 0x18, 0x87,
];

/// The white of SDR content in an HDR picture, in cd/m² (BT.2408).
const WHITE: u32 = 203;
/// The brightest an HDR picture gets where the host does not say.
const PEAK: u32 = 1000;

/// What the samples of a picture mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub ten_bit: bool,
    /// PQ with BT.2020; else BT.709.
    pub pq: bool,
}

impl Color {
    pub const SDR: Color = Color {
        ten_bit: false,
        pq: false,
    };
}

/// The brightest of the stream's PQ pictures in cd/m², from the host's two
/// figures (0: not said): what the content holds at most and what its
/// mastering display shows at most.
pub fn peak(content: u16, display: u16) -> u32 {
    let said = [content, display].into_iter().filter(|nits| *nits != 0);
    said.min()
        .map_or(PEAK, |nits| u32::from(nits).clamp(WHITE, 10_000))
}

/// What SDL maps a PQ picture down from: its brightest over the white.
pub fn headroom(peak: u32) -> f32 {
    peak as f32 / WHITE as f32
}

/// The codecs Vulkan Video decodes at 10 bit here, AV1 before HEVC. Whether
/// a GPU does shows only with a picture.
pub fn codecs<O: Open>(open: &O) -> Vec<Codec> {
    [(Codec::Av1, AV1_PICTURE), (Codec::Hevc, HEVC_PICTURE)]
        .into_iter()
        .filter(|(codec, picture)| shows(open, *codec, Kind::Vulkan, picture))
        .map(|(codec, _)| codec)
        .collect()
}

/// The `VIDEO_FORMAT_*` of an HDR stream: the 10 bit ones that `able`
/// names and the host's mask has, of the `chosen` codec alone where it is
/// among them. Never an 8 bit one: the host would read the session's PQ
/// picture as sRGB. 0: no stream.
pub fn formats(chosen: Option<Codec>, able: &[Codec], host: u32) -> i32 {
    let both = |codec: &Codec| codec.hdr_bit().is_some_and(|bit| host & bit != 0);
    let both: Vec<Codec> = able.iter().copied().filter(both).collect();
    let chosen = chosen.filter(|codec| both.contains(codec));
    both.into_iter()
        .filter(|codec| chosen.is_none_or(|chosen| chosen == *codec))
        .fold(0, |bits, codec| {
            bits | match codec {
                Codec::H264 => 0,
                Codec::Hevc => consts::VIDEO_H265_MAIN10,
                Codec::Av1 => consts::VIDEO_AV1_MAIN10,
            }
        })
}

/// The codecs this device shows in HDR, tried on a window that is never
/// shown; none, with the reason on stderr, where its output does not open.
pub fn check() -> Vec<Codec> {
    tried().unwrap_or_else(|e| {
        eprintln!("podstage-play: no HDR: {e}");
        Vec::new()
    })
}

fn tried() -> Result<Vec<Codec>, String> {
    let s = |e: &dyn std::fmt::Display| e.to_string();
    if present::named() {
        return Err("SDL_RENDER_DRIVER names a renderer".to_owned());
    }
    ffi::quiet_ffmpeg();
    let sdl = sdl3::init().map_err(|e| s(&e))?;
    let video = sdl.video().map_err(|e| s(&e))?;
    let device = present::vulkan_device(true)?;
    let plans = [Plan::Hdr];
    let mut window = video.window("podstage", 640, 360);
    window.hidden();
    present::prepare(&mut window, &plans);
    let window = window.build().map_err(|e| s(&e))?;
    // Its fields go in their order: the renderer before its surface.
    let _opened = present::open(window, &plans, Some(&device))?;
    Ok(codecs(&Ffmpeg {
        vulkan: device.try_clone(),
        hdr: true,
        ..Ffmpeg::default()
    }))
}

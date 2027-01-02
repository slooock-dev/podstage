//! Decoding with a fallback order.

use std::ffi::CStr;
use std::sync::Arc;

use podstage_proto::api::SCM_AV1_MAIN8;

use crate::events::Codec;
use crate::ffi::{AvDecoder, Device, Picture};
use crate::present::{Decoded, Route};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Vaapi,
    Vulkan,
    Software,
}

impl Kind {
    /// Tried in this order; the first that opens decodes.
    pub const ORDER: [Kind; 3] = [Kind::Vaapi, Kind::Vulkan, Kind::Software];

    /// Whether this kind decodes `codec` cleanly across a reference frame
    /// invalidation, as moonlight-qt decides for the same FFmpeg decoder.
    /// H.264 is a no: moonlight-qt announces it for none of these decoders,
    /// and a wrong yes shows as silent picture corruption after a loss.
    pub fn invalidates(self, codec: Codec) -> bool {
        match codec {
            Codec::H264 => false,
            Codec::Hevc | Codec::Av1 => true,
        }
    }
}

/// The FFmpeg decoder a kind opens by name; `None`: FFmpeg's choice for the
/// codec. That choice for AV1 is libdav1d, which has no hardware config, so
/// hardware takes FFmpeg's own decoder.
pub fn decoder_name(codec: Codec, kind: Kind) -> Option<&'static CStr> {
    match (codec, kind) {
        (Codec::Av1, Kind::Vaapi | Kind::Vulkan) => Some(c"av1"),
        _ => None,
    }
}

/// The codecs whose losses the connection may ask to repair by reference
/// frame invalidation. The connection announces it before the decoder opens
/// and keeps it when a kind gives way, so every kind has to take it.
pub fn invalidation_codecs() -> impl Iterator<Item = Codec> {
    [Codec::H264, Codec::Hevc, Codec::Av1]
        .into_iter()
        .filter(|&codec| Kind::ORDER.iter().all(|kind| kind.invalidates(codec)))
}

/// A grey AV1 key frame of 256x256, 8 bit, as `libaom-av1` writes it.
pub const AV1_PICTURE: &[u8] = &[
    0x12, 0x00, 0x0a, 0x0b, 0x00, 0x00, 0x00, 0x03, 0xbf, 0xff, 0xf9, 0xf5, 0xf3, 0x00, 0x80, 0x32,
    0x14, 0x10, 0x00, 0x90, 0x00, 0x00, 0x00, 0xa0, 0x00, 0x00, 0x80, 0x01, 0xb5, 0x48, 0x86, 0xd4,
    0x9e, 0x42, 0x0c, 0x43, 0x80,
];

/// The codec Automatic takes before its usual ones: AV1, which shows more at
/// the same bitrate, where the host's mask `host` has it (it names hardware
/// encoders only) and a hardware decoder here shows [`AV1_PICTURE`]. Whether
/// a GPU decodes AV1 shows only with a picture, and software is too slow for
/// it on a small device.
pub fn automatic<O: Open>(open: &O, host: u32) -> Option<Codec> {
    let hardware = || {
        [Kind::Vaapi, Kind::Vulkan]
            .iter()
            .any(|&kind| shows(open, Codec::Av1, kind, AV1_PICTURE))
    };
    (host & SCM_AV1_MAIN8 != 0 && hardware()).then_some(Codec::Av1)
}

/// Whether a decoder of `kind` opens and decodes the key frame `picture`.
pub fn shows<O: Open>(open: &O, codec: Codec, kind: Kind, picture: &[u8]) -> bool {
    open.open(codec, kind)
        .is_ok_and(|mut d| matches!(d.decode(&mut picture.to_vec(), true), Ok(Some(_))))
}

/// Units in a row a decoder may fail before the next kind takes over. A
/// decoder that yields a picture between failures keeps its place: the
/// failures were network loss. A hardware decoder of AV1 gives way at once
/// when it refuses the stream before its first picture: whether the GPU
/// decodes AV1 shows only there.
pub const GIVE_WAY_AFTER: u32 = 30;

/// `AVERROR(ENOSYS)`: FFmpeg's av1 decoder returns it for a key frame the
/// GPU has no decoder for.
const AVERROR_REFUSED: i32 = -38;

/// Why a unit failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    /// The decoder does not take this stream at all.
    pub refused: bool,
}

impl Failure {
    /// The failure behind `avcodec_send_packet`'s code.
    pub fn send_packet(code: i32) -> Failure {
        Failure {
            text: format!("send_packet {code}"),
            refused: code == AVERROR_REFUSED,
        }
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Failure {
        Failure {
            text,
            refused: false,
        }
    }
}

pub trait Decode {
    type Picture;
    /// `data` may grow (FFmpeg's zeroed padding).
    fn decode(&mut self, data: &mut Vec<u8>, idr: bool) -> Result<Option<Self::Picture>, Failure>;
}

pub trait Open {
    type Decoder: Decode;
    fn open(&self, codec: Codec, kind: Kind) -> Result<Self::Decoder, String>;
}

/// What became of one unit.
pub enum Step<P> {
    Picture(P),
    /// Taken, no picture yet.
    Nothing,
    /// Failed: the next picture needs a key frame.
    NeedIdr,
    /// The last kind failed [`GIVE_WAY_AFTER`] times: nothing decodes this
    /// stream.
    Exhausted(String),
}

/// The decoder of the stream and the kinds after it.
pub struct Chain<O: Open> {
    open: O,
    codec: Codec,
    at: usize,
    decoder: O::Decoder,
    failures: u32,
    /// This decoder has yielded a picture.
    pictured: bool,
    last_error: String,
}

impl<O: Open> Chain<O> {
    /// The first kind of [`Kind::ORDER`] that opens; `None` if none does.
    pub fn new(open: O, codec: Codec) -> Option<Chain<O>> {
        let (at, decoder) = first(&open, codec, 0)?;
        Some(Chain {
            open,
            codec,
            at,
            decoder,
            failures: 0,
            pictured: false,
            last_error: String::new(),
        })
    }

    pub fn kind(&self) -> Kind {
        Kind::ORDER[self.at]
    }

    pub fn submit(
        &mut self,
        data: &mut Vec<u8>,
        idr: bool,
    ) -> Step<<O::Decoder as Decode>::Picture> {
        let refused = match self.decoder.decode(data, idr) {
            Ok(Some(p)) => {
                self.failures = 0;
                self.pictured = true;
                return Step::Picture(p);
            }
            // Neither a failure nor a success: a decoder that yields nothing
            // without an error keeps its count.
            Ok(None) => return Step::Nothing,
            Err(e) => {
                self.last_error = e.text;
                e.refused
            }
        };
        self.failures += 1;
        let unsupported =
            refused && !self.pictured && self.codec == Codec::Av1 && self.kind() != Kind::Software;
        if self.failures < GIVE_WAY_AFTER && !unsupported {
            return Step::NeedIdr;
        }
        eprintln!(
            "podstage-play: {:?} gives way after {} failures: {}",
            self.kind(),
            self.failures,
            self.last_error
        );
        match first(&self.open, self.codec, self.at + 1) {
            Some((at, decoder)) => {
                (self.at, self.decoder, self.failures) = (at, decoder, 0);
                self.pictured = false;
                eprintln!("podstage-play: {:?} on {:?}", self.codec, self.kind());
                Step::NeedIdr
            }
            None => Step::Exhausted(format!(
                "no decoder decodes the {:?} stream: {}",
                self.codec, self.last_error
            )),
        }
    }
}

fn first<O: Open>(open: &O, codec: Codec, from: usize) -> Option<(usize, O::Decoder)> {
    (from..Kind::ORDER.len()).find_map(|at| {
        let kind = Kind::ORDER[at];
        open.open(codec, kind)
            .inspect_err(|e| eprintln!("podstage-play: {kind:?}: {e}"))
            .ok()
            .map(|d| (at, d))
    })
}

/// A decoder that reads a hardware picture back to system memory when the
/// presenter would copy it ([`Route::copies`]). It runs on the decoding
/// thread: the copy stays off the main loop and counts in the decode time
/// the stats line shows.
pub struct Reading<D> {
    decoder: D,
    route: Arc<Route>,
}

impl<D> Reading<D> {
    pub fn new(decoder: D, route: Arc<Route>) -> Reading<D> {
        Reading { decoder, route }
    }
}

impl<D: Decode> Decode for Reading<D>
where
    D::Picture: Decoded,
{
    type Picture = D::Picture;
    fn decode(&mut self, data: &mut Vec<u8>, idr: bool) -> Result<Option<D::Picture>, Failure> {
        match self.decoder.decode(data, idr)? {
            Some(p) if self.route.copies(p.frame()) => Ok(Some(p.read_back()?)),
            other => Ok(other),
        }
    }
}

/// FFmpeg decoders. `vaapi`, `vulkan`: the devices they decode on, the ones
/// the presenter probed and draws with; without one a decoder opens its
/// own. `route`: the presenter's, which says what the decoders read back.
/// `hdr`: Vulkan alone opens ([`crate::hdr`]).
#[derive(Default)]
pub struct Ffmpeg {
    pub vaapi: Option<Device>,
    pub vulkan: Option<Device>,
    pub hdr: bool,
    pub route: Arc<Route>,
}

impl Ffmpeg {
    /// Decoders on the same devices; a device whose reference cannot be
    /// taken (out of memory) is left to the decoder to open.
    pub fn share(&self) -> Ffmpeg {
        Ffmpeg {
            vaapi: self.vaapi.as_ref().and_then(Device::try_clone),
            vulkan: self.vulkan.as_ref().and_then(Device::try_clone),
            hdr: self.hdr,
            route: self.route.clone(),
        }
    }
}

impl Open for Ffmpeg {
    type Decoder = Reading<AvDecoder>;
    fn open(&self, codec: Codec, kind: Kind) -> Result<Reading<AvDecoder>, String> {
        if self.hdr && kind != Kind::Vulkan {
            return Err("not for HDR".to_owned());
        }
        let device = match kind {
            Kind::Vaapi => self.vaapi.as_ref(),
            Kind::Vulkan => self.vulkan.as_ref(),
            Kind::Software => None,
        };
        AvDecoder::open(codec, kind, device).map(|d| Reading::new(d, self.route.clone()))
    }
}

impl Decode for AvDecoder {
    type Picture = Picture;
    fn decode(&mut self, data: &mut Vec<u8>, idr: bool) -> Result<Option<Picture>, Failure> {
        AvDecoder::decode(self, data, idr)
    }
}

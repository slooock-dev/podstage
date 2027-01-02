//! The stream settings of a host (F-RMT-09), kept per host in `client.json`
//! and applied from the next connection: resolution and frame rate as the
//! mode the client asks of the host, bitrate and whether the host may lower
//! it, codec, audio channels and V-Sync as `podstage-play`'s arguments; HDR
//! as what the ticket asks. The defaults add one of the arguments,
//! `--adaptive-bitrate`: the device's mode, its automatic bitrate, the
//! automatic codec, stereo and no V-Sync are the player's own.

use podstage_proto::api::{BITRATE_KBPS, StreamMode, default_bitrate_kbps};
use podstage_proto::stream::PlayCodec;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    /// The device's.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "800p")]
    P800,
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "1440p")]
    P1440,
    #[serde(rename = "2160p")]
    P2160,
}

impl Resolution {
    pub const ALL: [Resolution; 6] = [
        Resolution::Auto,
        Resolution::P720,
        Resolution::P800,
        Resolution::P1080,
        Resolution::P1440,
        Resolution::P2160,
    ];

    /// Width and height; none for the device's.
    pub fn size(self) -> Option<(u32, u32)> {
        match self {
            Resolution::Auto => None,
            Resolution::P720 => Some((1280, 720)),
            Resolution::P800 => Some((1280, 800)),
            Resolution::P1080 => Some((1920, 1080)),
            Resolution::P1440 => Some((2560, 1440)),
            Resolution::P2160 => Some((3840, 2160)),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    /// The device's.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "30")]
    F30,
    #[serde(rename = "60")]
    F60,
    #[serde(rename = "90")]
    F90,
    #[serde(rename = "120")]
    F120,
}

impl FrameRate {
    pub const ALL: [FrameRate; 5] = [
        FrameRate::Auto,
        FrameRate::F30,
        FrameRate::F60,
        FrameRate::F90,
        FrameRate::F120,
    ];

    /// Frames per second; none for the device's.
    pub fn fps(self) -> Option<u32> {
        match self {
            FrameRate::Auto => None,
            FrameRate::F30 => Some(30),
            FrameRate::F60 => Some(60),
            FrameRate::F90 => Some(90),
            FrameRate::F120 => Some(120),
        }
    }
}

/// The video codec; the names are `podstage-play`'s `--codec` values and
/// those of its `decoders` line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    /// The library's choice among what both sides do.
    #[default]
    Auto,
    H264,
    Hevc,
    Av1,
}

impl Codec {
    /// The one codec asked; none for Automatic.
    pub fn fixed(self) -> Option<PlayCodec> {
        match self {
            Codec::Auto => None,
            Codec::H264 => Some(PlayCodec::H264),
            Codec::Hevc => Some(PlayCodec::Hevc),
            Codec::Av1 => Some(PlayCodec::Av1),
        }
    }

    /// The host's mask bit of this codec. Automatic needs none.
    fn host_bit(self) -> u32 {
        self.fixed().map_or(0, PlayCodec::host_bit)
    }

    pub fn name(self) -> &'static str {
        self.fixed().map_or("auto", PlayCodec::name)
    }

    /// The codec's name in the texts; none is shown for Automatic.
    pub fn label(self) -> &'static str {
        match self {
            Codec::Auto => "auto",
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        }
    }

    /// A name of a `decoders` line; none for another.
    pub fn of_name(name: &str) -> Option<Codec> {
        [Codec::H264, Codec::Hevc, Codec::Av1]
            .into_iter()
            .find(|c| c.name() == name)
    }
}

pub use podstage_proto::stream::AudioLayout as Audio;

/// A value this build does not know (a newer client wrote it) is the
/// field's default, so it costs that field alone.
fn or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

/// The settings of one host. Every field has its default when a file
/// leaves it out, so the file of an older client loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamSettings {
    #[serde(deserialize_with = "or_default")]
    pub resolution: Resolution,
    #[serde(deserialize_with = "or_default")]
    pub fps: FrameRate,
    /// Mbit/s, 1 to 150; none: [`auto_bitrate_mbps`].
    pub bitrate_mbps: Option<u32>,
    /// The host may go below the bitrate on a bad network.
    pub adaptive_bitrate: bool,
    #[serde(deserialize_with = "or_default")]
    pub codec: Codec,
    #[serde(deserialize_with = "or_default")]
    pub audio: Audio,
    pub vsync: bool,
    /// The stream is HDR where the screen, the codec and the host do it.
    pub hdr: bool,
    /// The host's codecs as its last ticket named them (the GameStream
    /// `ServerCodecModeSupport` mask): learned, not chosen; 0 before the
    /// first stream.
    pub host_codecs: u32,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            resolution: Resolution::default(),
            fps: FrameRate::default(),
            bitrate_mbps: None,
            // Where the line carries the stream it changes nothing; on a
            // narrow one the picture breaks up for good without it.
            adaptive_bitrate: true,
            codec: Codec::default(),
            audio: Audio::default(),
            vsync: false,
            hdr: false,
            host_codecs: 0,
        }
    }
}

/// A row of the Stream screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Resolution,
    FrameRate,
    Bitrate,
    AdaptiveBitrate,
    Codec,
    Hdr,
    Audio,
    VSync,
}

impl Field {
    pub const ALL: [Field; 8] = [
        Field::Resolution,
        Field::FrameRate,
        Field::Bitrate,
        Field::AdaptiveBitrate,
        Field::Codec,
        Field::Hdr,
        Field::Audio,
        Field::VSync,
    ];

    /// The rows in their order; HDR's only where this screen and the host
    /// have it (`hdr`).
    pub fn shown(hdr: bool) -> Vec<Field> {
        Field::ALL
            .into_iter()
            .filter(|field| hdr || *field != Field::Hdr)
            .collect()
    }
}

/// How a value moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shift {
    /// Left: the value before, none past the first.
    Back,
    /// Right: the value after, none past the last.
    On,
    /// Confirm: a choice steps on and wraps around; the bitrate returns to
    /// Automatic, or leaves it at its value.
    Press,
}

/// The whole Mbit/s of the bitrate range.
fn mbps_range() -> (u32, u32) {
    (BITRATE_KBPS.start() / 1000, BITRATE_KBPS.end() / 1000)
}

/// The automatic bitrate at `mode`, whole Mbit/s.
pub fn auto_bitrate_mbps(mode: &StreamMode) -> u32 {
    default_bitrate_kbps(mode.width, mode.height, mode.fps) / 1000
}

/// A display's refresh rate as the stream asks it: whole frames per second,
/// and the exact thousandths where they differ. SDL's fraction
/// (`numerator` over `denominator`) before its rounded `refresh_rate`;
/// (0, none) for a display that names none.
pub fn display_rate(numerator: i32, denominator: i32, refresh_rate: f32) -> (u32, Option<u32>) {
    let millihz = if numerator > 0 && denominator > 0 {
        let (n, d) = (i64::from(numerator), i64::from(denominator));
        (n * 1000 + d / 2) / d
    } else {
        (f64::from(refresh_rate) * 1000.0).round() as i64
    };
    let Ok(millihz @ 1_000..=1_000_000) = u32::try_from(millihz) else {
        return (0, None);
    };
    let fps = (millihz + 500) / 1000;
    (fps, (millihz != fps * 1000).then_some(millihz))
}

/// One side of a display's size in pixels: `points` as SDL names it, times the
/// display's pixel density. The product is off by up to half a pixel for each
/// point the desktop rounded, so the nearest even number is taken. None for a
/// size that is no number of pixels.
pub fn display_pixels(points: i32, density: f32) -> Option<u32> {
    if !density.is_finite() || density <= 0.0 || density == 1.0 {
        return u32::try_from(points).ok();
    }
    let pixels = (f64::from(points) * f64::from(density) / 2.0).round() * 2.0;
    (1.0..=65_536.0).contains(&pixels).then_some(pixels as u32)
}

/// The codecs the Stream screen offers: Automatic, then each one the
/// device's `podstage-play` decodes (`device`) and the host's last ticket
/// named (`host_codecs`, 0 while none came). A choice the host cannot
/// encode would fall back to Automatic at the connect; one the device
/// cannot decode would end the stream with exit 3.
pub fn offered_codecs(device: &[Codec], host_codecs: u32) -> Vec<Codec> {
    let mut offered = vec![Codec::Auto];
    offered.extend(
        [Codec::H264, Codec::Hevc, Codec::Av1]
            .into_iter()
            .filter(|c| device.contains(c) && host_codecs & c.host_bit() != 0),
    );
    offered
}

/// The codec a stream with `stored` uses among `offered`
/// ([`offered_codecs`]): `stored` where offered, else the one Automatic
/// takes of them (HEVC, then H.264, then AV1), Automatic where none is
/// offered. `podstage-play` falls back the same way, and takes AV1 first
/// where it finds hardware for it, which only the stream tells.
pub fn used_codec(stored: Codec, offered: &[Codec]) -> Codec {
    if offered.contains(&stored) {
        return stored;
    }
    [Codec::Hevc, Codec::H264, Codec::Av1]
        .into_iter()
        .find(|c| offered.contains(c))
        .unwrap_or_default()
}

/// Whether the host named its codecs and the device's decoders (`device`,
/// empty when unknown) decode none of them: no stream can show a picture.
pub fn no_common_codec(device: &[Codec], host_codecs: u32) -> bool {
    !device.is_empty() && host_codecs != 0 && offered_codecs(device, host_codecs).len() == 1
}

/// `current` moved by `by` in `list`; a value not in it moves to the first.
fn step<T: Copy + PartialEq>(list: &[T], current: T, by: Shift) -> T {
    let Some(at) = list.iter().position(|v| *v == current) else {
        return list.first().copied().unwrap_or(current);
    };
    let last = list.len() - 1;
    let to = match by {
        Shift::Back => at.saturating_sub(1),
        Shift::On => (at + 1).min(last),
        Shift::Press if at == last => 0,
        Shift::Press => at + 1,
    };
    list[to]
}

/// The bitrate after `by`: 1 Mbit/s steps up to 10, 5 above, to 150;
/// Automatic lies below 1 and is left at its value `auto`.
fn bitrate_after(current: Option<u32>, auto: u32, by: Shift) -> Option<u32> {
    let (low, high) = mbps_range();
    match (current.map(|v| v.clamp(low, high)), by) {
        (None, Shift::Back) => None,
        (None, Shift::On | Shift::Press) => Some(auto.clamp(low, high)),
        (Some(_), Shift::Press) => None,
        (Some(v), Shift::Back) if v <= low => None,
        (Some(v), Shift::Back) if v <= 10 => Some(v - 1),
        (Some(v), Shift::Back) if v % 5 == 0 => Some(v - 5),
        (Some(v), Shift::Back) => Some(v / 5 * 5),
        (Some(v), Shift::On) if v < 10 => Some(v + 1),
        (Some(v), Shift::On) => Some((v / 5 * 5 + 5).min(high)),
    }
}

impl StreamSettings {
    /// The mode asked of the host: the device's where Automatic.
    pub fn mode(&self, device: &StreamMode) -> StreamMode {
        let (width, height) = self
            .resolution
            .size()
            .unwrap_or((device.width, device.height));
        StreamMode {
            width,
            height,
            fps: self.fps.fps().unwrap_or(device.fps),
        }
    }

    /// The exact rate of [`Self::mode`]: the device's where the frame rate
    /// is Automatic, none for a chosen one.
    pub fn fps_millihz(&self, device: Option<u32>) -> Option<u32> {
        device.filter(|_| self.fps.fps().is_none())
    }

    /// The mode of the next stream to a device of mode `device`: a
    /// `running` stream resumes with its own, else the asked one.
    pub fn next_mode(&self, device: &StreamMode, running: Option<&StreamMode>) -> StreamMode {
        running.cloned().unwrap_or_else(|| self.mode(device))
    }

    /// The bitrate of a stream of `mode`, Mbit/s: the chosen one, else
    /// the automatic one for `mode`.
    pub fn bitrate_mbps_for(&self, mode: &StreamMode) -> u32 {
        let (low, high) = mbps_range();
        self.bitrate_mbps
            .map_or_else(|| auto_bitrate_mbps(mode), |v| v.clamp(low, high))
    }

    /// `podstage-play`'s arguments beyond the ticket. A default adds none but
    /// `--adaptive-bitrate`: the automatic bitrate for the ticket's mode is
    /// the player's own.
    pub fn play_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(mbps) = self.bitrate_mbps {
            let (low, high) = mbps_range();
            args.extend([
                "--bitrate".to_owned(),
                (mbps.clamp(low, high) * 1000).to_string(),
            ]);
        }
        if self.adaptive_bitrate {
            args.push("--adaptive-bitrate".to_owned());
        }
        if self.codec != Codec::Auto {
            args.extend(["--codec".to_owned(), self.codec.name().to_owned()]);
        }
        if self.audio != Audio::Stereo {
            args.extend(["--audio".to_owned(), self.audio.name().to_owned()]);
        }
        if self.vsync {
            args.push("--vsync".to_owned());
        }
        args
    }

    /// Moves `field` by `by`; `next` is the mode of the next stream
    /// ([`StreamSettings::next_mode`]; for the bitrate Automatic leaves
    /// at), `codecs` what [`offered_codecs`] offers.
    pub fn shift(&mut self, field: Field, by: Shift, next: &StreamMode, codecs: &[Codec]) {
        match field {
            Field::Resolution => self.resolution = step(&Resolution::ALL, self.resolution, by),
            Field::FrameRate => self.fps = step(&FrameRate::ALL, self.fps, by),
            Field::Bitrate => {
                let auto = auto_bitrate_mbps(next);
                self.bitrate_mbps = bitrate_after(self.bitrate_mbps, auto, by);
            }
            Field::AdaptiveBitrate => {
                self.adaptive_bitrate = step(&[false, true], self.adaptive_bitrate, by);
            }
            // A step that leaves the shown codec keeps the stored one.
            Field::Codec => {
                let shown = used_codec(self.codec, codecs);
                let next = step(codecs, shown, by);
                if next != shown {
                    self.codec = next;
                }
            }
            Field::Hdr => self.hdr = step(&[false, true], self.hdr, by),
            Field::Audio => self.audio = step(&Audio::ALL, self.audio, by),
            Field::VSync => self.vsync = step(&[false, true], self.vsync, by),
        }
    }
}

//! The words `podstage-play` and the client share for a native stream: the
//! codecs play decodes and the audio layouts, by their `--codec` and
//! `--audio` values, which are also the names the client stores and play
//! writes on its `decoders` and `connected` lines. A name changed on one
//! side only fails the stream's start or drops a stored choice.

use serde::{Deserialize, Serialize};

use crate::api::{SCM_AV1_MAIN8, SCM_AV1_MAIN10, SCM_H264, SCM_HEVC, SCM_HEVC_MAIN10};

/// Whether `millihz`, thousandths of a frame per second, is an exact form of
/// the rate `fps` within 1 to `max` frames per second: it rounds to `fps`,
/// halves up, as the stream library matches it against the ANNOUNCE.
pub fn exact_fps(fps: u32, millihz: u32, max: u32) -> bool {
    (1000..=max.saturating_mul(1000)).contains(&millihz)
        && millihz.saturating_add(500) / 1000 == fps
}

/// A codec `podstage-play` decodes, 4:2:0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayCodec {
    H264,
    Hevc,
    Av1,
}

impl PlayCodec {
    pub const ALL: [PlayCodec; 3] = [PlayCodec::H264, PlayCodec::Hevc, PlayCodec::Av1];

    pub fn name(self) -> &'static str {
        match self {
            PlayCodec::H264 => "h264",
            PlayCodec::Hevc => "hevc",
            PlayCodec::Av1 => "av1",
        }
    }

    pub fn of_name(name: &str) -> Option<PlayCodec> {
        PlayCodec::ALL.into_iter().find(|c| c.name() == name)
    }

    /// The bit of its 10-bit stream, the only one that carries HDR; H.264
    /// has none here.
    pub fn hdr_bit(self) -> Option<u32> {
        match self {
            PlayCodec::H264 => None,
            PlayCodec::Hevc => Some(SCM_HEVC_MAIN10),
            PlayCodec::Av1 => Some(SCM_AV1_MAIN10),
        }
    }

    /// The codec's 8-bit stream in the host's `ServerCodecModeSupport` mask.
    pub fn host_bit(self) -> u32 {
        match self {
            PlayCodec::H264 => SCM_H264,
            PlayCodec::Hevc => SCM_HEVC,
            PlayCodec::Av1 => SCM_AV1_MAIN8,
        }
    }
}

/// A stream's sound as Moonlight offers it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioLayout {
    #[default]
    #[serde(rename = "stereo")]
    Stereo,
    #[serde(rename = "5.1")]
    Surround51,
    #[serde(rename = "7.1")]
    Surround71,
}

impl AudioLayout {
    pub const ALL: [AudioLayout; 3] = [
        AudioLayout::Stereo,
        AudioLayout::Surround51,
        AudioLayout::Surround71,
    ];

    /// The `--audio` value, also the label.
    pub fn name(self) -> &'static str {
        match self {
            AudioLayout::Stereo => "stereo",
            AudioLayout::Surround51 => "5.1",
            AudioLayout::Surround71 => "7.1",
        }
    }

    pub fn of_name(name: &str) -> Option<AudioLayout> {
        AudioLayout::ALL.into_iter().find(|a| a.name() == name)
    }

    pub fn channels(self) -> u8 {
        match self {
            AudioLayout::Stereo => 2,
            AudioLayout::Surround51 => 6,
            AudioLayout::Surround71 => 8,
        }
    }

    /// The layout of a channel count: 6 and 8 their surround layouts, any
    /// other count stereo.
    pub fn of_channels(channels: u8) -> AudioLayout {
        match channels {
            6 => AudioLayout::Surround51,
            8 => AudioLayout::Surround71,
            _ => AudioLayout::Stereo,
        }
    }

    /// The WAVE channel mask Moonlight sends for the layout.
    pub fn mask(self) -> u32 {
        match self {
            AudioLayout::Stereo => 0x3,
            AudioLayout::Surround51 => 0x3F,
            AudioLayout::Surround71 => 0x63F,
        }
    }
}

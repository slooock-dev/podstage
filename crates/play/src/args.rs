//! The command line: a stream of a ticket with its options, or the
//! `--decoders` question. Every option left out keeps the ticket's stream:
//! Moonlight's bitrate for its mode, the automatic codec, its audio
//! channels, no V-Sync.

use std::ffi::OsString;
use std::path::PathBuf;

use podstage_proto::api::{BITRATE_KBPS, Surface};
use podstage_proto::stream::AudioLayout;

use crate::conn::StreamOptions;
use crate::events::Codec;

pub const USAGE: &str = "usage: podstage-play --ticket FILE [--fullscreen] [--stats] \
[--absolute-mouse] [--surface bigpicture|podstage] [--bitrate KBPS] [--codec auto|h264|hevc|av1] \
[--audio stereo|5.1|7.1] [--vsync], or podstage-play --decoders";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Stream(Args),
    /// Name the codecs this build decodes and exit.
    Decoders,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub ticket: PathBuf,
    pub fullscreen: bool,
    pub stats: bool,
    /// The pointer goes to the host as a position (desktop use), not as
    /// movement (games).
    pub absolute_mouse: bool,
    /// What the session shows, where the caller knows it.
    pub surface: Option<Surface>,
    /// A picture waits for the display's refresh: no tearing, up to one
    /// refresh more latency.
    pub vsync: bool,
    pub options: StreamOptions,
}

fn needs_value(name: &str) -> String {
    format!("{name} needs a value; {USAGE}")
}

/// The text after `name`.
fn value<'a>(it: &mut impl Iterator<Item = &'a OsString>, name: &str) -> Result<&'a str, String> {
    it.next()
        .and_then(|v| v.to_str())
        .ok_or_else(|| needs_value(name))
}

fn bitrate(text: &str) -> Result<u32, String> {
    text.parse::<u32>()
        .ok()
        .filter(|k| BITRATE_KBPS.contains(k))
        .ok_or_else(|| {
            let (low, high) = (BITRATE_KBPS.start(), BITRATE_KBPS.end());
            format!("--bitrate is kbit/s from {low} to {high}, not {text:?}")
        })
}

fn codec(text: &str) -> Result<Option<Codec>, String> {
    match (text, Codec::of_name(text)) {
        ("auto", _) => Ok(None),
        (_, Some(codec)) => Ok(Some(codec)),
        _ => Err(format!("--codec is auto, h264, hevc or av1, not {text:?}")),
    }
}

fn audio(text: &str) -> Result<u8, String> {
    AudioLayout::of_name(text)
        .map(AudioLayout::channels)
        .ok_or_else(|| format!("--audio is stereo, 5.1 or 7.1, not {text:?}"))
}

fn surface(text: &str) -> Result<Surface, String> {
    match text {
        "bigpicture" => Ok(Surface::Bigpicture),
        "podstage" => Ok(Surface::Podstage),
        _ => Err(format!("--surface is bigpicture or podstage, not {text:?}")),
    }
}

pub fn parse(args: &[OsString]) -> Result<Command, String> {
    if args.len() == 1 && args[0].to_str() == Some("--decoders") {
        return Ok(Command::Decoders);
    }
    let (mut ticket, mut shows) = (None, None);
    let (mut fullscreen, mut stats, mut absolute_mouse, mut vsync) = (false, false, false, false);
    let mut options = StreamOptions::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--ticket") => {
                // Any path the system takes, UTF-8 or not.
                let path = it.next().ok_or_else(|| needs_value("--ticket"))?;
                if ticket.replace(PathBuf::from(path)).is_some() {
                    return Err(format!("--ticket given twice; {USAGE}"));
                }
            }
            Some("--fullscreen") => fullscreen = true,
            Some("--stats") => stats = true,
            Some("--absolute-mouse") => absolute_mouse = true,
            Some("--vsync") => vsync = true,
            Some("--surface") => shows = Some(surface(value(&mut it, "--surface")?)?),
            Some("--bitrate") => {
                options.bitrate_kbps = Some(bitrate(value(&mut it, "--bitrate")?)?)
            }
            Some("--codec") => options.codec = codec(value(&mut it, "--codec")?)?,
            Some("--audio") => options.audio_channels = Some(audio(value(&mut it, "--audio")?)?),
            _ => return Err(format!("unknown argument {a:?}; {USAGE}")),
        }
    }
    let ticket = ticket.ok_or_else(|| USAGE.to_owned())?;
    Ok(Command::Stream(Args {
        ticket,
        fullscreen,
        stats,
        absolute_mouse,
        surface: shows,
        vsync,
        options,
    }))
}

//! The command line: a stream of a ticket with its options, or one of the
//! questions `--decoders` and `--hdr`. Every option left out keeps the ticket's stream:
//! the automatic bitrate for its mode and no lower one, the automatic codec,
//! its audio channels, no V-Sync.

use std::ffi::OsString;
use std::path::PathBuf;

use podstage_proto::api::{BITRATE_KBPS, Surface};
use podstage_proto::stream::AudioLayout;
use podstage_sdlui::controller::Controller;
use podstage_sdlui::steam_button::Choice;

use crate::conn::StreamOptions;
use crate::events::Codec;
use crate::pointer::Mode;

pub const USAGE: &str = "usage: podstage-play --ticket FILE [--fullscreen] [--stats] \
[--absolute-mouse | --auto-mouse] [--surface bigpicture|podstage] [--bitrate KBPS] [--adaptive-bitrate] [--codec auto|h264|hevc|av1] \
[--audio stereo|5.1|7.1] [--vsync] [--beside] [--steam-button BUTTONS:press|twice|hold=MS] \
[--controller automatic|xbox|playstation], or podstage-play --decoders, or podstage-play --hdr";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Stream(Args),
    /// Name the codecs this build decodes and exit.
    Decoders,
    /// Name the codecs this device shows in HDR and exit.
    Hdr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub ticket: PathBuf,
    pub fullscreen: bool,
    pub stats: bool,
    /// How the mouse goes to the host: `--absolute-mouse` as positions,
    /// `--auto-mouse` as the session's cursor asks for, else as movement.
    pub pointer: Mode,
    /// What the session shows, where the caller knows it.
    pub surface: Option<Surface>,
    /// A picture waits for the display's refresh: no tearing, up to one
    /// refresh more latency.
    pub vsync: bool,
    /// The buttons that are Guide on every pad. The host's own rule
    /// (`host.guide_hold_ms`) holds unless the ticket was asked without it.
    pub steam_button: Option<Choice>,
    /// What the session sees every pad as.
    pub controller: Controller,
    /// Another device plays the session and this one streams beside it: no
    /// way to end the session.
    pub beside: bool,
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

fn steam_button(text: &str) -> Result<Choice, String> {
    text.parse().map_err(|()| {
        format!("--steam-button is up to four buttons and when, as l4+r4:hold=1000, not {text:?}")
    })
}

fn controller(text: &str) -> Result<Controller, String> {
    Controller::of_name(text)
        .ok_or_else(|| format!("--controller is automatic, xbox or playstation, not {text:?}"))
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
    if args.len() == 1 && args[0].to_str() == Some("--hdr") {
        return Ok(Command::Hdr);
    }
    let (mut ticket, mut shows) = (None, None);
    let (mut fullscreen, mut stats, mut vsync, mut beside) = (false, false, false, false);
    let mut pointer = Mode::Games;
    let mut steam = None;
    let mut kind = Controller::default();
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
            Some("--absolute-mouse") => pointer = Mode::Desktop,
            Some("--auto-mouse") => pointer = Mode::Automatic,
            Some("--vsync") => vsync = true,
            Some("--beside") => beside = true,
            Some("--steam-button") => {
                steam = Some(steam_button(value(&mut it, "--steam-button")?)?)
            }
            Some("--controller") => kind = controller(value(&mut it, "--controller")?)?,
            Some("--surface") => shows = Some(surface(value(&mut it, "--surface")?)?),
            Some("--bitrate") => {
                options.bitrate_kbps = Some(bitrate(value(&mut it, "--bitrate")?)?)
            }
            Some("--adaptive-bitrate") => options.adaptive_bitrate = true,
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
        pointer,
        surface: shows,
        vsync,
        steam_button: steam,
        controller: kind,
        beside,
        options,
    }))
}

//! The stream ticket: the answer of `POST /api/v1/session/stream` for kind
//! `native`, written by the client to a file and handed over by path. The
//! JSON shape is pinned by `tests/fixtures/ticket.json`; the server
//! serialises to exactly that. Unknown keys are ignored, every key below
//! without a default is required.

use std::fmt;
use std::io::Read;
use std::net::IpAddr;
use std::path::Path;

use podstage_proto::stream::exact_fps;
use serde::{Deserialize, Deserializer};

/// A ticket file larger than this is not a ticket.
const MAX_BYTES: u64 = 64 * 1024;
/// GameStream ids and the C ints they land in are signed 32-bit.
const MAX_ID: u32 = i32::MAX as u32;
/// moonlight-common-c streams nothing wider or higher.
const MAX_SIDE: u32 = 8192;
const MAX_FPS: u32 = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct NativeTicket {
    /// The sandbox name, shown in the overlay. Not empty.
    pub sandbox: String,
    /// The host's IP address, v4 or v6, as text without a port. Not a name:
    /// RTSP and every stream port go to this one address, and the streamer
    /// takes control messages only from the RTSP peer.
    pub address: IpAddr,
    /// TCP port of the session's RTSP listener (the `prepare` answer), not
    /// 0. Never derived from another port.
    pub rtsp_port: u16,
    /// GameStream app id of the sandbox, 1 to 2^31-1. Not sent: the
    /// `prepare` already chose the app.
    pub app_id: u32,
    pub keys: Keys,
    pub mode: Mode,
    /// The exact rate of `mode.fps` in thousandths of a frame per second;
    /// absent for a whole one.
    #[serde(default)]
    pub fps_millihz: Option<u32>,
    pub audio: Audio,
    /// The host's codecs as the GameStream `ServerCodecModeSupport` bit
    /// mask (1 H.264, 256 HEVC, 512 HEVC Main10, 65536 AV1 8-bit, ...); not
    /// 0.
    pub codecs: u32,
    /// The session's picture is HDR: the stream is 10 bit ([`crate::hdr`])
    /// or there is none.
    pub hdr: bool,
    /// `host.mouse_keyboard` as the session started. False: the host drops
    /// mouse and keyboard, so the pointer is not captured.
    pub mouse_keyboard: bool,
    /// The host offers the ciphers of picture, sound and control stream: a
    /// stream without one of them ends. Absent from an older host, whose
    /// picture is plain.
    #[serde(default)]
    pub sealed: bool,
}

/// The session keys of this launch. Single use: the streamer consumes them
/// at the first RTSP SETUP. Its `Debug` leaves the key out.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Keys {
    /// AES-128 key of the input and control streams (GameStream `rikey`):
    /// 16 bytes as 32 hex digits.
    #[serde(deserialize_with = "hex_key")]
    pub key: [u8; 16],
    /// GameStream `rikeyid`, 1 to 2^31-1. Its four bytes big-endian start
    /// the AES IV.
    pub key_id: u32,
}

/// Stands in for key material in `Debug` output, so no error or log line
/// can carry a key.
pub const REDACTED: &str = "<redacted>";

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keys")
            .field("key", &REDACTED)
            .field("key_id", &self.key_id)
            .finish()
    }
}

/// The stream's picture: width and height in pixels, frames per second.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// The stream's sound: 2, 6 or 8 channels, and the WAVE channel mask (3
/// for stereo). The service's own type: unknown keys are ignored there too.
pub use podstage_proto::api::StreamAudio as Audio;

/// Reads the ticket at `path` and removes the file before parsing it: it
/// holds the session keys, valid or not. A removal that fails is reported on
/// stderr and does not stop the stream, since the keys open one RTSP
/// handshake only.
pub fn take(path: &Path) -> Result<NativeTicket, String> {
    let read = |path: &Path| -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes =
        read(path).map_err(|e| format!("cannot read the ticket {}: {e}", path.display()))?;
    if let Err(e) = std::fs::remove_file(path) {
        eprintln!(
            "podstage-play: cannot remove the ticket {}: {e}",
            path.display()
        );
    }
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("the ticket is larger than {MAX_BYTES} bytes"));
    }
    parse(&bytes)
}

pub fn parse(bytes: &[u8]) -> Result<NativeTicket, String> {
    let t: NativeTicket =
        serde_json::from_slice(bytes).map_err(|e| format!("the ticket is not valid: {e}"))?;
    let bad = |what: &str| Err(format!("the ticket is not valid: {what}"));
    if t.sandbox.is_empty() {
        return bad("empty sandbox");
    }
    if t.rtsp_port == 0 {
        return bad("rtsp_port 0");
    }
    if !(1..=MAX_ID).contains(&t.app_id) || !(1..=MAX_ID).contains(&t.keys.key_id) {
        return bad("app_id and key_id lie in 1 to 2^31-1");
    }
    let m = &t.mode;
    if !(1..=MAX_SIDE).contains(&m.width)
        || !(1..=MAX_SIDE).contains(&m.height)
        || !(1..=MAX_FPS).contains(&m.fps)
    {
        return bad("mode out of range");
    }
    if t.fps_millihz.is_some_and(|x| !exact_fps(m.fps, x, MAX_FPS)) {
        return bad("fps_millihz does not round to mode.fps");
    }
    if ![2, 6, 8].contains(&t.audio.channels) {
        return bad("audio channels are 2, 6 or 8");
    }
    if t.codecs == 0 {
        return bad("codecs 0");
    }
    Ok(t)
}

fn hex_key<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 16], D::Error> {
    let text = String::deserialize(d)?;
    let digit = |c: u8| (c as char).to_digit(16);
    let mut key = [0; 16];
    if text.len() != 32 {
        return Err(serde::de::Error::custom("key is not 32 hex digits"));
    }
    for (byte, pair) in key.iter_mut().zip(text.as_bytes().chunks(2)) {
        match (digit(pair[0]), digit(pair[1])) {
            (Some(hi), Some(lo)) => *byte = (hi * 16 + lo) as u8,
            _ => return Err(serde::de::Error::custom("key is not 32 hex digits")),
        }
    }
    Ok(key)
}

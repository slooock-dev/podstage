//! Play: state, start gates, start, stop, preview, logs, the stream
//! ticket, Moonlight's connect facts and the streamed login.

use std::fmt;
use std::net::IpAddr;

use super::jobs::JobSummary;
use super::{DeviceRight, is_false};
use crate::codes::Blocker;
use crate::host::{Codec, Open, StreamPhase};
use crate::ids::{GameId, Sid};
use crate::session_files::LaunchState;
use serde::{Deserialize, Serialize};

/// `GET /api/v1/state`. `config_rev` changes with every config write; `hint` asks the surfaces
/// to show the note on an old config; `right` is what the reader may do, manage where a
/// service without rights leaves it out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub sessions: Vec<SessionEntry>,
    pub sandboxes: Vec<PlaySandbox>,
    pub jobs: Vec<JobSummary>,
    pub config_rev: u64,
    pub limits: SessionLimits,
    pub host: HostInfo,
    pub old_config_present: bool,
    pub hint: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub caller: CallerKind,
    #[serde(
        default = "DeviceRight::absent",
        deserialize_with = "crate::unknown::read"
    )]
    pub right: DeviceRight,
}

/// One running or reserved session, sorted by `since`. `foreign` marks a session of an older
/// version: its sandbox is unknown and it is never stopped from here. `status` `no_answer`:
/// podman did not answer and the session still counts. `first_frame`: the session's preview
/// caught a frame since its start; null with the preview off or for a session not looked at
/// (reserved, foreign). `launch`: the queued game Steam holds at a confirmation it does not show
/// on the stream; null while none is held, any game runs or no stream of this start runs.
/// `mouse_keyboard`: `host.mouse_keyboard` as the session started, which its streamer keeps;
/// null for a session whose state does not read (foreign). `lan`: the session is on the LAN
/// between the sessions, false for one that could not join it; null for one that was not to join
/// (`host.session_lan` off, one sandbox) or has not yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEntry {
    pub sandbox: Option<Sid>,
    pub container: String,
    pub foreign: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub status: SessionStatus,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub kind: Option<SessionKind>,
    /// A login session (Steam's sign-in over the stream): the one
    /// `play.finish_login` takes. Its `kind` is `library`.
    pub login: bool,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub origin: Option<Origin>,
    pub since: Option<u64>,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub surface: Option<Surface>,
    pub steam: Option<bool>,
    pub resolution: Option<String>,
    pub game: Option<ActiveGame>,
    pub perf: Option<Perf>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub preview: PreviewState,
    pub desktop_steam: bool,
    pub desktop_games: Vec<String>,
    pub refused: Vec<GameNotice>,
    pub saves_elsewhere: Vec<GameNotice>,
    pub stream: Option<SessionStream>,
    pub quality: Option<Quality>,
    pub first_frame: Option<bool>,
    pub launch: Option<LaunchHold>,
    pub mouse_keyboard: Option<bool>,
    pub lan: Option<bool>,
}

/// A queued game launch Steam holds (`launch.json`): `app` the launched id in decimal digits,
/// `since` when the hold was seen, `name` the sandbox's game with that shortcut id (null for a
/// Steam app or an id no game of the sandbox has).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchHold {
    pub app: String,
    pub state: Open<LaunchState>,
    pub since: u64,
    pub name: Option<String>,
}

/// The session's stream as `stream.json` says it: `device` is the name the
/// register has for the holder, null for none or one it does not know,
/// never the holder's id or certificate hash. `since`: the last change of
/// `state` or holder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionStream {
    pub state: Open<StreamPhase>,
    pub device: Option<String>,
    pub since: u64,
    pub mode: Option<StreamMode>,
    pub codec: Option<Open<Codec>>,
}

/// The streamer's figures of the last second (`stats.json`); null round
/// trip and loss where it has none, a loss also where the client reports
/// none (the browser stream). `hint` names the one part that does not keep
/// up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quality {
    pub fps: f64,
    pub bitrate_kbps: f64,
    pub encode_ms: f64,
    pub round_trip_ms: Option<f64>,
    pub loss_percent: Option<f64>,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub hint: Option<Hint>,
}

/// `appid` for a Steam game, `game` for a podstage game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveGame {
    pub name: String,
    pub appid: Option<u32>,
    pub game: Option<GameId>,
}

/// `fps` over the last `samples` frames; none while no game draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Perf {
    pub fps: Option<f64>,
    pub samples: u32,
}

/// A game refused because `holder` holds its prefix, or run without save sync because its saves
/// sync in `holder`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameNotice {
    pub game: GameId,
    pub name: String,
    pub holder: Option<Sid>,
    pub at: u64,
}

/// A sandbox as Play shows it; `blockers` are the start gates that hold now;
/// `allowed`: the asking device may open it (always true for a local caller).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaySandbox {
    pub name: Sid,
    pub steam: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub surface: Surface,
    pub resolution: String,
    pub dynamic_resolution: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub status: PlayStatus,
    pub blockers: Vec<Blocker>,
    pub allowed: bool,
}

/// running counts running and reserved sessions, foreign ones included; a foreign session
/// blocks every start (other_session) whatever max_sessions says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionLimits {
    pub max_sessions: u32,
    pub running: u32,
}

/// `load` is sampled only while a session runs. `up`: the head answers on
/// its socket, so Moonlight devices find the host; `port` is the head's
/// port base (`host.port_base`), the port a Moonlight client adds the host
/// by. `mouse_keyboard` is `host.mouse_keyboard`, which the next start
/// takes; a running session keeps its own (`SessionEntry.mouse_keyboard`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostInfo {
    pub name: String,
    pub load: Option<HostLoad>,
    pub up: bool,
    pub port: u16,
    pub mouse_keyboard: bool,
    /// The service takes [`StreamRequest::fps_millihz`]. Absent reads as
    /// false: a service without it refuses a request that carries the key.
    #[serde(default)]
    pub fps_millihz: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostLoad {
    pub cpu_percent: Option<f64>,
    pub ram_used_mb: Option<u64>,
    pub ram_total_mb: Option<u64>,
    pub gpu: Option<GpuLoad>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuLoad {
    pub name: String,
    pub percent: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    /// Always null: no driver counts the streamer's Vulkan encoders.
    pub encoder_sessions: Option<u32>,
}

/// resolution answers resolution_needed: a preset name (Blocker.choices) or WxH@R such as
/// 1920x1080@60, never ask. surface left out starts the sandbox's own. Each flag answers the
/// blocker whose answers name it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRequest {
    pub sandbox: Sid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<Surface>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub force: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub close_sandbox_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_close_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub leave_out_taken_over: bool,
}

/// The blockers a start would meet now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartCheck {
    pub blockers: Vec<Blocker>,
}

/// The session runs and its streamer answered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Started {
    pub sandbox: Sid,
    pub container: String,
    pub since: u64,
}

/// `since`: the start the caller saw; a later session of the sandbox keeps running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopRequest {
    pub sandbox: Sid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
}

/// `stopped` is false when no session of that start ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stopped {
    pub sandbox: Sid,
    pub stopped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewQuery {
    pub sandbox: Sid,
}

/// Without `sandbox` every session; `limit` from 1 to `limits::LOGS_LIMIT_MAX`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Sid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `cursor` goes into the next query; it stays the same while the journal does not answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogPage {
    pub lines: Vec<LogLine>,
    pub cursor: String,
}

/// A line of a session of this version; sandbox is never null (a foreign session has no lines).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    pub sandbox: Sid,
    pub t: String,
    pub msg: String,
}

/// `POST /api/v1/session/stream`: a ticket for the running session of `sandbox` at `mode`.
/// `kind` `browser` answers invalid at this level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamRequest {
    pub sandbox: Sid,
    pub kind: StreamKind,
    pub mode: StreamMode,
    /// The exact rate of `mode.fps` in thousandths of a frame per second
    /// (59940 for 60), absent for a whole one. Sent only to a service whose
    /// [`HostInfo::fps_millihz`] says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_millihz: Option<u32>,
}

/// A stream's picture: width and height in pixels, frames per second.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// The bitrates a native stream asks, kbit/s: Moonlight's range.
pub const BITRATE_KBPS: std::ops::RangeInclusive<u32> = 1_000..=150_000;

/// The 8-bit 4:2:0 bits of the GameStream `ServerCodecModeSupport` mask (moonlight's `SCM_H264`,
/// `SCM_HEVC`, `SCM_AV1_MAIN8`): the streams `podstage-play` decodes.
pub const SCM_H264: u32 = 0x1;
pub const SCM_HEVC: u32 = 0x100;
pub const SCM_AV1_MAIN8: u32 = 0x1_0000;

/// Moonlight's default bitrate for a mode, kbit/s: a rate per resolution at
/// 30 fps (360p 1, 480p 2, 720p 5, 1080p 10, 1440p 20, 2160p 40 Mbit/s),
/// interpolated by pixel count between the rows, times fps over 30 (above
/// 60 fps by the square root), rounded to whole Mbit/s: 1280x800@60 asks 11
/// Mbit/s. The client shows this value and podstage-play asks it; a second
/// copy of the formula would let the two drift apart silently.
pub fn default_bitrate_kbps(width: u32, height: u32, fps: u32) -> u32 {
    const TABLE: [(f64, f64); 6] = [
        (640.0 * 360.0, 1.0),
        (854.0 * 480.0, 2.0),
        (1280.0 * 720.0, 5.0),
        (1920.0 * 1080.0, 10.0),
        (2560.0 * 1440.0, 20.0),
        (3840.0 * 2160.0, 40.0),
    ];
    let pixels = f64::from(width) * f64::from(height);
    let mut rate = TABLE[TABLE.len() - 1].1;
    for (i, &(p, r)) in TABLE.iter().enumerate() {
        if pixels <= p {
            rate = match i.checked_sub(1).map(|j| TABLE[j]) {
                Some((p0, r0)) => r0 + (pixels - p0) / (p - p0) * (r - r0),
                None => r,
            };
            break;
        }
    }
    let fps = f64::from(fps);
    let fps = if fps <= 60.0 {
        fps
    } else {
        (fps / 60.0).sqrt() * 60.0
    };
    let mbps = (rate * fps / 30.0).round();
    ((mbps * 1000.0) as u32).clamp(*BITRATE_KBPS.start(), *BITRATE_KBPS.end())
}

/// The answer of a native stream request, the file `podstage-play --ticket` reads (its shape is
/// pinned by `crates/play/tests/fixtures/ticket.json`). Single use: the streamer consumes the
/// prepared launch at the client's first RTSP SETUP. `address` is the host's address the request
/// arrived on, `rtsp_port` the session's RTSP port, `codecs` the GameStream
/// `ServerCodecModeSupport` mask of the session, `mouse_keyboard` the session's own value of
/// `host.mouse_keyboard` (off: the client captures no pointer; a ticket without the key reads
/// as on). Its `Debug` leaves the key out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeTicket {
    pub sandbox: Sid,
    pub address: IpAddr,
    pub rtsp_port: u16,
    pub app_id: u32,
    pub keys: TicketKeys,
    pub mode: StreamMode,
    /// The exact rate of `mode.fps`, as [`StreamRequest::fps_millihz`]; absent
    /// for a whole one. Beside `mode`, not in it: readers of a mode refuse
    /// unknown keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_millihz: Option<u32>,
    pub audio: StreamAudio,
    pub codecs: u32,
    pub hdr: bool,
    #[serde(default = "on")]
    pub mouse_keyboard: bool,
}

fn on() -> bool {
    true
}

/// The session keys of one ticket: `key` 32 hex digits (GameStream `rikey`), `key_id` 1 to
/// 2^31-1 (`rikeyid`). Whoever reads them can feed the stream's input until the client's RTSP
/// SETUP consumes them, so no log line, error or file outside the ticket carries them; its
/// `Debug` leaves the key out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketKeys {
    pub key: String,
    pub key_id: u32,
}

impl fmt::Debug for TicketKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TicketKeys")
            .field("key", &"<redacted>")
            .field("key_id", &self.key_id)
            .finish()
    }
}

/// The answer of a browser stream request: what the stream page opens. `url` is
/// `https://<address>:<port>/stream?token=<token>` (the host's address the request arrived on,
/// the session's browser port), `cert_hash` the SHA-256 of the stream's self-signed certificate
/// in lowercase hex (the page's `serverCertificateHashes`), `token` the token in `url`: single
/// use, valid for 30 s. Whoever holds the token streams the session's picture and sends it input,
/// so its `Debug` leaves `url` and `token` out.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserTicket {
    pub sandbox: Sid,
    pub url: String,
    pub cert_hash: String,
    pub token: String,
}

impl fmt::Debug for BrowserTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserTicket")
            .field("sandbox", &self.sandbox)
            .field("url", &"<redacted>")
            .field("cert_hash", &self.cert_hash)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// What a stream request answers, as its `kind` asked: each ticket is its own object on the
/// wire, without a tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StreamTicket {
    Native(NativeTicket),
    Browser(BrowserTicket),
}

/// A stream's sound: 2, 6 or 8 channels and the WAVE channel mask (3 for stereo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamAudio {
    pub channels: u8,
    pub mask: u32,
}

/// `POST /api/v1/session/connect`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectRequest {
    pub sandbox: Sid,
}

/// What Moonlight needs for a sandbox: the host's name and addresses, the head's port (the port
/// a Moonlight client adds the host by) and the app, titled with the sandbox name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectInfo {
    pub name: String,
    pub addresses: Vec<String>,
    pub port: u16,
    pub app: String,
}

/// `POST /api/v1/session/login`: Steam's sign-in over the stream. `resolution` answers
/// resolution_needed as in [`StartRequest`]; each flag answers the login blocker whose answers
/// name it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    pub sandbox: Sid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub close_sandbox_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_close_desktop_steam: bool,
}

/// `POST /api/v1/session/finish-login`: the streamed login of `sandbox` makes way for its
/// regular session. `since` names the login session the caller saw (absent: the one that runs);
/// each flag answers the regular start's blocker whose answers name it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishLogin {
    pub sandbox: Sid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub force: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub close_sandbox_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_close_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub leave_out_taken_over: bool,
}

str_enum! {
    /// `network`: the stream loses packets. `host`: the host GPU does not
    /// encode a frame within the frame time.
    Hint {
        Network = "network",
        Host = "host",
    }
}

str_enum! {
    /// A request flag that answers a blocker.
    StartAnswer {
        CloseSandboxSteam = "close_sandbox_steam",
        Resolution = "resolution",
        Force = "force",
        ConfirmDesktopSteam = "confirm_desktop_steam",
        AlwaysCloseDesktopSteam = "always_close_desktop_steam",
        LeaveOutTakenOver = "leave_out_taken_over",
    }
}

str_enum! {
    /// `no_answer`: podman did not answer; the session counts as running.
    SessionStatus {
        Reserved = "reserved",
        Running = "running",
        NoAnswer = "no_answer",
    }
}

str_enum! {
    /// What a stream request asks for: a ticket for `podstage-play`, or the browser stream.
    StreamKind {
        Native = "native",
        Browser = "browser",
    }
}

str_enum! {
    /// `runtime` is the session of `podstage runtime start`.
    SessionKind {
        Library = "library",
        Runtime = "runtime",
    }
}

str_enum! {
    /// Who started a session: a podstage surface or a device's launch.
    Origin {
        Surface = "surface",
        Device = "device",
    }
}

str_enum! {
    Surface {
        Bigpicture = "bigpicture",
        Podstage = "podstage",
    }
}

str_enum! {
    PreviewState {
        Off = "off",
        Waiting = "waiting",
        Ready = "ready",
    }
}

str_enum! {
    PlayStatus {
        Running = "running",
        Reserved = "reserved",
        Blocked = "blocked",
        Ready = "ready",
    }
}

str_enum! {
    /// Who reads `State`: `local` (the unix socket or a local web session), `device` (a signed-in
    /// device). The page shows the local-only actions to `local` only; the routes refuse a device
    /// whatever the page shows.
    CallerKind {
        Local = "local",
        Device = "device",
    }
}

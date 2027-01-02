//! Host contract level 3, `contracts/host-v3.json`: the messages between
//! the service (the CLI's stop included) and a session's streamer on
//! `share_dir(sid)/host.sock`, and between the service (a calling action
//! of any surface included) and the head on `head.sock` ([`head`]). One
//! JSON object per line; framing, version and the peer rules are the
//! contract's notes, enforced by [`decode_request`], [`read_incoming`],
//! [`read_from_head`], [`read_from_service`], [`Link`], [`compatible`] and
//! [`peer_admitted`].
//!
//! A request refuses unknown keys ([`decode_request`]); answers and events
//! ignore them, and read an enum value this build does not know as
//! [`Open::Unknown`]. A type changed here without the contract file fails
//! `tests/host_contract.rs`; changed in both but not in the other peer,
//! every request of that kind is refused at run time.

use std::fmt;

use serde::de::{DeserializeOwned, Deserializer, IntoDeserializer};
use serde::{Deserialize, Serialize, Serializer};

pub mod beside;
mod browser;
mod head;
mod hello;
mod peer;
mod wire;

pub use beside::{Beside, Guest, Over, Sends};
pub use browser::{
    BROWSER_FPS, BROWSER_HEIGHT, BROWSER_WIDTH, BrowserAnswer, BrowserPrepareRequest,
    PAGE_JOIN_REFUSED, browser_mode_fits,
};
pub use head::*;
pub use hello::{HelloAnswer, ProbeCause, ProbeProblem};
pub use peer::Peer;
pub use wire::*;

/// `version` of the contract file, the major: [`compatible`] compares it.
/// The image label `io.podstage.host-contract` carries the same number.
pub const CONTRACT: u32 = 3;

/// Longest line either side reads, without its LF.
pub const MAX_LINE_BYTES: usize = 65_536;

/// The socket's file name in the share dir.
pub const SOCKET: &str = "host.sock";

/// The head's socket file name in its folder on the host.
pub const HEAD_SOCKET: &str = "head.sock";

/// Seconds within which the service answers `head.launch` and
/// `head.resume`: moonlight-qt aborts a launch or resume 120 s after its
/// request; an answer after that reaches nobody and Moonlight shows the
/// launch as failed.
pub const LAUNCH_ANSWER_S: u64 = 110;

/// A string enum of a contract: the variants, their wire strings, `ALL` in
/// declaration order and `as_str`. One list feeds all three.
macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $s:literal,)+ }) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize,
        )]
        pub enum $name {
            $(#[serde(rename = $s)] $variant,)+
        }

        impl $name {
            /// Every value, in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant,)+];

            /// The wire string.
            pub const fn as_str(self) -> &'static str {
                match self { $($name::$variant => $s,)+ }
            }
        }
    };
}
pub(crate) use wire_enum;

wire_enum! {
    /// The `type` of a request the service sends, to a streamer or to the
    /// head.
    MessageType {
        Hello = "hello",
        Prepare = "prepare",
        Cancel = "cancel",
        Stop = "stop",
        Status = "status",
        Subscribe = "subscribe",
        BrowserPrepare = "browser.prepare",
        DevicesSet = "devices.set",
        AppsSet = "apps.set",
        PairPin = "pair.pin",
        PairPending = "pair.pending",
    }
}

impl MessageType {
    /// What a streamer runs (direction `service_to_session`), in contract
    /// order. Any other name is `unknown_message` to it.
    pub const SESSION: &'static [MessageType] = &[
        MessageType::Hello,
        MessageType::Prepare,
        MessageType::Cancel,
        MessageType::Stop,
        MessageType::Status,
        MessageType::Subscribe,
        MessageType::BrowserPrepare,
    ];

    /// What the head runs (direction `service_to_head`), in contract order.
    /// Any other name is `unknown_message` to it.
    pub const HEAD: &'static [MessageType] = &[
        MessageType::Hello,
        MessageType::Subscribe,
        MessageType::DevicesSet,
        MessageType::AppsSet,
        MessageType::PairPin,
        MessageType::PairPending,
    ];
}

wire_enum! {
    /// The `event` of an event line.
    EventType {
        Stream = "stream",
    }
}

wire_enum! {
    /// `idle`: no stream session. `starting`: launched, no client frames yet.
    /// `streaming`: a client receives frames. `grace`: the client is gone,
    /// the session waits `stream_timeout_s` for it.
    StreamPhase {
        Idle = "idle",
        Starting = "starting",
        Streaming = "streaming",
        Grace = "grace",
    }
}

wire_enum! {
    /// Video codec of a stream.
    Codec {
        H264 = "h264",
        Hevc = "hevc",
        Av1 = "av1",
        Pyrowave = "pyrowave",
    }
}

wire_enum! {
    /// `error.code` of a failure answer.
    HostCode {
        InUse = "in_use",
        BadRequest = "bad_request",
        LaunchFailed = "launch_failed",
        Internal = "internal",
        UnknownMessage = "unknown_message",
        ContractMismatch = "contract_mismatch",
        NotSubscribed = "not_subscribed",
        NoPending = "no_pending",
        PairFailed = "pair_failed",
        Declined = "declined",
        Unanswered = "unanswered",
        OtherRange = "other_range",
    }
}

/// A contract enum as a reader of answers, events and streamer files reads
/// it: a value this build does not know is `Unknown` with its text, kept
/// for a rewrite, so a newer streamer adds a value without a new major.
/// Requests keep the closed enum: the streamer refuses what it does not
/// know.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Open<T> {
    Known(T),
    Unknown(String),
}

impl<T: Copy> Open<T> {
    /// The value when this build knows it.
    pub fn known(&self) -> Option<T> {
        match self {
            Open::Known(t) => Some(*t),
            Open::Unknown(_) => None,
        }
    }
}

impl<T> From<T> for Open<T> {
    fn from(t: T) -> Self {
        Open::Known(t)
    }
}

impl<T: PartialEq> PartialEq<T> for Open<T> {
    fn eq(&self, other: &T) -> bool {
        matches!(self, Open::Known(t) if t == other)
    }
}

impl<T: Serialize> Serialize for Open<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Open::Known(t) => t.serialize(s),
            Open::Unknown(text) => s.serialize_str(text),
        }
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Open<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let read: Result<T, serde::de::value::Error> =
            T::deserialize(text.as_str().into_deserializer());
        Ok(read.map_or(Open::Unknown(text), Open::Known))
    }
}

impl HostCode {
    /// The HTTP status the head maps the code to.
    pub const fn status(self) -> u16 {
        match self {
            HostCode::InUse
            | HostCode::ContractMismatch
            | HostCode::NoPending
            | HostCode::PairFailed
            | HostCode::Declined
            | HostCode::Unanswered
            | HostCode::OtherRange => 409,
            HostCode::BadRequest => 400,
            HostCode::LaunchFailed | HostCode::Internal => 500,
            HostCode::UnknownMessage => 501,
            HostCode::NotSubscribed => 503,
        }
    }
}

/// A request line: `type` names the message, `id` is in the body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Hello(HelloRequest),
    Prepare(PrepareRequest),
    Cancel(CancelRequest),
    Stop(PlainRequest),
    Status(PlainRequest),
    Subscribe(PlainRequest),
    #[serde(rename = "browser.prepare")]
    BrowserPrepare(BrowserPrepareRequest),
}

impl Request {
    pub fn id(&self) -> u64 {
        match self {
            Request::Hello(r) => r.id,
            Request::Prepare(r) => r.id,
            Request::Cancel(r) => r.id,
            Request::Stop(r) | Request::Status(r) | Request::Subscribe(r) => r.id,
            Request::BrowserPrepare(r) => r.id,
        }
    }

    pub fn message(&self) -> MessageType {
        match self {
            Request::Hello(_) => MessageType::Hello,
            Request::Prepare(_) => MessageType::Prepare,
            Request::Cancel(_) => MessageType::Cancel,
            Request::Stop(_) => MessageType::Stop,
            Request::Status(_) => MessageType::Status,
            Request::Subscribe(_) => MessageType::Subscribe,
            Request::BrowserPrepare(_) => MessageType::BrowserPrepare,
        }
    }
}

/// `hello`: the caller's contract version; `peer` (`service`, `head`) is
/// informational.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloRequest {
    pub id: u64,
    pub contract: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
}

impl HelloRequest {
    /// The streamer's check: another major is answered with
    /// `contract_mismatch` carrying the streamer's version, after which the
    /// streamer closes the connection.
    pub fn check(&self) -> Result<(), ErrorAnswer> {
        if compatible(self.contract) {
            return Ok(());
        }
        let mut e = ErrorAnswer::new(
            self.id,
            HostCode::ContractMismatch,
            format!(
                "the streamer speaks host contract {CONTRACT}, the caller {}",
                self.contract
            ),
        );
        e.contract = Some(CONTRACT);
        Err(e)
    }
}

/// `prepare`: launch, or resume for the device that holds the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrepareRequest {
    pub id: u64,
    /// The client's identity: a certificate's SHA-256 in hex or a device id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub app_id: i32,
    pub mode: Mode,
    pub keys: Keys,
    pub audio: Audio,
    pub hdr: bool,
    /// Informational: GameStream clients send their bitrate over RTSP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// Replaces `session.json`'s app for this launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppCommand>,
    /// The client sends Guide itself: Select held stays Select until the
    /// next `prepare`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub own_guide: bool,
    /// The client takes picture and sound encrypted alone: its ANNOUNCE is
    /// refused (RTSP 406) when it asks for less.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sealed: bool,
    /// The client asks its player whether another device may stream beside it
    /// ([`beside`]). Without it nobody does.
    #[serde(default, skip_serializing_if = "is_false")]
    pub lets_in: bool,
    /// The device streams beside the one that plays, once its player agreed:
    /// the streamer asks, so the answer comes after up to [`beside::ASK_S`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<Beside>,
    /// Where the RTSP handshake this prepare admits comes from ([`Peer`]).
    /// Required: a prepare without it does not read and arms nothing.
    pub peer: Peer,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `cancel`: with `device`, only the stream session that device holds or
/// launches ends, never another device's; without, whatever runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CancelRequest {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// `stop`, `status`, `subscribe`, `pair.pending`: no fields but `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlainRequest {
    pub id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The exact rate in thousandths of a frame per second where it is not
    /// `fps * 1000`; it rounds to `fps` ([`exact_fps`](crate::stream::exact_fps)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_millihz: Option<u32>,
}

impl Mode {
    /// The exact rate, thousandths of a frame per second.
    pub fn millihz(&self) -> u32 {
        self.fps_millihz.unwrap_or(self.fps.saturating_mul(1000))
    }
}

/// The input stream's AES key: `key` 32 hex digits (GameStream `rikey`),
/// `key_id` GameStream `rikeyid`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keys {
    pub key: String,
    pub key_id: i64,
}

/// Without the key, so that no log of a request can hold it.
impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keys")
            .field("key", &"<redacted>")
            .field("key_id", &self.key_id)
            .finish()
    }
}

/// `channels` 2, 6 or 8; `mask` the WAVE channel mask the client sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Audio {
    pub channels: u8,
    pub mask: u32,
}

/// The app a session runs: a title and an argv.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCommand {
    pub title: String,
    pub command: Vec<String>,
    /// True lets Steam control the streamer's compositor, which runs the
    /// app; false is for an app without Steam, whose window a compositor
    /// under Steam's control never shows. Never left out: read as false,
    /// Steam would not size its window, silently.
    pub steam_integration: bool,
}

/// `codecs`: the GameStream `ServerCodecModeSupport` bit mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub codecs: u32,
    pub hdr: bool,
    pub pyrowave: bool,
    /// `prepare` takes [`Mode::fps_millihz`]. Absent reads as false: a
    /// streamer without it refuses a request that carries the key.
    #[serde(default)]
    pub fps_millihz: bool,
    /// `prepare` takes [`PrepareRequest::own_guide`]; absent is false.
    #[serde(default)]
    pub own_guide: bool,
    /// The streamer offers each client the ciphers of picture, sound and
    /// control stream, and `prepare` takes [`PrepareRequest::sealed`];
    /// absent is false.
    #[serde(default)]
    pub sealed: bool,
    /// `prepare` takes [`PrepareRequest::lets_in`] and
    /// [`PrepareRequest::beside`]; absent is false.
    #[serde(default)]
    pub beside: bool,
}

/// `prepare` succeeded: the RTSP port to give the client; `resumed` true
/// when a running stream session took new keys instead of a launch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrepareAnswer {
    pub id: u64,
    pub ok: bool,
    pub rtsp_port: u16,
    pub resumed: bool,
}

impl PrepareAnswer {
    pub fn new(id: u64, rtsp_port: u16, resumed: bool) -> Self {
        PrepareAnswer {
            id,
            ok: true,
            rtsp_port,
            resumed,
        }
    }
}

/// `cancel` and `stop` succeeded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoneAnswer {
    pub id: u64,
    pub ok: bool,
}

impl DoneAnswer {
    pub fn new(id: u64) -> Self {
        DoneAnswer { id, ok: true }
    }
}

/// `status` and `subscribe`: the stream state now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusAnswer {
    pub id: u64,
    pub ok: bool,
    pub stream: StreamState,
}

impl StatusAnswer {
    pub fn new(id: u64, stream: StreamState) -> Self {
        StatusAnswer {
            id,
            ok: true,
            stream,
        }
    }
}

/// Any failure. `id` 0 answers a line whose id could not be read;
/// `contract` the answering side's version, on `contract_mismatch` only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorAnswer {
    pub id: u64,
    pub ok: bool,
    pub error: Failure,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<u32>,
}

impl ErrorAnswer {
    pub fn new(id: u64, code: HostCode, text: impl Into<String>) -> Self {
        ErrorAnswer {
            id,
            ok: false,
            error: Failure::new(code, text),
            contract: None,
        }
    }
}

/// `status` is the code's HTTP status, except for `launch_failed`, which
/// carries the status of the failed launch; `text` is shown as it is. A
/// code this build does not know reads as [`Open::Unknown`]: `status` and
/// `text` still tell the failure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub code: Open<HostCode>,
    pub status: u16,
    pub text: String,
}

impl Failure {
    pub fn new(code: HostCode, text: impl Into<String>) -> Self {
        Failure {
            code: code.into(),
            status: code.status(),
            text: text.into(),
        }
    }
}

/// The stream state: `status` and `subscribe` answers, the `stream` event,
/// and `stream.json`. `since`: Unix seconds of the last change of `state`
/// or `device`. The optional fields are null while no stream is prepared;
/// the last three are left out where they say nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamState {
    pub state: Open<StreamPhase>,
    pub device: Option<String>,
    pub app_id: Option<i32>,
    pub since: u64,
    pub mode: Option<Mode>,
    pub codec: Option<Open<Codec>>,
    /// [`PrepareRequest::lets_in`] of the prepared launch.
    #[serde(default, skip_serializing_if = "is_false")]
    pub lets_in: bool,
    /// [`PrepareRequest::hdr`] of the launch; a resume keeps it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hdr: bool,
    /// The device that streams beside `device`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<Guest>,
}

/// An event line: no `id`, the stream state flattened beside `event`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamEvent {
    pub event: EventType,
    #[serde(flatten)]
    pub stream: StreamState,
}

impl StreamEvent {
    pub fn new(stream: StreamState) -> Self {
        StreamEvent {
            event: EventType::Stream,
            stream,
        }
    }
}

/// Whether a peer that speaks contract `peer` may talk to this build.
pub fn compatible(peer: u32) -> bool {
    peer == CONTRACT
}

/// The streamer's peer rule (contract note "Peer check"): `pid` is
/// SO_PEERCRED's pid as the streamer reads it, `same_pid_namespace` whether
/// `/proc/<pid>/ns/pid` names the streamer's own pid namespace (none: the
/// link could not be read). Admitted: pid 0 (a peer outside the session's
/// pid namespace: service, CLI) and a process of the session itself.
/// The app sandbox lives in a child pid namespace and is refused; without
/// this check a game can stop or take over its own session's stream.
pub fn peer_admitted(pid: i32, same_pid_namespace: Option<bool>) -> bool {
    pid == 0 || (pid > 0 && same_pid_namespace == Some(true))
}

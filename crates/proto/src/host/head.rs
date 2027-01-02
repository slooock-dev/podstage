//! The head's messages (contract note "Head socket"): the requests the
//! service sends on `head.sock`, the calls the head sends back on a
//! connection that sent `subscribe`, and their objects. The head keeps no
//! register: what it knows of devices and apps is the last `devices.set`
//! and `apps.set`.

use std::fmt;
use std::net::IpAddr;

use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use super::{Audio, HelloRequest, Keys, MessageType, Mode, Peer, PlainRequest, wire_enum};
use crate::ids::DeviceId;

wire_enum! {
    /// The `type` of a call: a request the head sends to the service.
    CallType {
        Launch = "head.launch",
        Resume = "head.resume",
        Cancel = "head.cancel",
    }
}

/// A request the head runs: `type` names the message, `id` is in the body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum HeadRequest {
    #[serde(rename = "hello")]
    Hello(HelloRequest),
    #[serde(rename = "subscribe")]
    Subscribe(PlainRequest),
    #[serde(rename = "devices.set")]
    DevicesSet(DevicesSetRequest),
    #[serde(rename = "apps.set")]
    AppsSet(AppsSetRequest),
    #[serde(rename = "pair.pin")]
    PairPin(PairPinRequest),
    #[serde(rename = "pair.pending")]
    PairPending(PlainRequest),
}

impl HeadRequest {
    pub fn id(&self) -> u64 {
        match self {
            HeadRequest::Hello(r) => r.id,
            HeadRequest::DevicesSet(r) => r.id,
            HeadRequest::AppsSet(r) => r.id,
            HeadRequest::PairPin(r) => r.id,
            HeadRequest::Subscribe(r) | HeadRequest::PairPending(r) => r.id,
        }
    }

    pub fn message(&self) -> MessageType {
        match self {
            HeadRequest::Hello(_) => MessageType::Hello,
            HeadRequest::Subscribe(_) => MessageType::Subscribe,
            HeadRequest::DevicesSet(_) => MessageType::DevicesSet,
            HeadRequest::AppsSet(_) => MessageType::AppsSet,
            HeadRequest::PairPin(_) => MessageType::PairPin,
            HeadRequest::PairPending(_) => MessageType::PairPending,
        }
    }
}

/// A call of the head, sent only on a connection that sent `subscribe`;
/// the service answers it by its id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum HeadCall {
    #[serde(rename = "head.launch")]
    Launch(HeadLaunch),
    #[serde(rename = "head.resume")]
    Resume(HeadResume),
    #[serde(rename = "head.cancel")]
    Cancel(HeadCancel),
}

impl HeadCall {
    pub fn id(&self) -> u64 {
        match self {
            HeadCall::Launch(c) => c.id,
            HeadCall::Resume(c) => c.id,
            HeadCall::Cancel(c) => c.id,
        }
    }

    pub fn call(&self) -> CallType {
        match self {
            HeadCall::Launch(_) => CallType::Launch,
            HeadCall::Resume(_) => CallType::Resume,
            HeadCall::Cancel(_) => CallType::Cancel,
        }
    }
}

/// `devices.set`: the whole device list. A device left out is unpaired for
/// the head at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicesSetRequest {
    pub id: u64,
    pub devices: Vec<HeadDevice>,
}

/// A paired Moonlight device. `cert` is its client certificate (PEM),
/// `cert_sha256` the SHA-256 of that certificate's DER in lowercase hex:
/// the device's name in calls, `prepare` and the stream state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadDevice {
    pub id: DeviceId,
    pub name: String,
    pub cert_sha256: String,
    pub cert: String,
    pub apps: PermittedApps,
}

/// `apps.set`: the whole app list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppsSetRequest {
    pub id: u64,
    pub apps: Vec<HeadApp>,
}

/// One sandbox as Moonlight sees it: `title` is the sandbox name,
/// `streaming` the `cert_sha256` of the device that streams it now, absent
/// while none does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadApp {
    pub app_id: i32,
    pub title: String,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streaming: Option<String>,
}

/// `pair.pin`: the PIN Moonlight shows, for the waiting request `request`
/// ([`Pending::request`]) and no other: handed to whichever request waits,
/// it could pair a device that raced the user's on the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairPinRequest {
    pub id: u64,
    pub request: String,
    pub pin: String,
}

/// `pair.pin` succeeded: the paired client's certificate (PEM), its
/// SHA-256 and the name the client gave. The head keeps none of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairDone {
    pub id: u64,
    pub ok: bool,
    pub cert: String,
    pub cert_sha256: String,
    pub name: String,
}

impl PairDone {
    pub fn new(
        id: u64,
        cert: impl Into<String>,
        cert_sha256: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        PairDone {
            id,
            ok: true,
            cert: cert.into(),
            cert_sha256: cert_sha256.into(),
            name: name.into(),
        }
    }
}

/// `pair.pending`: the pairings that wait for a PIN.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAnswer {
    pub id: u64,
    pub ok: bool,
    pub pending: Vec<Pending>,
}

impl PendingAnswer {
    pub fn new(id: u64, pending: Vec<Pending>) -> Self {
        PendingAnswer {
            id,
            ok: true,
            pending,
        }
    }
}

/// A pairing that waits for its PIN. `request` is the head's id of this
/// request, at most [`MAX_PAIR_REQUEST_BYTES`] bytes, never reused and
/// unguessable: a counter would start anew with the head, and a PIN prompt
/// left open would name a new request.
/// `name` is the client's own choice, so only `address`, where its
/// `getservercert` came from (an IPv4-mapped one as IPv4), tells two apart.
/// `since`: its request (Unix seconds, wall clock).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub request: String,
    pub name: String,
    pub address: IpAddr,
    pub since: u64,
}

/// The longest request id of a pairing.
pub const MAX_PAIR_REQUEST_BYTES: usize = 64;

/// `head.launch`: Moonlight launches `app_id` for `device` (a
/// `cert_sha256`). Answered with `PrepareAnswer` within
/// [`LAUNCH_ANSWER_S`](super::LAUNCH_ANSWER_S).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadLaunch {
    pub id: u64,
    pub device: String,
    pub app_id: i32,
    pub mode: Mode,
    pub keys: Keys,
    pub audio: Audio,
    pub hdr: bool,
    /// Informational: Moonlight sends its bitrate over RTSP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// The launching client as the head's HTTPS socket showed it, passed
    /// on in `prepare`. Required: a call without it does not read.
    pub peer: Peer,
}

/// `head.resume`: new keys for the stream session of `app_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadResume {
    pub id: u64,
    pub device: String,
    pub app_id: i32,
    pub keys: Keys,
    pub audio: Audio,
    /// The client's HDR setting; left out when off.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub hdr: bool,
    /// The resuming client as the head's HTTPS socket showed it, passed
    /// on in `prepare`. Required: a call without it does not read.
    pub peer: Peer,
}

/// `head.cancel`: Moonlight's quit; ends the stream session of `device`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadCancel {
    pub id: u64,
    pub device: String,
}

/// The wire text of [`PermittedApps::All`].
const ALL_APPS: &str = "all";

/// The apps a device may open: every app (`"all"`) or the listed app ids.
/// Anything else is refused when read, so the head never guesses a
/// device's rights from a value it does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermittedApps {
    All,
    Only(Vec<i32>),
}

impl PermittedApps {
    pub fn allows(&self, app_id: i32) -> bool {
        match self {
            PermittedApps::All => true,
            PermittedApps::Only(ids) => ids.contains(&app_id),
        }
    }
}

impl Serialize for PermittedApps {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            PermittedApps::All => s.serialize_str(ALL_APPS),
            PermittedApps::Only(ids) => ids.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for PermittedApps {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(PermittedAppsVisitor)
    }
}

struct PermittedAppsVisitor;

impl<'de> Visitor<'de> for PermittedAppsVisitor {
    type Value = PermittedApps;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\"all\" or a list of app ids")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<PermittedApps, E> {
        if v == ALL_APPS {
            Ok(PermittedApps::All)
        } else {
            Err(E::invalid_value(de::Unexpected::Str(v), &self))
        }
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<PermittedApps, A::Error> {
        let mut ids = Vec::new();
        while let Some(id) = seq.next_element::<i32>()? {
            ids.push(id);
        }
        Ok(PermittedApps::Only(ids))
    }
}

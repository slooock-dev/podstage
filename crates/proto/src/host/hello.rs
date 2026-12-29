//! The streamer's answer to `hello` ([`HelloAnswer`]): its session, what
//! it encodes, its addresses, and why its probe found no codec
//! ([`ProbeProblem`]).

use std::net::Ipv4Addr;

use serde::de::{Deserializer, IntoDeserializer};
use serde::{Deserialize, Serialize};

use super::{CONTRACT, Capabilities, Open, compatible, wire_enum};
use crate::ids::Sid;

wire_enum! {
    /// Why a streamer's capability probe found no codec. `gpu_device`: the
    /// GPU device could not be created (`vkCreateDevice` failed; another
    /// program may hold the GPU's memory). `no_encoder`: the device opened
    /// and offers no video encoder the stream uses. `failed`: another check
    /// of the probe failed.
    ProbeCause {
        GpuDevice = "gpu_device",
        NoEncoder = "no_encoder",
        Failed = "failed",
    }
}

/// `session`: the sid the streamer serves, [`Sid::HEAD`] from the head.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloAnswer {
    pub id: u64,
    pub ok: bool,
    pub contract: u32,
    pub build: String,
    #[serde(deserialize_with = "hello_session")]
    pub session: Sid,
    pub capabilities: Capabilities,
    /// The session's IPv4 addresses but loopback, as the streamer read them
    /// inside the session's network namespace at its start: the host
    /// addresses pasta copied. Empty from the head and from a streamer that
    /// could not read them. Read leniently ([`ipv4_entries`]).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "ipv4_entries"
    )]
    pub addresses: Vec<Ipv4Addr>,
    /// Why the capability probe found no codec: sent by a streamer whose
    /// `capabilities.codecs` is 0, absent otherwise and from the head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<ProbeProblem>,
}

/// `HelloAnswer.probe`: the cause, and `detail`, the failed check's own
/// English text (`Vulkan: vkCreateDevice failed: ...`), empty when no
/// check failed. A cause this build does not know reads as unknown, so a
/// newer streamer adds one without failing the hello.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeProblem {
    pub cause: Open<ProbeCause>,
    #[serde(default)]
    pub detail: String,
}

/// `HelloAnswer.session`: a sid, or `_head` from the head. Only this field
/// reads `_head`, so no other object can name the head as a sandbox.
fn hello_session<'de, D: Deserializer<'de>>(d: D) -> Result<Sid, D::Error> {
    let text = String::deserialize(d)?;
    if text == Sid::HEAD.as_str() {
        return Ok(Sid::HEAD);
    }
    Sid::deserialize(text.into_deserializer())
}

/// `HelloAnswer.addresses`: the IPv4 entries of the list, any other entry
/// (an IPv6 address a later streamer may add, a value of another type)
/// skipped, null as no list. A strict read would fail the whole hello, and
/// with it every start, on an entry this build does not use.
fn ipv4_entries<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Ipv4Addr>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        V4(Ipv4Addr),
        Other(serde::de::IgnoredAny),
    }
    let list = Option::<Vec<Entry>>::deserialize(d)?.unwrap_or_default();
    Ok(list
        .into_iter()
        .filter_map(|e| match e {
            Entry::V4(a) => Some(a),
            Entry::Other(_) => None,
        })
        .collect())
}

impl HelloAnswer {
    /// The caller's check: another major closes the connection.
    pub fn check(&self) -> Result<(), String> {
        if compatible(self.contract) {
            Ok(())
        } else {
            Err(format!(
                "the streamer speaks host contract {}, this build {CONTRACT}",
                self.contract
            ))
        }
    }
}

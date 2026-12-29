//! The client of a launch as the head or the service saw it ([`Peer`]),
//! which decides where the streamer takes its RTSP handshake from.

use std::net::IpAddr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The client of a launch as the socket of its request showed it, read by
/// the head (a Moonlight launch or resume) or the service (a ticket),
/// never from a value the client sends. On the wire an IP address,
/// `host` or `loopback`. pasta rewrites the source of a connection the
/// host itself opens to the session: to the host's own address it arrives
/// from the map-guest address, to loopback from an address of the
/// session's own interfaces. So a client on the host never reaches RTSP
/// from the address its request came from, and the way its request took
/// names the one way its RTSP takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// A client elsewhere: the handshake comes from this address alone.
    Address(IpAddr),
    /// A client on the host that came through an address of a host
    /// interface: the handshake comes from the map-guest address alone.
    Host,
    /// A client on the host that came through loopback (the service's unix
    /// socket too): the handshake comes from loopback or an address of the
    /// session's own interfaces, never from the map-guest address.
    Loopback,
}

/// The wire text of [`Peer::Host`].
const HOST_PEER: &str = "host";
/// The wire text of [`Peer::Loopback`].
const LOOPBACK_PEER: &str = "loopback";

impl Peer {
    /// The class of a client whose request came from `address`, `host`
    /// the addresses of this host's interfaces now: loopback is
    /// [`Peer::Loopback`], one of them [`Peer::Host`], any other address
    /// stays itself (pasta's map-guest address too: on the host it is no
    /// address of the host). An IPv4-mapped address counts as its IPv4
    /// address.
    pub fn of(address: IpAddr, host: &[IpAddr]) -> Peer {
        let address = address.to_canonical();
        if address.is_loopback() {
            Peer::Loopback
        } else if host.iter().any(|h| h.to_canonical() == address) {
            Peer::Host
        } else {
            Peer::Address(address)
        }
    }
}

impl Serialize for Peer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Peer::Address(address) => serializer.collect_str(address),
            Peer::Host => serializer.serialize_str(HOST_PEER),
            Peer::Loopback => serializer.serialize_str(LOOPBACK_PEER),
        }
    }
}

impl<'de> Deserialize<'de> for Peer {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Peer, D::Error> {
        let text = std::borrow::Cow::<str>::deserialize(deserializer)?;
        match text.as_ref() {
            HOST_PEER => Ok(Peer::Host),
            LOOPBACK_PEER => Ok(Peer::Loopback),
            _ => text.parse().map(Peer::Address).map_err(|_| {
                serde::de::Error::custom(format!(
                    "peer {text:?} is neither an IP address nor host or loopback"
                ))
            }),
        }
    }
}

//! The RTSP gate of one session: it admits a client only for a prepared
//! launch, and only from the sources its peer names.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};

use podstage_proto::host::Peer;

use crate::engine::RtspStep;

/// The RTSP gate (0.11 design 6.4: RTSP only for a prepared launch). A
/// prepare arms it for the [`Sources`] its client may connect from: then
/// a request from any other address is refused and the gate stays armed
/// for that client. The first SETUP binds it to that request's address,
/// from which the handshake's other requests must come, each stream set
/// up once; PLAY completes the handshake and closes the gate until the
/// next prepare. The control stream and the video PINGs take that bound
/// address too (patches 0007 and 0011), whichever of the sources it was.
/// Without the gate a host in the LAN could set up a stream past the
/// head's and the service's checks, race the client to its SETUP and take
/// its video, or replay a handshake into a running session; the client
/// sees a failed handshake, the user nothing else.
///
/// The address compared is the one the session's network shows the RTSP
/// server. pasta keeps a LAN client's address but rewrites the source of
/// a connection the host itself opens: [`Sources::MapGuest`] and
/// [`Sources::Loopback`] cover those. Sources that
/// miss the address the server sees refuse every stream of that client,
/// silently but for this log.
///
/// One residual stays: pasta passes a LAN source equal to the map-guest
/// address in unchanged, so a LAN host that holds that address and has a
/// return path to it looks like a client on the host that came through a
/// host address ([`Peer::Host`]). It can race such a launch to its SETUP:
/// it gets at most the session's video and fails the launch, no keys, no
/// input (the control stream takes only messages sealed with the launch's
/// key). A launch through loopback never admits the map-guest address.
///
/// Accepted: a game in the session (it shares the session's network) or
/// another local user can race a launch of a client on the host the same
/// way, from loopback, a session address or the map-guest address, and
/// gets at most the session's video, no keys, no input.
#[derive(Debug, Default)]
pub struct RtspGate {
    inner: Mutex<Gate>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
enum Gate {
    #[default]
    Closed,
    Armed(Sources),
    Bound {
        peer: IpAddr,
        set_up: BTreeSet<String>,
    },
}

/// The addresses the handshake of one prepared launch may come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sources {
    /// This address alone: a client elsewhere ([`Peer::Address`]).
    Client(IpAddr),
    /// The map-guest address alone, none without one in `session.json`: a
    /// client on the host that came through a host address
    /// ([`Peer::Host`]).
    MapGuest(Option<IpAddr>),
    /// A client on the host that came through loopback
    /// ([`Peer::Loopback`]): loopback and these addresses, those of the
    /// session's own interfaces (pasta hands a connection to loopback in
    /// from one of them), the map-guest address never among them.
    Loopback(BTreeSet<IpAddr>),
}

impl Sources {
    /// The sources of a prepare naming `peer`; `map_guest` the address
    /// pasta maps the host to (`session.json`), `own` reads the session's
    /// interface addresses, only for [`Peer::Loopback`].
    pub fn of(peer: Peer, map_guest: Option<IpAddr>, own: impl FnOnce() -> Vec<IpAddr>) -> Sources {
        let map_guest = map_guest.map(|a| a.to_canonical());
        match peer {
            Peer::Address(client) => Sources::Client(client.to_canonical()),
            Peer::Host => Sources::MapGuest(map_guest),
            Peer::Loopback => Sources::Loopback(
                own()
                    .into_iter()
                    .map(|a| a.to_canonical())
                    .filter(|a| Some(*a) != map_guest)
                    .collect(),
            ),
        }
    }

    /// Whether a request from `peer` (canonical) may come from here: the
    /// RTSP handshake's, and the browser stream's connection.
    pub fn admits(&self, peer: IpAddr) -> bool {
        match self {
            Sources::Client(client) => *client == peer,
            Sources::MapGuest(map_guest) => *map_guest == Some(peer),
            Sources::Loopback(own) => peer.is_loopback() || own.contains(&peer),
        }
    }
}

impl RtspGate {
    pub fn new() -> RtspGate {
        RtspGate::default()
    }

    /// A launch or resume was prepared: one handshake may follow, from
    /// `sources`.
    pub fn arm(&self, sources: Sources) {
        *self.lock() = Gate::Armed(sources);
    }

    /// No prepared launch: every request is refused.
    pub fn close(&self) {
        *self.lock() = Gate::Closed;
    }

    /// Whether the RTSP server answers `step` from `peer`.
    pub fn admit(&self, peer: IpAddr, step: &RtspStep) -> bool {
        let mut gate = self.lock();
        let peer = peer.to_canonical();
        let admitted = match (&mut *gate, step) {
            (Gate::Closed, _) => false,
            (Gate::Armed(sources), _) if !sources.admits(peer) => false,
            (Gate::Armed(_), RtspStep::Options | RtspStep::Describe) => true,
            (Gate::Armed(_), RtspStep::Setup(stream)) => {
                *gate = Gate::Bound {
                    peer,
                    set_up: BTreeSet::from([stream.clone()]),
                };
                true
            }
            (Gate::Armed(_), _) => false,
            (Gate::Bound { peer: bound, .. }, _) if *bound != peer => false,
            (Gate::Bound { .. }, RtspStep::Options | RtspStep::Describe) => true,
            (Gate::Bound { set_up, .. }, RtspStep::Setup(stream)) => set_up.insert(stream.clone()),
            (Gate::Bound { .. }, RtspStep::Announce) => true,
            (Gate::Bound { .. }, RtspStep::Play) => {
                *gate = Gate::Closed;
                true
            }
            (Gate::Bound { .. }, RtspStep::Other) => false,
        };
        if !admitted {
            tracing::warn!(%peer, ?step, "RTSP request refused: no prepared launch for this address");
        }
        admitted
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Gate> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_admits_one_handshake_per_arm() {
        podstage_testkit::covers!("F-HST-09");
        let gate = RtspGate::new();
        let peer = IpAddr::from([192, 0, 2, 60]);
        assert!(!gate.admit(peer, &RtspStep::Describe));
        gate.arm(Sources::Client(peer));
        assert!(!gate.admit(peer, &RtspStep::Play));
        assert!(gate.admit(peer, &RtspStep::Setup("video".into())));
        assert!(!gate.admit(peer, &RtspStep::Other));
        assert!(gate.admit(peer, &RtspStep::Play));
        assert!(!gate.admit(peer, &RtspStep::Setup("audio".into())));
    }

    #[test]
    fn the_gate_takes_the_handshake_only_from_the_prepared_client() {
        podstage_testkit::covers!("F-HST-09", "F-TKT-09");
        let gate = RtspGate::new();
        let client = IpAddr::from([192, 0, 2, 60]);
        let racer = IpAddr::from([192, 0, 2, 99]);
        gate.arm(Sources::Client(client));
        // Another host in the LAN, first at the port: refused, and the
        // gate stays armed for the client.
        assert!(!gate.admit(racer, &RtspStep::Options));
        assert!(!gate.admit(racer, &RtspStep::Describe));
        assert!(!gate.admit(racer, &RtspStep::Setup("video".into())));
        assert!(!gate.admit(racer, &RtspStep::Setup("video".into())));
        // The client, also as an IPv4-mapped address of a dual-stack socket.
        let mapped = IpAddr::from(std::net::Ipv4Addr::new(192, 0, 2, 60).to_ipv6_mapped());
        assert!(gate.admit(mapped, &RtspStep::Describe));
        assert!(gate.admit(client, &RtspStep::Setup("video".into())));
        assert!(!gate.admit(racer, &RtspStep::Setup("audio".into())));
        assert!(gate.admit(client, &RtspStep::Setup("audio".into())));
        assert!(gate.admit(client, &RtspStep::Play));
        assert!(!gate.admit(client, &RtspStep::Setup("control".into())));
    }

    /// A client on the host: pasta hands its connection to the host's LAN
    /// address in from the map-guest address, one to loopback from an
    /// address of the session's interfaces.
    const MAP_GUEST: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(169, 254, 1, 2));
    const OWN: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 168, 1, 50));
    const LOOPBACK: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    const LAN: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 99));

    /// Arms a fresh gate with `sources`; whether a whole handshake from
    /// `from` passes, after a racer from each of `refused` was turned away.
    fn handshake(sources: &Sources, from: IpAddr, refused: &[IpAddr]) -> bool {
        let gate = RtspGate::new();
        gate.arm(sources.clone());
        for other in refused {
            assert!(
                !gate.admit(*other, &RtspStep::Options),
                "{other} for {from}"
            );
        }
        [
            RtspStep::Options,
            RtspStep::Setup("video".into()),
            RtspStep::Setup("audio".into()),
            RtspStep::Play,
        ]
        .iter()
        .all(|step| gate.admit(from, step))
    }

    #[test]
    fn a_host_address_prepare_admits_the_map_guest_address_alone() {
        podstage_testkit::covers!("F-HST-09", "F-TKT-09");
        let sources = Sources::of(Peer::Host, Some(MAP_GUEST), || {
            panic!("the session's addresses read for a host-address client")
        });
        assert_eq!(sources, Sources::MapGuest(Some(MAP_GUEST)));
        assert!(handshake(&sources, MAP_GUEST, &[LOOPBACK, OWN, LAN]));
        // A mapped spelling of the map-guest address is the address.
        let mapped = IpAddr::from(std::net::Ipv4Addr::new(169, 254, 1, 2).to_ipv6_mapped());
        assert!(handshake(&sources, mapped, &[]));
        // Without a map-guest address in session.json: nothing passes.
        let none = Sources::of(Peer::Host, None, Vec::new);
        assert_eq!(none, Sources::MapGuest(None));
        for from in [MAP_GUEST, LOOPBACK, OWN, LAN] {
            assert!(!handshake(&none, from, &[]), "{from}");
        }
    }

    #[test]
    fn a_loopback_prepare_admits_loopback_and_the_sessions_addresses_never_the_map_guest() {
        podstage_testkit::covers!("F-HST-09", "F-TKT-09");
        // The map-guest address is refused even if an interface listed it.
        let sources = Sources::of(Peer::Loopback, Some(MAP_GUEST), || vec![OWN, MAP_GUEST]);
        assert_eq!(sources, Sources::Loopback(BTreeSet::from([OWN])));
        for from in [OWN, LOOPBACK, std::net::Ipv6Addr::LOCALHOST.into()] {
            assert!(handshake(&sources, from, &[MAP_GUEST, LAN]), "{from}");
        }
        // Bound to the address RTSP came from: another local address
        // cannot join the handshake, so the control stream binds to one.
        let gate = RtspGate::new();
        gate.arm(sources);
        assert!(gate.admit(OWN, &RtspStep::Setup("video".into())));
        assert!(!gate.admit(LOOPBACK, &RtspStep::Setup("audio".into())));
        assert!(gate.admit(OWN, &RtspStep::Setup("audio".into())));
    }

    #[test]
    fn a_prepare_naming_a_client_admits_no_local_address() {
        podstage_testkit::covers!("F-HST-09", "F-TKT-09");
        // A LAN client's prepare: the session's own addresses, loopback
        // and the map-guest address are refused (a game in the app
        // sandbox shares the session's network), and the interface list
        // is not even read.
        let client = IpAddr::from([192, 0, 2, 60]);
        let sources = Sources::of(Peer::Address(client), Some(MAP_GUEST), || {
            panic!("read for a client elsewhere")
        });
        assert_eq!(sources, Sources::Client(client));
        assert!(handshake(
            &sources,
            client,
            &[MAP_GUEST, OWN, LOOPBACK, LAN]
        ));
    }
}

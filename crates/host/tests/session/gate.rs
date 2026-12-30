//! The RTSP gate: no handshake without a prepare, one handshake per
//! prepare bound to its first SETUP, and the sources a prepare's peer
//! admits.

use std::net::IpAddr;
use std::time::Duration;

use podstage_host::engine::RtspStep;
use podstage_testkit::covers;

use super::harness::{Harness, prepare_line};

#[test]
fn rtsp_is_refused_without_prepare() {
    covers!("F-HST-09");
    let h = Harness::start(60);
    let peer = [192, 0, 2, 60];
    assert!(!h.admit(peer, RtspStep::Options));
    assert!(!h.admit(peer, RtspStep::Setup("video".into())));
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    assert!(h.admit(peer, RtspStep::Options));
    assert_eq!(c.ask(r#"{"type":"cancel","id":3}"#)["ok"], true);
    assert!(!h.admit(peer, RtspStep::Options));
    assert!(!h.admit(peer, RtspStep::Setup("video".into())));
}

#[test]
fn second_setup_with_consumed_keys_is_refused() {
    covers!("F-HST-09");
    let h = Harness::start(60);
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    let (client, other) = ([192, 0, 2, 60], [192, 0, 2, 61]);
    assert!(h.admit(client, RtspStep::Options));
    assert!(h.admit(client, RtspStep::Describe));
    assert!(h.admit(client, RtspStep::Setup("audio".into())));
    // Bound to the first SETUP's address: another host is refused.
    assert!(!h.admit(other, RtspStep::Setup("video".into())));
    assert!(h.admit(client, RtspStep::Setup("video".into())));
    assert!(!h.admit(client, RtspStep::Setup("video".into())));
    assert!(h.admit(client, RtspStep::Setup("control".into())));
    assert!(h.admit(client, RtspStep::Announce));
    assert!(h.admit(client, RtspStep::Play));
    // A replayed handshake with the same keys.
    assert!(!h.admit(client, RtspStep::Options));
    assert!(!h.admit(client, RtspStep::Setup("video".into())));
    assert!(!h.admit(other, RtspStep::Setup("video".into())));
    // The streams run; the next prepare opens one more handshake.
    h.engine.active(Duration::ZERO);
    assert_eq!(h.prepare(&mut c, 3, "steamdeck")["resumed"], true);
    assert!(h.admit(client, RtspStep::Setup("video".into())));
}

/// A prepare names where its handshake may come from: one without `peer`
/// does not read, is answered `bad_request` and arms nothing, for any
/// address.
#[test]
fn a_prepare_without_a_peer_is_bad_request_and_arms_nothing() {
    covers!("F-HST-09");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let mut line: serde_json::Value =
        serde_json::from_str(&prepare_line(2, "steamdeck", None)).unwrap();
    line.as_object_mut().unwrap().remove("peer");
    let answer = c.ask(&line.to_string());
    assert_eq!(answer["id"], 2, "{answer}");
    assert_eq!(answer["error"]["code"], "bad_request", "{answer}");
    for peer in [[192, 0, 2, 60], [127, 0, 0, 1], MAP_GUEST] {
        assert!(!h.admit(peer, RtspStep::Options), "{peer:?}");
        assert!(!h.admit(peer, RtspStep::Setup("video".into())), "{peer:?}");
    }
    assert_eq!(h.prepare(&mut c, 3, "steamdeck")["ok"], true);
}

#[test]
fn a_prepare_naming_its_client_admits_that_client_alone() {
    covers!("F-HST-09", "F-TKT-09");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let mut line: serde_json::Value =
        serde_json::from_str(&prepare_line(2, "steamdeck", None)).unwrap();
    line["peer"] = "192.0.2.60".into();
    assert_eq!(c.ask(&line.to_string())["ok"], true);
    let (client, racer) = ([192, 0, 2, 60], [192, 0, 2, 99]);
    // A host that races the client to the port: refused, the gate stays
    // armed for the client. So are the sources of a client on the host and
    // the session's own addresses: a game in the app sandbox shares the
    // session's network.
    assert!(!h.admit(racer, RtspStep::Options));
    assert!(!h.admit(racer, RtspStep::Setup("video".into())));
    assert!(!h.admit(MAP_GUEST, RtspStep::Options));
    assert!(!h.admit([127, 0, 0, 1], RtspStep::Options));
    for own in own_addresses() {
        assert!(!h.admit(own, RtspStep::Options), "{own:?}");
    }
    assert!(h.admit(client, RtspStep::Options));
    assert!(h.admit(client, RtspStep::Setup("video".into())));
    assert!(!h.admit(racer, RtspStep::Setup("audio".into())));
    assert!(h.admit(client, RtspStep::Play));
}

/// `session.json`'s `map_guest_addr` in the harness.
const MAP_GUEST: [u8; 4] = [169, 254, 1, 2];

/// A prepare line from `steamdeck` whose `peer` is `peer`.
fn prepare_from(id: u64, peer: &str) -> String {
    let mut line: serde_json::Value =
        serde_json::from_str(&prepare_line(id, "steamdeck", None)).unwrap();
    line["peer"] = peer.into();
    line.to_string()
}

/// The session's own IPv4 addresses (not loopback), as the streamer reads
/// them at a prepare. None on a machine without a LAN address, where the
/// loops over them assert nothing; the gate's container has one
/// (`PODSTAGE_REQUIRE_LAN`), so there an empty list fails.
fn own_addresses() -> Vec<[u8; 4]> {
    let own: Vec<[u8; 4]> = podstage_core::sys::interface_addresses()
        .unwrap()
        .into_iter()
        .filter_map(|a| match a.to_canonical() {
            IpAddr::V4(v4) if !v4.is_loopback() => Some(v4.octets()),
            _ => None,
        })
        .collect();
    if own.is_empty() && std::env::var_os("PODSTAGE_REQUIRE_LAN").is_some() {
        panic!("no address of the session's interfaces, and PODSTAGE_REQUIRE_LAN is set");
    }
    own
}

#[test]
fn a_host_address_prepare_admits_the_map_guest_address_alone() {
    covers!("F-HST-09", "F-TKT-09");
    // A client on the host that came through the host's LAN address: pasta
    // hands its RTSP in from the map-guest address and nothing else. A LAN
    // host, loopback and the session's own addresses (a game in the app
    // sandbox shares the session's network) are refused.
    let h = Harness::start(60);
    let mut c = h.greeted();
    assert_eq!(c.ask(&prepare_from(2, "host"))["ok"], true);
    assert!(!h.admit([203, 0, 113, 99], RtspStep::Options));
    assert!(!h.admit([127, 0, 0, 1], RtspStep::Options));
    for own in own_addresses() {
        assert!(!h.admit(own, RtspStep::Options), "{own:?}");
    }
    assert!(h.admit(MAP_GUEST, RtspStep::Options));
    assert!(h.admit(MAP_GUEST, RtspStep::Setup("video".into())));
    assert!(!h.admit([127, 0, 0, 1], RtspStep::Setup("audio".into())));
    assert!(h.admit(MAP_GUEST, RtspStep::Setup("audio".into())));
    assert!(h.admit(MAP_GUEST, RtspStep::Play));
}

#[test]
fn a_loopback_prepare_admits_loopback_and_the_sessions_addresses_never_the_map_guest() {
    covers!("F-HST-09", "F-TKT-09");
    // A client on the host that came through loopback (the service's unix
    // socket too): pasta hands its RTSP in from an address of the
    // session's interfaces, read at the prepare; loopback itself too. The
    // map-guest address, which a LAN host can hold, is refused.
    let h = Harness::start(60);
    let mut c = h.greeted();
    let sources = own_addresses().into_iter().chain([[127, 0, 0, 1]]);
    for (id, from) in (2..).zip(sources) {
        assert_eq!(c.ask(&prepare_from(id, "loopback"))["ok"], true);
        assert!(!h.admit(MAP_GUEST, RtspStep::Options), "{from:?}");
        assert!(!h.admit([203, 0, 113, 99], RtspStep::Options), "{from:?}");
        assert!(h.admit(from, RtspStep::Options), "{from:?}");
        assert!(h.admit(from, RtspStep::Setup("video".into())), "{from:?}");
        assert!(
            !h.admit(MAP_GUEST, RtspStep::Setup("audio".into())),
            "{from:?}"
        );
        assert!(h.admit(from, RtspStep::Play), "{from:?}");
    }
}

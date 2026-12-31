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

/// Another session on the LAN between the sessions is no client, whatever
/// address a prepare names: neither its own nor, for a client that came
/// through loopback, this session's address there.
#[test]
fn a_session_on_the_lan_admits_no_address_of_it() {
    covers!("F-SES-10", "F-HST-09");
    let (this, other) = ([192, 0, 2, 2], [192, 0, 2, 3]);
    let h = Harness::start_on_lan("192.0.2.2/24", "http://localhost");
    let mut c = h.greeted();
    for (id, peer) in (2..).zip(["192.0.2.3", "::ffff:192.0.2.3", "loopback", "host"]) {
        assert_eq!(c.ask(&prepare_from(id, peer))["ok"], true, "{peer}");
        for from in [other, this] {
            assert!(!h.admit(from, RtspStep::Options), "{peer}: {from:?}");
            assert!(
                !h.admit(from, RtspStep::Setup("video".into())),
                "{peer}: {from:?}"
            );
        }
    }
    // The clients elsewhere stay as they were.
    let client = [203, 0, 113, 60];
    assert_eq!(c.ask(&prepare_from(8, "203.0.113.60"))["ok"], true);
    assert!(!h.admit(other, RtspStep::Setup("video".into())));
    assert!(h.admit(client, RtspStep::Setup("video".into())));
    assert!(!h.admit(other, RtspStep::Setup("audio".into())));
    assert!(h.admit(client, RtspStep::Play));
}

/// The session's address on the LAN is none of its own: not for a client
/// that came through loopback, and not in the `hello`, from which the
/// service names the address a client on the host connects to. Here the
/// machine's own address stands for it.
#[test]
fn the_lan_address_is_not_one_of_the_sessions_own() {
    covers!("F-SES-10", "F-HST-09");
    let Some(own) = own_addresses().first().copied() else {
        return;
    };
    let cidr = format!("{}.{}.{}.{}/24", own[0], own[1], own[2], own[3]);
    let h = Harness::start_on_lan(&cidr, "http://localhost");
    let mut c = h.connect();
    let hello = c.ask(r#"{"type":"hello","id":1,"contract":3,"peer":"service"}"#);
    let named = hello["addresses"].as_array().cloned().unwrap_or_default();
    let own_text = IpAddr::from(own).to_string();
    assert!(!named.iter().any(|a| *a == *own_text), "{hello}");
    assert_eq!(c.ask(&prepare_from(2, "loopback"))["ok"], true);
    assert!(!h.admit(own, RtspStep::Options));
    assert!(h.admit([127, 0, 0, 1], RtspStep::Options));
}

#[test]
fn prepare_with_a_rate_that_is_no_form_of_fps_is_a_bad_request() {
    covers!("F-HST-08");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let line = prepare_line(2, "steamdeck", None);
    let line = line.replace(r#""fps":60"#, r#""fps":60,"fps_millihz":59000"#);
    assert!(line.contains("fps_millihz"), "{line}");
    let answer = c.ask(&line);
    assert_eq!(answer["error"]["code"], "bad_request", "{answer}");
    assert!(h.engine.book().launches.is_empty());
}

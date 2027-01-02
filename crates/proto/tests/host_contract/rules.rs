//! The framing, the version rule, the streamer's peer rule and the names
//! the session contracts must not carry.

use podstage_proto::host::{
    CONTRACT, ErrorAnswer, HelloRequest, HostCode, Incoming, MAX_LINE_BYTES, Peer, StreamEvent,
    compatible, decode_request, peer_admitted, read_incoming,
};
use podstage_testkit::covers;
use serde_json::json;

use super::{CONTRACT_FILE, contract, hello_answer, prepare_full, samples, streaming};

#[test]
fn test_framing_is_one_bounded_line_with_a_readable_id() {
    covers!("R-HST-01");
    let c = contract();
    assert_eq!(c.limits["max_line_bytes"], MAX_LINE_BYTES as u64);
    let refused = |line: &str| decode_request(line).unwrap_err().into_answer();

    // A request padded to the limit is read; one byte more is not, and the
    // answer carries id 0 because the line was not read.
    let line = json!({"id": 1, "type": "status"}).to_string();
    let padded = format!("{line}{}", " ".repeat(MAX_LINE_BYTES - line.len()));
    assert_eq!(decode_request(&padded).unwrap().id(), 1);
    let long = refused(&format!("{padded} "));
    assert_eq!(
        (long.id, long.error.code.known()),
        (0, Some(HostCode::BadRequest))
    );

    for line in [
        "",
        "not json",
        "[1]",
        "{\"type\":\"status\"}",
        "{\"id\":\"1\",\"type\":\"status\"}",
        "{\"id\":0,\"type\":\"status\"}",
        "{\"id\":-1,\"type\":\"status\"}",
        "{\"id\":1.5,\"type\":\"status\"}",
    ] {
        let e = refused(line);
        assert_eq!(
            (e.id, e.error.code.known(), e.ok),
            (0, Some(HostCode::BadRequest), false),
            "{line:?}"
        );
    }
    let e = refused("{\"id\":7}");
    assert_eq!(
        (e.id, e.error.code.known()),
        (7, Some(HostCode::BadRequest))
    );
    let e = refused("{\"id\":7,\"type\":\"launch\"}");
    assert_eq!(
        (e.id, e.error.code.known()),
        (7, Some(HostCode::UnknownMessage))
    );
    assert_eq!(e.error.status, HostCode::UnknownMessage.status());
    let e = refused("{\"id\":8,\"type\":\"prepare\"}");
    assert_eq!(
        (e.id, e.error.code.known()),
        (8, Some(HostCode::BadRequest))
    );

    for s in samples() {
        for v in [&s.full, &s.minimal] {
            let line = serde_json::to_string(v).unwrap();
            assert!(
                !line.contains('\n') && line.len() <= MAX_LINE_BYTES,
                "{}",
                s.name
            );
        }
    }
    let event = serde_json::to_string(&StreamEvent::new(streaming())).unwrap();
    assert!(
        matches!(read_incoming(&event).unwrap(), Incoming::Event(e) if e.stream == streaming())
    );
    let failed = serde_json::to_string(&ErrorAnswer::new(4, HostCode::Internal, "x")).unwrap();
    assert!(matches!(read_incoming(&failed).unwrap(), Incoming::Failed(e) if e.id == 4));
    assert!(read_incoming("{\"ok\":true}").is_err());
    assert!(read_incoming("{\"id\":1}").is_err());
    assert!(read_incoming(&" ".repeat(MAX_LINE_BYTES + 1)).is_err());
}

#[test]
fn test_hello_refuses_another_contract_version() {
    covers!("R-HST-02");
    let c = contract();
    assert_eq!(CONTRACT, c.version);
    assert!(compatible(CONTRACT));
    assert!(!compatible(CONTRACT + 1) && !compatible(0));

    let other = HelloRequest {
        id: 1,
        contract: CONTRACT + 1,
        peer: None,
    };
    let e = other.check().unwrap_err();
    assert_eq!(
        (e.id, e.error.code.known()),
        (1, Some(HostCode::ContractMismatch))
    );
    assert_eq!(e.contract, Some(CONTRACT));
    HelloRequest {
        contract: CONTRACT,
        ..other
    }
    .check()
    .unwrap();

    let mut answer = hello_answer();
    answer.check().unwrap();
    answer.contract = CONTRACT + 1;
    assert!(
        answer
            .check()
            .unwrap_err()
            .contains(&format!("{}", CONTRACT + 1))
    );

    let notes = c.notes.join("\n");
    for part in [
        "contract_mismatch",
        "first request",
        "io.podstage.host-contract",
    ] {
        assert!(notes.contains(part), "notes lack {part}");
    }
}

#[test]
fn test_peer_rule_admits_only_peers_outside_the_app_sandbox() {
    covers!("R-HST-03");
    // pid 0: the peer is outside the streamer's pid namespace (service, CLI).
    assert!(peer_admitted(0, None));
    // A process of the session itself, outside the app sandbox.
    assert!(peer_admitted(4242, Some(true)));
    // The app sandbox: a child pid namespace.
    assert!(!peer_admitted(4242, Some(false)));
    // The namespace link could not be read.
    assert!(!peer_admitted(4242, None));
    assert!(!peer_admitted(-1, Some(true)));

    let c = contract();
    let rule = c
        .notes
        .iter()
        .find(|n| n.starts_with("Peer check (normative)"));
    let rule = rule.expect("the normative peer note");
    for part in [
        "SO_PEERCRED",
        "/proc/self/ns/pid",
        "pid is 0",
        "without an answer",
        "uid is not checked",
    ] {
        assert!(rule.contains(part), "peer rule lacks {part}");
    }
    let open = c.notes.iter().find(|n| n.starts_with("Peer check, open"));
    assert!(open.is_some_and(|n| n.contains("SO_PEERPIDFD")));
}

#[test]
fn test_no_stream_implementation_names_in_the_session_contracts() {
    covers!("R-HST-01");
    let banned: Vec<String> = ["sun", "moon"]
        .iter()
        .map(|p| format!("{p}shine"))
        .collect();
    let files = [
        ("contracts/host-v3.json", CONTRACT_FILE),
        (
            "contracts/session-files-v1.json",
            include_str!("../../../../contracts/session-files-v1.json"),
        ),
        ("host.rs", include_str!("../../src/host.rs")),
        ("host/wire.rs", include_str!("../../src/host/wire.rs")),
        ("host/head.rs", include_str!("../../src/host/head.rs")),
        (
            "session_files/limits.rs",
            include_str!("../../src/session_files/limits.rs"),
        ),
        (
            "session_files.rs",
            include_str!("../../src/session_files.rs"),
        ),
        (
            "session_files/vault.rs",
            include_str!("../../src/session_files/vault.rs"),
        ),
        (
            "session_files/prefix.rs",
            include_str!("../../src/session_files/prefix.rs"),
        ),
    ];
    for (name, text) in files {
        let lower = text.to_lowercase();
        for b in &banned {
            assert!(!lower.contains(b.as_str()), "{name} names {b}");
        }
    }
}

#[test]
fn test_a_peer_is_an_address_host_or_loopback_as_the_socket_shows_it() {
    covers!("F-TKT-09", "F-HST-09");
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    let lan = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 60));
    let host = [
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
        "fd00::50".parse().unwrap(),
    ];
    // Loopback, also mapped, is the loopback class.
    for local in [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::new(127, 3, 4, 5)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()),
    ] {
        assert_eq!(Peer::of(local, &host), Peer::Loopback, "{local}");
        assert_eq!(Peer::of(local, &[]), Peer::Loopback, "{local}");
    }
    // An address of a host interface, also mapped, is the host class.
    for own in [
        host[0],
        IpAddr::V6(Ipv4Addr::new(192, 168, 1, 50).to_ipv6_mapped()),
        host[1],
    ] {
        assert_eq!(Peer::of(own, &host), Peer::Host, "{own}");
    }
    // A host in the LAN stays itself, as plain IPv4; so does pasta's
    // map-guest address, which on the host names no interface of it.
    assert_eq!(Peer::of(lan, &host), Peer::Address(lan));
    let mapped = IpAddr::V6(Ipv4Addr::new(192, 0, 2, 60).to_ipv6_mapped());
    assert_eq!(Peer::of(mapped, &host), Peer::Address(lan));
    let map_guest = IpAddr::V4(Ipv4Addr::new(169, 254, 1, 2));
    assert_eq!(Peer::of(map_guest, &host), Peer::Address(map_guest));
    // Without the host's addresses a host address is no local address.
    assert_eq!(Peer::of(host[0], &[]), Peer::Address(host[0]));
    // On the wire: the address's text, `host` or `loopback`, nothing else.
    assert_eq!(serde_json::to_value(Peer::Host).unwrap(), "host");
    assert_eq!(serde_json::to_value(Peer::Loopback).unwrap(), "loopback");
    assert_eq!(
        serde_json::to_value(Peer::Address(lan)).unwrap(),
        "192.0.2.60"
    );
    for text in ["host", "loopback", "192.0.2.60", "fd00::50"] {
        let peer: Peer = serde_json::from_value(text.into()).unwrap();
        assert_eq!(serde_json::to_value(peer).unwrap(), text);
    }
    for bad in ["local", "Host", "LOOPBACK", "", "192.168.1"] {
        assert!(serde_json::from_value::<Peer>(bad.into()).is_err(), "{bad}");
    }
    assert!(serde_json::from_value::<Peer>(serde_json::json!(1)).is_err());
}

/// The key admits its holder to the session's input: no `Debug` of a request
/// (a log line, a test failure) shows it.
#[test]
fn test_prepare_debug_leaves_the_key_out() {
    covers!("F-TKT-03");
    let full = prepare_full();
    let shown = format!("{full:?}");
    assert!(!shown.contains(&full.keys.key), "{shown}");
    assert!(shown.contains("<redacted>"), "{shown}");
}

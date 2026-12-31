//! `contracts/host-v3.json` against `podstage_proto::host`: every object
//! through a full and a minimal sample, the messages of each direction, the
//! codes and the unknown-key rule. The head's messages are in
//! `host_contract/head.rs`, `browser.prepare` in `host_contract/browser.rs`,
//! framing, version and peer rule in `host_contract/rules.rs`.

use std::fmt::Debug;
use std::net::Ipv4Addr;

use podstage_proto::contract::{Contract, check_object};
use podstage_proto::host::{
    AppCommand, Audio, CONTRACT, CallType, CancelRequest, Capabilities, Codec, DoneAnswer,
    ErrorAnswer, EventType, Failure, FromHead, HeadCall, HeadLine, HelloAnswer, HelloRequest,
    HostCode, Incoming, Keys, Link, MessageType, Mode, Peer, PlainRequest, PrepareAnswer,
    PrepareRequest, Refusal, Request, StatusAnswer, StreamEvent, StreamPhase, StreamState,
    decode_request, read_from_head, read_from_service, read_incoming,
};
use podstage_proto::ids::Sid;
use podstage_testkit::covers;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[path = "host_contract/browser.rs"]
mod browser;
#[path = "host_contract/head.rs"]
mod head;
#[path = "host_contract/probe.rs"]
mod probe;
#[path = "host_contract/rules.rs"]
mod rules;

pub(crate) const CONTRACT_FILE: &str = include_str!("../../../contracts/host-v3.json");

pub(crate) fn contract() -> Contract {
    Contract::load(CONTRACT_FILE).unwrap()
}

pub(crate) struct Sample {
    name: &'static str,
    full: Value,
    minimal: Value,
}

/// Serialises both values; each must read back equal, or the type writes a
/// field it cannot read.
pub(crate) fn sample<T>(name: &'static str, full: T, minimal: T) -> Sample
where
    T: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let full_v = serde_json::to_value(&full).unwrap();
    let minimal_v = serde_json::to_value(&minimal).unwrap();
    assert_eq!(
        serde_json::from_value::<T>(full_v.clone()).unwrap(),
        full,
        "{name}"
    );
    assert_eq!(
        serde_json::from_value::<T>(minimal_v.clone()).unwrap(),
        minimal,
        "{name}"
    );
    Sample {
        name,
        full: full_v,
        minimal: minimal_v,
    }
}

pub(crate) fn mode() -> Mode {
    Mode {
        width: 1280,
        height: 800,
        fps: 60,
        fps_millihz: None,
    }
}

pub(crate) fn prepare_full() -> PrepareRequest {
    PrepareRequest {
        id: 2,
        device: Some("9f".repeat(32)),
        app_id: 1_234_567,
        mode: mode(),
        keys: Keys {
            key: "00112233445566778899aabbccddeeff".into(),
            key_id: -5,
        },
        audio: Audio {
            channels: 2,
            mask: 3,
        },
        hdr: true,
        bitrate_kbps: Some(20_000),
        app: Some(AppCommand {
            title: "Example Game".into(),
            command: vec!["/home/player/.local/share/podstage/bin/podstage".into()],
            steam_integration: true,
        }),
        peer: CLIENT,
    }
}

/// A client in the LAN.
pub(crate) const CLIENT: Peer =
    Peer::Address(std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 60)));

fn prepare_minimal() -> PrepareRequest {
    PrepareRequest {
        device: None,
        bitrate_kbps: None,
        app: None,
        hdr: false,
        ..prepare_full()
    }
}

pub(crate) fn streaming() -> StreamState {
    StreamState {
        state: StreamPhase::Streaming.into(),
        device: Some("ab".repeat(32)),
        app_id: Some(1_234_567),
        since: 981_173_106,
        mode: Some(mode()),
        codec: Some(Codec::Hevc.into()),
    }
}

fn idle() -> StreamState {
    StreamState {
        state: StreamPhase::Idle.into(),
        device: None,
        app_id: None,
        since: 981_173_106,
        mode: None,
        codec: None,
    }
}

pub(crate) fn hello_answer() -> HelloAnswer {
    HelloAnswer {
        id: 1,
        ok: true,
        contract: CONTRACT,
        build: "podstage 0.10.5".into(),
        session: Sid::parse("stream-a").unwrap(),
        capabilities: Capabilities {
            codecs: 0x0101,
            hdr: false,
            pyrowave: true,
            fps_millihz: false,
        },
        addresses: vec![Ipv4Addr::new(192, 168, 1, 50)],
        probe: None,
    }
}

pub(crate) fn samples() -> Vec<Sample> {
    let hello = HelloRequest {
        id: 1,
        contract: CONTRACT,
        peer: Some("service".into()),
    };
    let caps = hello_answer().capabilities;
    let failure = Failure::new(HostCode::InUse, "in use by another device");
    let mut out = vec![
        sample(
            "HelloRequest",
            Request::Hello(hello.clone()),
            Request::Hello(HelloRequest {
                peer: None,
                ..hello
            }),
        ),
        sample(
            "PrepareRequest",
            Request::Prepare(prepare_full()),
            Request::Prepare(prepare_minimal()),
        ),
        sample(
            "CancelRequest",
            Request::Cancel(CancelRequest {
                id: 3,
                device: Some("steamdeck".into()),
            }),
            Request::Cancel(CancelRequest {
                id: 3,
                device: None,
            }),
        ),
        sample(
            "PlainRequest",
            Request::Stop(PlainRequest { id: 4 }),
            Request::Status(PlainRequest { id: 5 }),
        ),
        sample("Mode", probe::exact_mode(), mode()),
        sample("Keys", prepare_full().keys, prepare_full().keys),
        sample("Audio", prepare_full().audio, prepare_full().audio),
        sample(
            "AppCommand",
            prepare_full().app.unwrap(),
            AppCommand {
                title: "Demo Racer".into(),
                command: vec![],
                steam_integration: false,
            },
        ),
        sample("HelloAnswer", probe::hello_no_codec(), head::hello_answer()),
        sample("Capabilities", caps, caps),
        probe::sample_problem(),
        sample(
            "PrepareAnswer",
            PrepareAnswer::new(2, 52026, true),
            PrepareAnswer::new(2, 52026, false),
        ),
        sample("DoneAnswer", DoneAnswer::new(3), DoneAnswer::new(4)),
        sample(
            "StatusAnswer",
            StatusAnswer::new(5, streaming()),
            StatusAnswer::new(5, idle()),
        ),
        sample(
            "ErrorAnswer",
            HelloRequest {
                id: 2,
                contract: CONTRACT + 1,
                peer: None,
            }
            .check()
            .unwrap_err(),
            ErrorAnswer::new(0, HostCode::BadRequest, "line is no JSON"),
        ),
        sample("Failure", failure.clone(), failure),
        sample("StreamState", streaming(), idle()),
        sample(
            "StreamEvent",
            StreamEvent::new(streaming()),
            StreamEvent::new(idle()),
        ),
    ];
    out.extend(head::samples());
    out.extend(browser::samples());
    out
}

/// Reads a line from the head as the service does on its proven,
/// subscribed connection: the line, or the answer to send.
pub(crate) fn head_line(line: &str) -> Result<HeadLine<HeadCall>, Refusal> {
    let mut link = Link::new();
    link.send(MessageType::Hello).unwrap();
    link.prove();
    link.send(MessageType::Subscribe).unwrap();
    match read_from_head(&link, line) {
        FromHead::Line(l) => Ok(l),
        FromHead::Answer(r) => Err(r),
        FromHead::Silent => panic!("silent on a proven link: {line}"),
    }
}

/// Reads a request line as the reader of `direction` does (the streamer,
/// the head, the service); the message name and id it read, or the answer
/// to send.
pub(crate) fn read_as(direction: &str, line: &str) -> Result<(String, u64), ErrorAnswer> {
    let answer = Refusal::into_answer;
    match direction {
        "service_to_session" => decode_request(line)
            .map(|r| (r.message().as_str().to_owned(), r.id()))
            .map_err(answer),
        "service_to_head" => match read_from_service(line).map_err(answer)? {
            HeadLine::Request(r) => Ok((r.message().as_str().to_owned(), r.id())),
            other => panic!("{direction}: not read as a request: {other:?}"),
        },
        "head_to_service" => match head_line(line).map_err(answer)? {
            HeadLine::Request(c) => Ok((c.call().as_str().to_owned(), c.id())),
            other => panic!("{direction}: not read as a request: {other:?}"),
        },
        other => panic!("no reader for {other}"),
    }
}

#[test]
fn test_host_objects_match_the_contract() {
    covers!("R-HST-01");
    let c = contract();
    let samples = samples();
    let mut names: Vec<&str> = samples.iter().map(|s| s.name).collect();
    names.sort_unstable();
    let want: Vec<&str> = c.objects.keys().map(String::as_str).collect();
    assert_eq!(names, want, "one sample per contract object");
    let mut failures = Vec::new();
    for s in &samples {
        if let Err(e) = check_object(&c, s.name, &s.full, &s.minimal) {
            failures.push(e);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_host_messages_match_the_rust_side() {
    covers!("R-HST-01");
    let c = contract();
    let samples = samples();
    let full = |object: &str| {
        samples
            .iter()
            .find(|s| s.name == object)
            .unwrap()
            .full
            .clone()
    };
    let built = |direction: &str| -> Vec<&str> {
        c.messages
            .iter()
            .filter(|m| m.direction == direction && m.request.is_some())
            .map(|m| m.name.as_str())
            .collect()
    };
    let names = |all: &[MessageType]| -> Vec<&str> { all.iter().map(|m| m.as_str()).collect() };
    let calls: Vec<&str> = CallType::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(
        built("service_to_session"),
        names(MessageType::SESSION),
        "what the streamer runs, in order"
    );
    assert_eq!(
        built("service_to_head"),
        names(MessageType::HEAD),
        "what the head runs, in order"
    );
    assert_eq!(
        built("head_to_service"),
        calls,
        "the head's calls, in order"
    );
    assert_eq!(c.enums["MessageType"], names(MessageType::ALL));
    assert_eq!(c.enums["CallType"], calls);
    let mut either = names(MessageType::SESSION);
    either.extend(names(MessageType::HEAD));
    either.sort_unstable();
    either.dedup();
    let mut all = names(MessageType::ALL);
    all.sort_unstable();
    assert_eq!(all, either, "every request the service sends has a reader");

    for spec in c
        .messages
        .iter()
        .filter(|m| m.request.is_some() && m.direction != "session_to_service")
    {
        let mut line = full(spec.request.as_deref().unwrap());
        line["type"] = json!(spec.name);
        let (name, id) = read_as(&spec.direction, &line.to_string()).unwrap();
        assert_eq!(name, spec.name);
        assert_eq!(id, line["id"].as_u64().unwrap());
        let answer = &c.objects[spec.answer.as_deref().unwrap()];
        for key in ["id", "ok"] {
            assert!(answer.required.iter().any(|f| f == key), "{}", spec.name);
        }
    }
    let events: Vec<_> = c
        .messages
        .iter()
        .filter(|m| m.direction == "session_to_service")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name, EventType::Stream.as_str());
    assert_eq!(events[0].request.as_deref(), Some("StreamEvent"));
    assert_eq!(events[0].answer, None);
    for m in c.messages.iter().filter(|m| m.request.is_none()) {
        let note = m.note.as_deref().unwrap_or("");
        assert!(note.contains("not built"), "{}: {note}", m.name);
    }
}

#[test]
fn test_every_answer_has_id_and_ok() {
    covers!("R-HST-01");
    let c = contract();
    let answers: Vec<&str> = c
        .messages
        .iter()
        .filter_map(|m| m.answer.as_deref())
        .collect();
    let answer = |n: &str| n.ends_with("Answer") || answers.contains(&n);
    for (name, o) in c.objects.iter().filter(|(n, _)| answer(n)) {
        assert_eq!(
            o.fields.get("id").map(String::as_str),
            Some("integer"),
            "{name}"
        );
        assert_eq!(
            o.fields.get("ok").map(String::as_str),
            Some("boolean"),
            "{name}"
        );
        assert!(o.required.iter().any(|f| f == "id"), "{name}");
        assert!(o.required.iter().any(|f| f == "ok"), "{name}");
    }
    let error = &c.objects["ErrorAnswer"];
    assert_eq!(error.fields["error"], "Failure");
    let failure = &c.objects["Failure"];
    assert_eq!(failure.required, ["code", "status", "text"]);
    let e = serde_json::to_value(ErrorAnswer::new(9, HostCode::LaunchFailed, "no app")).unwrap();
    assert_eq!(
        e,
        json!({"id": 9, "ok": false, "error": {"code": "launch_failed", "status": 500, "text": "no app"}})
    );
}

#[test]
fn test_host_codes_match_the_contract() {
    covers!("R-HST-01");
    let c = contract();
    let rust: Vec<(String, u16)> = HostCode::ALL
        .iter()
        .map(|k| (k.as_str().to_owned(), k.status()))
        .collect();
    let file: Vec<(String, u16)> = c.codes.iter().map(|(k, v)| (k.clone(), *v)).collect();
    let mut sorted = rust.clone();
    sorted.sort();
    assert_eq!(sorted, file);
    for spec in &c.messages {
        for code in &spec.codes {
            assert!(c.codes.contains_key(code), "{}: {code}", spec.name);
        }
    }
}

/// Adds `key` to the object at the JSON pointer `at` of `v` (`""` is the
/// top).
pub(crate) fn with_key(v: &Value, at: &str, key: &str, value: Value) -> Value {
    let mut out = v.clone();
    let object = out.pointer_mut(at).unwrap().as_object_mut().unwrap();
    object.insert(key.into(), value);
    out
}

#[test]
fn test_requests_refuse_unknown_keys_and_answers_ignore_them() {
    covers!("R-HST-01");
    let c = contract();
    let samples = samples();
    let object = |name: &str| samples.iter().find(|s| s.name == name).unwrap();
    // Every request of every direction, read by its reader; the nested
    // objects each one carries.
    let nested: [(&str, &[&str]); 6] = [
        ("prepare", &["/mode", "/keys", "/audio", "/app"]),
        ("browser.prepare", &["/mode", "/app"]),
        ("devices.set", &["/devices/0"]),
        ("apps.set", &["/apps/0"]),
        ("head.launch", &["/mode", "/keys", "/audio"]),
        ("head.resume", &["/keys", "/audio"]),
    ];
    for spec in c
        .messages
        .iter()
        .filter(|m| m.request.is_some() && m.direction != "session_to_service")
    {
        let s = object(spec.request.as_deref().unwrap());
        let mut lines = Vec::new();
        for v in [&s.full, &s.minimal] {
            let mut v = v.clone();
            v["type"] = json!(spec.name);
            read_as(&spec.direction, &v.to_string()).unwrap();
            lines.push(v);
        }
        let full = &lines[0];
        let id = full["id"].as_u64().unwrap();
        let at = nested
            .iter()
            .find(|(n, _)| *n == spec.name)
            .map_or(&[][..], |(_, at)| *at);
        for at in std::iter::once(&"").chain(at) {
            let line = with_key(full, at, "zz_unknown", json!(1)).to_string();
            let e = read_as(&spec.direction, &line).unwrap_err();
            assert_eq!(
                (e.id, e.error.code.known()),
                (id, Some(HostCode::BadRequest))
            );
            let path = at
                .trim_start_matches('/')
                .replace("/0", "[0]")
                .replace('/', ".");
            let key = if path.is_empty() {
                "zz_unknown".to_owned()
            } else {
                format!("{path}.zz_unknown")
            };
            assert!(
                e.error.text.contains(&key),
                "{}: {}",
                spec.name,
                e.error.text
            );
        }
    }
    let prepare = &object("PrepareRequest").full;
    let null_device = with_key(prepare, "", "device", Value::Null).to_string();
    assert_eq!(
        decode_request(&null_device)
            .unwrap_err()
            .into_answer()
            .error
            .code,
        HostCode::BadRequest
    );

    let answers = [
        ("HelloAnswer", "/capabilities"),
        ("StatusAnswer", "/stream/mode"),
        ("ErrorAnswer", "/error"),
        ("StreamEvent", "/mode"),
        ("PrepareAnswer", ""),
    ];
    for (name, nested) in answers {
        let full = &object(name).full;
        let top = with_key(full, "", "zz_unknown", json!(1));
        let deep = with_key(&top, nested, "zz_unknown", json!([1]));
        let line = deep.to_string();
        match read_incoming(&line).unwrap() {
            Incoming::Answer { id, body } => {
                assert_eq!(id, full["id"].as_u64().unwrap());
                let back = match name {
                    "HelloAnswer" => {
                        serde_json::to_value(serde_json::from_value::<HelloAnswer>(body).unwrap())
                    }
                    "StatusAnswer" => {
                        serde_json::to_value(serde_json::from_value::<StatusAnswer>(body).unwrap())
                    }
                    _ => {
                        serde_json::to_value(serde_json::from_value::<PrepareAnswer>(body).unwrap())
                    }
                };
                assert_eq!(&back.unwrap(), full, "{name}");
            }
            Incoming::Failed(e) => assert_eq!(&serde_json::to_value(e).unwrap(), full),
            Incoming::Event(e) => assert_eq!(&serde_json::to_value(e).unwrap(), full),
            Incoming::UnknownEvent(name) => panic!("{name}: read as an unknown event"),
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

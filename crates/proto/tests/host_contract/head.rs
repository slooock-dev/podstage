//! The head's messages on `head.sock`: every request and call through the
//! reader of the side that receives it, the answers through the reader of
//! the side that waits for them, unknown calls and the strict `apps` field.

use std::fmt::Debug;

use podstage_proto::host::{
    AppsSetRequest, CONTRACT, DevicesSetRequest, DoneAnswer, ErrorAnswer, HeadApp, HeadCall,
    HeadCancel, HeadDevice, HeadLaunch, HeadLine, HeadRequest, HeadResume, HelloAnswer,
    HelloRequest, HostCode, LAUNCH_ANSWER_S, MessageType, PairDone, PairPinRequest, Pending,
    PendingAnswer, PermittedApps, PlainRequest, PrepareAnswer, decode_request, read_from_service,
};
use podstage_proto::ids::{DeviceId, Sid};
use podstage_testkit::covers;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{Sample, contract, head_line, mode, prepare_full, sample, with_key};

const CERT: &str =
    "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUZXhhbXBsZQ==\n-----END CERTIFICATE-----\n";

fn sha(byte: &str) -> String {
    byte.repeat(32)
}

fn steamdeck() -> HeadDevice {
    HeadDevice {
        id: DeviceId::parse("0a1b2c3d").unwrap(),
        name: "steamdeck".into(),
        cert_sha256: sha("ab"),
        cert: CERT.into(),
        apps: PermittedApps::Only(vec![1_234_567, 42]),
    }
}

fn tablet() -> HeadDevice {
    HeadDevice {
        id: DeviceId::parse("4e5f6a7b").unwrap(),
        name: "tablet".into(),
        cert_sha256: sha("cd"),
        cert: CERT.into(),
        apps: PermittedApps::All,
    }
}

fn streamed_app() -> HeadApp {
    HeadApp {
        app_id: 1_234_567,
        title: "stream-a".into(),
        running: true,
        streaming: Some(sha("ab")),
    }
}

fn idle_app() -> HeadApp {
    HeadApp {
        app_id: 42,
        title: "stream-b".into(),
        running: false,
        streaming: None,
    }
}

fn launch() -> HeadLaunch {
    let p = prepare_full();
    HeadLaunch {
        id: 3,
        device: sha("ab"),
        app_id: 1_234_567,
        mode: mode(),
        keys: p.keys,
        audio: p.audio,
        hdr: true,
        bitrate_kbps: Some(20_000),
        peer: super::CLIENT,
    }
}

fn resume() -> HeadResume {
    let p = prepare_full();
    HeadResume {
        id: 4,
        device: sha("ab"),
        app_id: 1_234_567,
        keys: p.keys,
        audio: p.audio,
        hdr: true,
        peer: super::CLIENT,
    }
}

fn cancel() -> HeadCancel {
    HeadCancel {
        id: 5,
        device: sha("ab"),
    }
}

fn pair_done() -> PairDone {
    PairDone::new(6, CERT, sha("cd"), "tablet")
}

fn pending() -> Pending {
    Pending {
        request: "5f1c9a0e".into(),
        name: "tablet".into(),
        address: "192.168.1.50".parse().unwrap(),
        since: 981_173_106,
    }
}

/// The head's hello answer: session `_head`.
pub(crate) fn hello_answer() -> HelloAnswer {
    HelloAnswer {
        session: Sid::HEAD,
        build: "podstage-host 0.10.5".into(),
        addresses: Vec::new(),
        ..super::hello_answer()
    }
}

pub(crate) fn samples() -> Vec<Sample> {
    let devices = |devices| HeadRequest::DevicesSet(DevicesSetRequest { id: 2, devices });
    let apps = |apps| HeadRequest::AppsSet(AppsSetRequest { id: 3, apps });
    let pin = HeadRequest::PairPin(PairPinRequest {
        id: 6,
        request: "5f1c9a0e".into(),
        pin: "1234".into(),
    });
    let plain_launch = HeadLaunch {
        hdr: false,
        bitrate_kbps: None,
        ..launch()
    };
    vec![
        sample("HeadDevice", steamdeck(), tablet()),
        sample(
            "DevicesSetRequest",
            devices(vec![steamdeck(), tablet()]),
            devices(vec![]),
        ),
        sample("HeadApp", streamed_app(), idle_app()),
        sample(
            "AppsSetRequest",
            apps(vec![streamed_app(), idle_app()]),
            apps(vec![]),
        ),
        sample("PairPinRequest", pin.clone(), pin),
        sample("PairDone", pair_done(), pair_done()),
        sample(
            "PendingAnswer",
            PendingAnswer::new(7, vec![pending()]),
            PendingAnswer::new(7, vec![]),
        ),
        sample("Pending", pending(), pending()),
        sample(
            "HeadLaunch",
            HeadCall::Launch(launch()),
            HeadCall::Launch(plain_launch),
        ),
        sample(
            "HeadResume",
            HeadCall::Resume(resume()),
            HeadCall::Resume(HeadResume {
                hdr: false,
                ..resume()
            }),
        ),
        sample(
            "HeadCancel",
            HeadCall::Cancel(cancel()),
            HeadCall::Cancel(cancel()),
        ),
    ]
}

fn text(v: &impl Serialize) -> String {
    let line = serde_json::to_string(v).unwrap();
    assert!(!line.contains('\n'), "{line}");
    line
}

/// An answer of the head as the service reads it, an unknown key added.
fn from_head<T: DeserializeOwned>(answer: &impl Serialize) -> T {
    let v = with_key(
        &serde_json::to_value(answer).unwrap(),
        "",
        "zz_unknown",
        json!(1),
    );
    match head_line(&v.to_string()).unwrap() {
        HeadLine::Answer { body, .. } => serde_json::from_value(body).unwrap(),
        other => panic!("not an answer: {other:?}"),
    }
}

/// An answer of the service as the head reads it, an unknown key added.
fn from_service<T: DeserializeOwned + PartialEq + Debug + Serialize>(answer: &T) {
    let v = with_key(
        &serde_json::to_value(answer).unwrap(),
        "",
        "zz_unknown",
        json!(1),
    );
    match read_from_service(&v.to_string()).unwrap() {
        HeadLine::Answer { body, .. } => {
            assert_eq!(&serde_json::from_value::<T>(body).unwrap(), answer);
        }
        other => panic!("not an answer: {other:?}"),
    }
}

/// The PIN names the request it was typed for, and each waiting request
/// shows where it came from: both are required.
#[test]
fn test_a_pin_names_its_request_and_a_request_its_address() {
    covers!("R-HST-01", "F-HST-03");
    let pin = HeadRequest::PairPin(PairPinRequest {
        id: 6,
        request: "5f1c9a0e".into(),
        pin: "1234".into(),
    });
    assert_eq!(
        serde_json::to_value(&pin).unwrap(),
        json!({"type": "pair.pin", "id": 6, "request": "5f1c9a0e", "pin": "1234"})
    );
    assert_eq!(
        serde_json::to_value(pending()).unwrap(),
        json!({"request": "5f1c9a0e", "name": "tablet", "address": "192.168.1.50",
            "since": 981_173_106})
    );
    assert!(read_from_service(r#"{"type":"pair.pin","id":6,"pin":"1234"}"#).is_err());
    assert!(serde_json::from_value::<Pending>(json!({"name": "tablet", "since": 1})).is_err());
}

#[test]
fn test_head_messages_round_trip() {
    covers!("R-HST-01");
    // What the service sends, as the head reads it.
    let requests = [
        HeadRequest::Hello(HelloRequest {
            id: 1,
            contract: CONTRACT,
            peer: Some("service".into()),
        }),
        HeadRequest::Subscribe(PlainRequest { id: 2 }),
        HeadRequest::DevicesSet(DevicesSetRequest {
            id: 3,
            devices: vec![steamdeck(), tablet()],
        }),
        HeadRequest::AppsSet(AppsSetRequest {
            id: 4,
            apps: vec![streamed_app(), idle_app()],
        }),
        HeadRequest::PairPin(PairPinRequest {
            id: 5,
            request: "5f1c9a0e".into(),
            pin: "1234".into(),
        }),
        HeadRequest::PairPending(PlainRequest { id: 6 }),
    ];
    let sent: Vec<MessageType> = requests.iter().map(HeadRequest::message).collect();
    assert_eq!(sent, MessageType::HEAD);
    for (i, r) in requests.into_iter().enumerate() {
        assert_eq!(r.id(), i as u64 + 1);
        assert_eq!(read_from_service(&text(&r)).unwrap(), HeadLine::Request(r));
    }

    // The head's calls, as the service reads them.
    let calls = [
        HeadCall::Launch(launch()),
        HeadCall::Launch(HeadLaunch {
            bitrate_kbps: None,
            ..launch()
        }),
        HeadCall::Resume(resume()),
        HeadCall::Cancel(cancel()),
    ];
    for c in calls {
        assert_eq!(head_line(&text(&c)).unwrap(), HeadLine::Request(c));
    }
    assert_eq!(
        serde_json::to_value(HeadCall::Cancel(cancel())).unwrap(),
        json!({"type": "head.cancel", "id": 5, "device": sha("ab")})
    );
    assert_eq!(
        serde_json::to_value(HeadRequest::PairPending(PlainRequest { id: 6 })).unwrap(),
        json!({"type": "pair.pending", "id": 6})
    );

    // Answers the service waits for, from the head.
    assert_eq!(from_head::<HelloAnswer>(&hello_answer()), hello_answer());
    assert_eq!(
        from_head::<DoneAnswer>(&DoneAnswer::new(3)),
        DoneAnswer::new(3)
    );
    assert_eq!(from_head::<PairDone>(&pair_done()), pair_done());
    let waiting = PendingAnswer::new(6, vec![pending()]);
    assert_eq!(from_head::<PendingAnswer>(&waiting), waiting);
    let none = ErrorAnswer::new(5, HostCode::NoPending, "no pairing waits for a PIN");
    assert_eq!(head_line(&text(&none)).unwrap(), HeadLine::Failed(none));

    // Answers the head waits for, from the service. A refused launch keeps
    // the status of the refusal: it becomes Moonlight's failure.
    from_service(&PrepareAnswer::new(3, 52026, false));
    from_service(&DoneAnswer::new(5));
    let mut refused = ErrorAnswer::new(3, HostCode::LaunchFailed, "stream-b is not allowed.");
    refused.error.status = 403;
    assert_eq!(
        read_from_service(&text(&refused)).unwrap(),
        HeadLine::Failed(refused)
    );

    // The head names itself _head; no sandbox, state file or API object
    // carries the name.
    assert_eq!(Sid::HEAD.as_str(), "_head");
    assert!(Sid::parse("_head").is_err());
    assert!(serde_json::from_value::<Sid>(json!("_head")).is_err());

    // A launch is answered before moonlight-qt gives up (120 s).
    let c = contract();
    assert_eq!(c.limits["launch_answer_s"], LAUNCH_ANSWER_S);
    assert_eq!(LAUNCH_ANSWER_S, 110);
    for name in ["head.launch", "head.resume"] {
        let m = c.messages.iter().find(|m| m.name == name).unwrap();
        let note = m.note.as_deref().unwrap_or("");
        assert!(note.contains("launch_answer_s"), "{name}: {note}");
    }
}

#[test]
fn test_unknown_head_call_reads_as_unknown_message() {
    covers!("R-HST-01");
    let unknown = |r: Result<(), podstage_proto::host::Refusal>, what: &str| {
        let r = r.unwrap_err();
        assert!(!r.closes(), "{what}");
        let a = r.into_answer();
        assert_eq!(
            (a.id, a.error.code.known(), a.error.status),
            (7, Some(HostCode::UnknownMessage), 501),
            "{what}"
        );
    };
    let line = |name: &str| json!({"id": 7, "type": name, "device": sha("ab")}).to_string();
    // The service runs the head's calls only: a later call and every
    // request of its own direction are unknown to it.
    for name in [
        "head.zz_later",
        "prepare",
        "devices.set",
        "hello",
        "subscribe",
    ] {
        unknown(head_line(&line(name)).map(drop), name);
    }
    // The head runs neither the streamer's messages nor a call.
    for name in [
        "prepare",
        "cancel",
        "stop",
        "status",
        "head.launch",
        "zz_later",
    ] {
        unknown(read_from_service(&line(name)).map(drop), name);
    }
    // A streamer runs none of the head's messages.
    for name in [
        "devices.set",
        "apps.set",
        "pair.pin",
        "pair.pending",
        "head.cancel",
    ] {
        unknown(decode_request(&line(name)).map(drop), name);
    }
    // A known call whose body does not read is bad_request with its id.
    let e = head_line(&json!({"id": 8, "type": "head.cancel"}).to_string())
        .unwrap_err()
        .into_answer();
    assert_eq!(
        (e.id, e.error.code.known()),
        (8, Some(HostCode::BadRequest))
    );
    let c = contract();
    let rule = c
        .notes
        .iter()
        .find(|n| n.starts_with("Unknown message:"))
        .unwrap();
    for part in ["service_to_session", "service_to_head", "head_to_service"] {
        assert!(rule.contains(part), "Unknown message: lacks {part}");
    }
}

/// `peer` is required wherever a prepare arms the streamer's RTSP gate: a
/// `prepare` or `browser.prepare` without it is `bad_request` with its id
/// at the streamer, a `head.launch` or `head.resume` without it the same
/// at the service. Nothing reads it as "any address".
#[test]
fn test_a_prepare_or_head_call_without_peer_is_bad_request() {
    covers!("R-HST-01", "F-HST-09");
    let without = |v: Value| {
        let mut v = v;
        v.as_object_mut().unwrap().remove("peer").expect("peer");
        v.to_string()
    };
    let bad = |r: podstage_proto::host::Refusal, what: &str| {
        let a = r.into_answer();
        assert_eq!(
            (a.id, a.error.code.known()),
            (7, Some(HostCode::BadRequest)),
            "{what}"
        );
    };
    let mut prepare = serde_json::to_value(prepare_full()).unwrap();
    prepare["type"] = json!("prepare");
    prepare["id"] = json!(7);
    let browser = json!({
        "id": 7, "type": "browser.prepare", "app_id": 1, "host": "192.168.1.50",
        "mode": {"width": 1280, "height": 800, "fps": 60}, "peer": "loopback",
    });
    for (what, line) in [("prepare", prepare), ("browser.prepare", browser)] {
        assert!(
            decode_request(&line.to_string()).is_ok(),
            "{what} with peer"
        );
        bad(decode_request(&without(line)).map(drop).unwrap_err(), what);
    }
    let launch = serde_json::to_value(HeadCall::Launch(HeadLaunch { id: 7, ..launch() })).unwrap();
    let resume = serde_json::to_value(HeadCall::Resume(HeadResume { id: 7, ..resume() })).unwrap();
    for (what, line) in [("head.launch", launch), ("head.resume", resume)] {
        assert!(head_line(&line.to_string()).is_ok(), "{what} with peer");
        bad(head_line(&without(line)).map(drop).unwrap_err(), what);
    }
    let c = contract();
    for name in [
        "PrepareRequest",
        "BrowserPrepareRequest",
        "HeadLaunch",
        "HeadResume",
    ] {
        assert!(
            c.objects[name].required.iter().any(|f| f == "peer"),
            "{name}: peer is not required in the contract"
        );
    }
}

#[test]
fn test_apps_all_or_list_parses_strictly() {
    covers!("R-HST-01");
    let read = |v: Value| serde_json::from_value::<PermittedApps>(v);
    assert_eq!(read(json!("all")).unwrap(), PermittedApps::All);
    assert_eq!(read(json!([])).unwrap(), PermittedApps::Only(vec![]));
    assert_eq!(
        read(json!([1, 2_147_483_647])).unwrap(),
        PermittedApps::Only(vec![1, i32::MAX])
    );
    assert_eq!(
        serde_json::to_value(PermittedApps::All).unwrap(),
        json!("all")
    );
    for apps in [
        PermittedApps::All,
        PermittedApps::Only(vec![]),
        PermittedApps::Only(vec![5, 9]),
    ] {
        assert_eq!(read(serde_json::to_value(&apps).unwrap()).unwrap(), apps);
    }
    for bad in [
        json!("ALL"),
        json!("All"),
        json!(" all"),
        json!("none"),
        json!(""),
        Value::Null,
        json!(true),
        json!(5),
        json!({}),
        json!({"all": true}),
        json!(["all"]),
        json!([1.5]),
        json!(["1"]),
        json!([null]),
        json!([[1]]),
        json!([2_147_483_648_u64]),
        json!([-2_147_483_649_i64]),
    ] {
        assert!(read(bad.clone()).is_err(), "{bad} read as apps");
    }

    // In a devices.set the head refuses the whole list: no device is
    // half set.
    let mut set = serde_json::to_value(HeadRequest::DevicesSet(DevicesSetRequest {
        id: 9,
        devices: vec![steamdeck(), tablet()],
    }))
    .unwrap();
    for bad in [json!("none"), Value::Null, json!(["1"])] {
        set["devices"][1]["apps"] = bad.clone();
        let e = read_from_service(&set.to_string())
            .unwrap_err()
            .into_answer();
        assert_eq!(
            (e.id, e.error.code.known()),
            (9, Some(HostCode::BadRequest)),
            "{bad}"
        );
    }

    assert!(PermittedApps::All.allows(1) && PermittedApps::All.allows(i32::MAX));
    let only = PermittedApps::Only(vec![5]);
    assert!(only.allows(5) && !only.allows(6));
    assert!(!PermittedApps::Only(vec![]).allows(5));

    let c = contract();
    assert_eq!(
        c.objects["HeadDevice"].fields["apps"],
        "AllApps|array<integer>"
    );
    assert_eq!(c.enums["AllApps"], ["all"]);
}

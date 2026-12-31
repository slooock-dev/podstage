//! The service's side of a host link: what it reads from a streamer of
//! another build (unknown events and enum values), answers it did not
//! wait for, lines that do not read in either direction, the rule that an
//! unproven peer gets nothing but `hello`, and on `head.sock` the calls
//! that need a subscribed connection.

use std::net::Ipv4Addr;

use podstage_proto::contract::Contract;
use podstage_proto::host::{
    CONTRACT, Codec, ErrorAnswer, FromHead, HeadCall, HeadCancel, HeadLine, HelloAnswer,
    HelloRequest, HostCode, Incoming, LineError, Link, MAX_LINE_BYTES, MessageType, Open, Refusal,
    StatusAnswer, StreamPhase, decode_request, read_from_head, read_from_service, read_incoming,
};
use podstage_testkit::covers;
use serde_json::{Value, json};

fn contract() -> Contract {
    Contract::load(include_str!("../../../contracts/host-v3.json")).unwrap()
}

fn note<'a>(c: &'a Contract, start: &str) -> &'a str {
    c.notes
        .iter()
        .find(|n| n.starts_with(start))
        .unwrap_or_else(|| panic!("no note {start}"))
}

#[test]
fn test_unknown_events_are_ignored_and_unknown_values_read() {
    covers!("R-HST-01");
    let line = json!({"event": "zz_later", "anything": [1]}).to_string();
    assert_eq!(
        read_incoming(&line).unwrap(),
        Incoming::UnknownEvent("zz_later".into())
    );
    let event = json!({
        "event": "stream", "state": "zz_paused", "device": null, "app_id": null,
        "since": 981_173_106, "mode": null, "codec": "zz_codec"
    });
    let Incoming::Event(e) = read_incoming(&event.to_string()).unwrap() else {
        panic!("not an event");
    };
    assert_eq!(e.stream.state, Open::Unknown("zz_paused".into()));
    assert_eq!(e.stream.codec, Some(Open::Unknown("zz_codec".into())));
    assert_eq!(
        serde_json::to_value(&e).unwrap(),
        event,
        "written back as read"
    );

    let status = json!({"id": 3, "ok": true, "stream": {
        "state": "streaming", "device": "ab", "app_id": 5, "since": 1,
        "mode": {"width": 1, "height": 1, "fps": 1}, "codec": "zz_codec"
    }});
    let Incoming::Answer { id, body } = read_incoming(&status.to_string()).unwrap() else {
        panic!("not an answer");
    };
    assert_eq!(id, 3);
    let answer: StatusAnswer = serde_json::from_value(body).unwrap();
    assert_eq!(answer.stream.state, StreamPhase::Streaming);
    assert_eq!(answer.stream.codec, Some(Open::Unknown("zz_codec".into())));
    assert_ne!(answer.stream.codec, Some(Open::Known(Codec::H264)));

    let failed =
        json!({"id": 4, "ok": false, "error": {"code": "zz_new", "status": 503, "text": "x"}});
    let Incoming::Failed(f) = read_incoming(&failed.to_string()).unwrap() else {
        panic!("not a failure");
    };
    assert_eq!(f.error.code, Open::Unknown("zz_new".into()));
    assert_eq!(f.error.code.known(), None::<HostCode>);
    assert_eq!(f.error.status, 503);

    let c = contract();
    assert!(note(&c, "Events:").contains("does not know is ignored"));
    assert!(note(&c, "Enum values:").contains("does not refuse the line"));
    let changes = note(&c, "Changes:");
    assert!(
        !changes.contains("a new value of an enum"),
        "a new enum value must keep the version: {changes}"
    );
}

#[test]
fn test_stray_and_second_answers_are_ignored() {
    covers!("R-HST-01");
    let mut link = Link::new();
    let hello = link.send(MessageType::Hello).unwrap();
    link.prove();
    let status = link.send(MessageType::Status).unwrap();
    assert_ne!(hello, status);
    assert!(hello > 0 && status > 0);
    assert_eq!(link.answered(999), None, "an id never sent");
    assert_eq!(link.answered(status), Some(MessageType::Status));
    assert_eq!(link.answered(status), None, "a second answer to one id");
    assert_eq!(link.answered(hello), Some(MessageType::Hello));
    assert_eq!(
        link.answered(0),
        None,
        "id 0 answers a line that did not read"
    );

    // The same from lines the streamer sent.
    let mut link = Link::new();
    link.send(MessageType::Hello).unwrap();
    link.prove();
    let status = link.send(MessageType::Status).unwrap();
    let line = |id: u64| json!({"id": id, "ok": true}).to_string();
    let answered = |link: &mut Link, l: &str| match read_incoming(l).unwrap() {
        Incoming::Answer { id, .. } => link.answered(id),
        other => panic!("not an answer: {other:?}"),
    };
    assert_eq!(answered(&mut link, &line(status + 40)), None, "stray");
    assert_eq!(
        answered(&mut link, &line(status)),
        Some(MessageType::Status)
    );
    assert_eq!(answered(&mut link, &line(status)), None, "second answer");

    let c = contract();
    let answers = note(&c, "Answers:");
    for part in ["matches no pending request", "second answer", "stays open"] {
        assert!(answers.contains(part), "Answers: lacks {part}");
    }
}

#[test]
fn test_a_line_over_the_limit_closes_and_one_within_it_does_not() {
    covers!("R-HST-01");
    let long = " ".repeat(MAX_LINE_BYTES + 1);
    // Streamer side: both are answered with id 0; only the long one closes.
    let too_long = decode_request(&long).unwrap_err();
    assert!(matches!(too_long, Refusal::TooLong(_)), "{too_long:?}");
    assert!(too_long.closes());
    for unread in ["", "no json", "[1]", "5", "{\"type\": \"status\"}"] {
        let r = decode_request(unread).unwrap_err();
        assert!(matches!(r, Refusal::Refused(_)), "{unread:?}: {r:?}");
        assert!(!r.closes(), "{unread:?}");
        assert_eq!(r.answer().id, 0, "{unread:?}");
        assert_eq!(r.answer().error.code.known(), Some(HostCode::BadRequest));
    }
    let unknown = decode_request(&json!({"id": 7, "type": "zz"}).to_string()).unwrap_err();
    assert!(!unknown.closes());
    assert_eq!(
        unknown.into_answer().error.code.known(),
        Some(HostCode::UnknownMessage)
    );

    // Service side: the long line closes, one within the limit is skipped.
    assert_eq!(read_incoming(&long), Err(LineError::TooLong));
    for unread in [
        "",
        "no json",
        "[1]",
        "{\"ok\": true}",
        "{\"event\": 5}",
        "{\"id\": 1}",
    ] {
        assert!(
            matches!(read_incoming(unread), Err(LineError::Unread(_))),
            "{unread:?}"
        );
    }

    let c = contract();
    let framing = note(&c, "Framing:");
    for part in [
        "framing is lost",
        "framing holds",
        "id 0",
        "stays open",
        "logs",
        "skips",
        "two errors",
    ] {
        assert!(framing.contains(part), "Framing: lacks {part}");
    }
}

#[test]
fn test_only_hello_goes_to_an_unproven_peer() {
    covers!("R-HST-04");
    let mut link = Link::new();
    assert!(!link.proven());
    for m in MessageType::ALL
        .iter()
        .filter(|m| **m != MessageType::Hello)
    {
        assert!(link.send(*m).is_err(), "{} before the proof", m.as_str());
    }
    link.send(MessageType::Hello).unwrap();
    link.prove();
    for m in MessageType::ALL {
        link.send(*m).unwrap();
    }

    let c = contract();
    let rule = note(&c, "Peer proof (normative)");
    for part in ["unlink", "nothing but hello", "prepare", "keys", "device"] {
        assert!(rule.contains(part), "peer proof lacks {part}");
    }
    for part in [
        "SO_PEERCRED",
        "/proc/<pid>/ns/pid",
        "State.Pid",
        "container id",
    ] {
        assert!(rule.contains(part), "peer proof lacks {part}");
    }
    let decided = note(&c, "Peer proof, decided");
    for part in ["--preserve-fds", "child pid namespace"] {
        assert!(decided.contains(part), "the decision lacks {part}");
    }
    // The limit names what podman exec runs (the read-only binary, not the
    // staged copy the app can overwrite) and what a process that passes the
    // proof reads.
    for part in ["podman exec", "staged", "stream keys"] {
        assert!(decided.contains(part), "the limits lack {part}");
    }
    assert!(note(&c, "Transport:").contains("Peer proof"));
    assert!(note(&c, "Peer check, open points").contains("pid 0"));
}

#[test]
fn test_contract_mismatch_carries_the_streamer_version() {
    covers!("R-HST-02");
    let e: ErrorAnswer = HelloRequest {
        id: 1,
        contract: CONTRACT + 1,
        peer: None,
    }
    .check()
    .unwrap_err();
    let v = serde_json::to_value(&e).unwrap();
    assert_eq!(v["contract"], json!(CONTRACT));
    assert_eq!(v["error"]["code"], json!("contract_mismatch"));
    let plain = serde_json::to_value(ErrorAnswer::new(2, HostCode::Internal, "x")).unwrap();
    assert!(plain.get("contract").is_none());
    let c = contract();
    assert!(
        c.objects["ErrorAnswer"]
            .optional
            .contains(&"contract".to_owned())
    );
}

/// A connection to the head after `hello` and the proof; `subscribe` sent
/// when `subscribed`.
fn proven(subscribed: bool) -> Link {
    let mut link = Link::new();
    link.send(MessageType::Hello).unwrap();
    link.prove();
    if subscribed {
        link.send(MessageType::Subscribe).unwrap();
    }
    link
}

fn cancel(id: u64) -> HeadCall {
    HeadCall::Cancel(HeadCancel {
        id,
        device: "ab".repeat(32),
    })
}

fn text(call: &HeadCall) -> String {
    serde_json::to_string(call).unwrap()
}

/// `not_subscribed` with the call's id, the connection kept open.
fn not_subscribed(got: FromHead, id: u64) {
    let FromHead::Answer(Refusal::Refused(e)) = got else {
        panic!("not a not_subscribed answer: {got:?}");
    };
    assert_eq!(
        (e.id, e.error.code.known(), e.error.status),
        (id, Some(HostCode::NotSubscribed), 503)
    );
}

/// `addresses` in hello is read leniently: an entry that is no IPv4
/// address is skipped, so a later streamer may add IPv6 entries without
/// failing this build's hello.
#[test]
fn test_hello_skips_an_address_that_is_not_ipv4() {
    covers!("R-HST-02");
    let line = json!({
        "id": 1, "ok": true, "contract": CONTRACT, "build": "b", "session": "stream-a",
        "capabilities": {"codecs": 1, "hdr": false, "pyrowave": false},
        "addresses": ["192.168.1.50", "fe80::1", 7, "10.88.0.1"],
    });
    let hello: HelloAnswer = serde_json::from_value(line.clone()).unwrap();
    let want = [Ipv4Addr::new(192, 168, 1, 50), Ipv4Addr::new(10, 88, 0, 1)];
    assert_eq!(hello.addresses, want);
    let mut none = line;
    none["addresses"] = Value::Null;
    let hello: HelloAnswer = serde_json::from_value(none).unwrap();
    assert!(hello.addresses.is_empty());
}

#[test]
fn test_an_unproven_head_connection_gets_nothing_but_hello() {
    covers!("R-HST-04");
    let mut link = Link::new();
    let silent = |link: &Link| {
        assert_eq!(link.accept(cancel(4)), FromHead::Silent);
        let long = " ".repeat(MAX_LINE_BYTES + 1);
        let unknown = json!({"id": 5, "type": "zz_later"}).to_string();
        let session = json!({"id": 6, "type": "status"}).to_string();
        for line in [
            text(&cancel(4)),
            long,
            String::new(),
            "no json".into(),
            "[1]".into(),
            unknown,
            session,
        ] {
            let got = read_from_head(link, &line);
            assert_eq!(got, FromHead::Silent, "{line:.40}");
        }
    };
    silent(&link);
    link.send(MessageType::Hello).unwrap();
    silent(&link);
    // subscribe is not sent before the proof, so nothing opens.
    assert!(link.send(MessageType::Subscribe).is_err());
    silent(&link);
    // The hello answer is read: it decides whether the proof is tried.
    let hello = json!({"id": 1, "ok": true, "contract": CONTRACT, "session": "_head"});
    assert!(matches!(
        read_from_head(&link, &hello.to_string()),
        FromHead::Line(HeadLine::Answer { id: 1, .. })
    ));

    let c = contract();
    let head = note(&c, "Head socket:");
    for part in [
        "head.sock",
        "0600",
        "_head",
        "on a proven connection only",
        "has not proven a caller answers no request line",
        "closes the connection",
        "matched against its own requests",
        "launch_answer_s",
        "120 s",
    ] {
        assert!(head.contains(part), "Head socket: lacks {part}");
    }
    let rule = note(&c, "Head peer rule (normative)");
    for part in [
        "no session mounts",
        "subscribe",
        "keys",
        "devices.set",
        "Peer proof",
        "init",
        "silent",
        "answers no request",
    ] {
        assert!(rule.contains(part), "head peer rule lacks {part}");
    }
    let framing = note(&c, "Framing:");
    assert!(framing.contains("a caller only on a connection it proved"));
}

#[test]
fn test_a_proven_unsubscribed_head_connection_gets_not_subscribed() {
    covers!("R-HST-01", "R-HST-04");
    let mut link = proven(false);
    link.send(MessageType::DevicesSet).unwrap();
    not_subscribed(link.accept(cancel(4)), 4);
    not_subscribed(read_from_head(&link, &text(&cancel(7))), 7);
    // The proof alone answers lines that do not read, as the streamer does.
    let unread = read_from_head(&link, "no json");
    let FromHead::Answer(Refusal::Refused(e)) = unread else {
        panic!("{unread:?}");
    };
    assert_eq!(
        (e.id, e.error.code.known()),
        (0, Some(HostCode::BadRequest))
    );
    link.send(MessageType::Subscribe).unwrap();
    assert_eq!(
        link.accept(cancel(4)),
        FromHead::Line(HeadLine::Request(cancel(4)))
    );
    assert_eq!(
        read_from_head(&link, &text(&cancel(8))),
        FromHead::Line(HeadLine::Request(cancel(8)))
    );

    let c = contract();
    let head = note(&c, "Head socket:");
    for part in ["subscribe", "not_subscribed", "subscribed last"] {
        assert!(head.contains(part), "Head socket: lacks {part}");
    }
}

#[test]
fn test_a_calling_action_leaves_the_subscription_as_it_is() {
    covers!("R-HST-04");
    // The service's connection and, beside it, one a calling action opens
    // through Head::connect for pairing (the CLI's `device pair`).
    let service = proven(true);
    let mut action = Link::new();
    assert!(action.send(MessageType::PairPin).is_err());
    action.send(MessageType::Hello).unwrap();
    action.prove();
    for m in [
        MessageType::PairPin,
        MessageType::PairPending,
        MessageType::DevicesSet,
    ] {
        action.send(m).unwrap();
    }
    assert_eq!(
        service.accept(cancel(4)),
        FromHead::Line(HeadLine::Request(cancel(4)))
    );
    not_subscribed(action.accept(cancel(5)), 5);
    drop(action);
    assert_eq!(
        read_from_head(&service, &text(&cancel(6))),
        FromHead::Line(HeadLine::Request(cancel(6)))
    );

    let c = contract();
    let head = note(&c, "Head socket:");
    for part in [
        "Head::connect",
        "the CLI included",
        "pair.pin",
        "never sends subscribe",
        "several connections at once",
        "leaves the others and the subscription as they are",
        "each proves the head",
        "only on the connection that subscribed last and is still open",
    ] {
        assert!(head.contains(part), "Head socket: lacks {part}");
    }
    assert!(note(&c, "Head peer rule (normative)").contains("Every caller"));
    let hello = &c.objects["HelloRequest"];
    assert!(!hello.note.as_deref().unwrap_or("").contains("(service)"));
}

#[test]
fn test_head_sock_lines_that_do_not_read() {
    covers!("R-HST-01");
    // Both sides read requests on head.sock, so each answers a line it does
    // not read as the streamer does, a caller on a proven connection only:
    // over the limit with id 0, then close.
    let long = " ".repeat(MAX_LINE_BYTES + 1);
    let link = proven(false);
    let refusals = |line: &str| {
        let FromHead::Answer(from_head) = read_from_head(&link, line) else {
            panic!("{line:.40}: not answered");
        };
        [from_head, read_from_service(line).map(drop).unwrap_err()]
    };
    for r in refusals(&long) {
        assert!(r.closes(), "{r:?}");
        assert_eq!(r.answer().id, 0);
    }
    for unread in ["", "no json", "[1]", "5", "{\"type\": \"subscribe\"}"] {
        for r in refusals(unread) {
            assert!(matches!(r, Refusal::Refused(_)), "{unread:?}: {r:?}");
            assert_eq!(r.answer().id, 0, "{unread:?}");
            assert_eq!(r.answer().error.code.known(), Some(HostCode::BadRequest));
        }
    }
    // An answer or event that does not read is skipped, never answered: its
    // id is the reader's own.
    for line in [
        "{\"ok\": true}",
        "{\"id\": 3, \"ok\": false}",
        "{\"id\": 3, \"ok\": 1}",
        "{\"event\": 5}",
    ] {
        assert!(
            matches!(
                read_from_head(&link, line),
                FromHead::Line(HeadLine::Unread(_))
            ),
            "{line}"
        );
        assert!(
            matches!(read_from_service(line), Ok(HeadLine::Unread(_))),
            "{line}"
        );
    }
    // head.sock carries no event at this level: a stream event is unknown.
    let event = json!({
        "event": "stream", "state": "idle", "device": null, "app_id": null,
        "since": 1, "mode": null, "codec": null
    })
    .to_string();
    assert_eq!(
        read_from_head(&link, &event),
        FromHead::Line(HeadLine::UnknownEvent("stream".into()))
    );
    assert_eq!(
        read_from_service(&event).unwrap(),
        HeadLine::UnknownEvent("stream".into())
    );
}

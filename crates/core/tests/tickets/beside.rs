//! A device beside the one that plays: who gets a ticket, what the streamer
//! is told of it, and that its stream ends with its right.

use podstage_core::auth::rights;
use podstage_core::monitor::Monitor;
use podstage_core::ops::idle::{self, IdleWatch, Why};
use podstage_proto::api::SessionStream;
use podstage_proto::host::{Beside, Guest, HostCode, Sends, StreamPhase};

use super::*;

fn by(device: &Device) -> Caller {
    Caller::Device(device.id.clone())
}

/// The tablet plays and its client takes questions; the phone is signed in.
fn played(s: &Scene) -> (Device, Device) {
    let (tablet, phone) = (signed_in(s, "tablet"), signed_in(s, "phone"));
    let lets_in = StreamRequest {
        lets_in: true,
        ..ask("stream-a")
    };
    ticket(s, &tablet, lets_in).unwrap();
    (tablet, phone)
}

fn beside(sends: Sends) -> StreamRequest {
    StreamRequest {
        beside: Some(sends),
        sealed: true,
        ..ask("stream-a")
    }
}

fn stream_json(s: &Scene) -> StreamState {
    let path = s.ctx.paths.share_dir(&sid("stream-a")).join("stream.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// The stream of this session as the streamer writes it in `phase`.
fn streams(s: &Scene, phase: StreamPhase, change: impl FnOnce(&mut StreamState)) {
    let mut state = stream_json(s);
    state.state = phase.into();
    state.since = s.record("stream-a").unwrap().started;
    change(&mut state);
    let path = s.ctx.paths.share_dir(&sid("stream-a")).join("stream.json");
    fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
}

/// The stream of stream-a as `caller` reads the state; None without the
/// session.
fn reads(s: &Scene, caller: Caller) -> Option<SessionStream> {
    let access = rights::access(&s.ctx, &caller).unwrap();
    let mut monitor = Monitor::at(&s.root());
    let mut state = play::state_with(&s.ctx, caller, Vec::new(), &mut monitor).unwrap();
    play::reader::state(&mut state, &access);
    let a = sid("stream-a");
    let mut entries = state.sessions.into_iter();
    entries.find(|e| e.sandbox.as_ref() == Some(&a))?.stream
}

#[test]
fn test_a_second_device_joins_by_the_name_of_the_register() {
    covers!("F-BSD-01", "F-BSD-03");
    let s = running(29000);
    let (tablet, phone) = played(&s);
    let t = ticket(&s, &phone, beside(Sends::Pads)).unwrap();
    assert!(!t.mouse_keyboard, "its mouse and keyboard stay out");
    assert!(t.sealed, "its client ends a stream without the ciphers");
    let sent = prepares(&s, 0);
    assert!(sent[0].lets_in && sent[0].beside.is_none());
    assert_eq!(sent[0].device.as_deref(), Some(tablet.id.as_str()));
    let named = Beside {
        name: "phone".into(),
        sends: Sends::Pads,
    };
    assert_eq!(sent[1].beside, Some(named));
    assert!(!sent[1].lets_in && sent[1].sealed);
    assert_eq!(sent[1].app, None, "it starts nothing");
    assert_eq!(sent[1].device.as_deref(), Some(phone.id.as_str()));

    // Nobody without a name in the register, no page, and nobody who would
    // take the picture in the clear.
    let refused = |caller: Caller, req: StreamRequest| {
        let e = play::stream_ticket(&s.ctx, caller, req, AT, FROM).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{e}");
        assert!(e.extra["fields"]["beside"].is_string(), "{e:?}");
    };
    refused(Caller::Local, beside(Sends::Watch));
    let page = StreamRequest {
        kind: StreamKind::Browser,
        ..beside(Sends::Watch)
    };
    refused(by(&phone), page);
    let plain = StreamRequest {
        sealed: false,
        ..beside(Sends::Watch)
    };
    refused(by(&phone), plain);
    assert_eq!(prepares(&s, 0).len(), 2, "the streamer hears of none");
}

/// A streamer of an older build would take the request for a launch, and a
/// key it does not know for an error.
#[test]
fn test_an_older_streamer_hears_nothing_of_a_second_device() {
    covers!("F-BSD-01");
    let s = running(29080);
    let older = restream(&s, |o| Options { older: true, ..o });
    let (_, phone) = played(&s);
    let sent = older.prepares().pop().unwrap();
    let sent = serde_json::to_value(sent).unwrap();
    assert!(sent.get("lets_in").is_none() && sent.get("beside").is_none());
    let e = ticket(&s, &phone, beside(Sends::Watch)).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert_eq!(older.prepares().len(), 1);
}

/// What the player said reaches the device as its own code; nothing of it
/// runs, so nothing is cancelled.
#[test]
fn test_the_player_s_answer_is_the_code_of_the_refusal() {
    covers!("F-BSD-01");
    let s = running(29160);
    for (said, code) in [
        (HostCode::Declined, Code::Declined),
        (HostCode::Unanswered, Code::Unanswered),
        (HostCode::InUse, Code::Busy),
    ] {
        let streamer = restream(&s, |o| Options {
            refuse_beside: Some(said),
            ..o
        });
        let phone = signed_in(&s, &format!("phone-{}", code.as_str()));
        let e = ticket(&s, &phone, beside(Sends::Watch)).unwrap_err();
        assert_eq!(e.code, code, "{e}");
        assert!(streamer.cancels().is_empty());
    }
}

/// Each way a device loses its right ends its stream beside the player's at
/// the next look, and no other stream.
#[test]
fn test_a_second_device_without_its_right_is_ended_alone() {
    covers!("F-BSD-02");
    type Change = fn(&Scene, &Device);
    let changes: [(u16, Change); 3] = [
        (29240, |s, d| {
            devices::revoke(&s.ctx, &d.id).unwrap();
        }),
        (29320, |s, d| {
            let other = Sandboxes::Only(vec![sid("stream-b")]);
            devices::set_sandboxes(&s.ctx, d.id.as_str(), other).unwrap();
        }),
        (29400, |s, d| {
            devices::set_sandboxes(&s.ctx, d.id.as_str(), Sandboxes::Only(Vec::new())).unwrap();
        }),
    ];
    for (base, lose) in changes {
        let s = running(base);
        let (tablet, phone) = played(&s);
        ticket(&s, &phone, beside(Sends::Watch)).unwrap();
        let mut watch = IdleWatch::default();
        let mut look = || watch.look(&s.ctx, &|_| false);
        assert!(look().is_empty(), "both may open it");
        lose(&s, &phone);
        let due = look();
        let [due] = due.as_slice() else {
            panic!("one end: {due:?}");
        };
        assert_eq!(due.why, Why::Revoked(phone.id.as_str().to_owned()));
        idle::act(&s.ctx, due).unwrap();
        let cancels = s.streamers.lock().unwrap()[0].cancels();
        assert_eq!(cancels, [Some(phone.id.as_str().to_owned())]);
        let now = stream_json(&s);
        assert_eq!(now.beside, None);
        assert_eq!(now.device.as_deref(), Some(tablet.id.as_str()));
        assert!(s.record("stream-a").is_some(), "the session runs on");
        assert!(look().is_empty());
        let e = ticket(&s, &phone, beside(Sends::Watch)).unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{e}");
    }
}

/// With both out, the one that plays is ended first: the streamer ends the
/// second device's stream with it.
#[test]
fn test_a_player_without_its_right_is_ended_before_the_second_device() {
    covers!("F-BSD-02");
    let s = running(29480);
    let (tablet, phone) = played(&s);
    ticket(&s, &phone, beside(Sends::Watch)).unwrap();
    for device in [&phone, &tablet] {
        devices::revoke(&s.ctx, &device.id).unwrap();
    }
    let a = sid("stream-a");
    let revoked = play::revoked_stream(&s.ctx, &a).unwrap();
    assert_eq!(revoked.as_deref(), Some(tablet.id.as_str()));
}

/// The question takes its time: a right lost meanwhile gives no ticket,
/// whatever the player said.
#[test]
fn test_a_right_lost_while_the_player_is_asked_gives_no_ticket() {
    covers!("F-BSD-02");
    for (base, removed) in [(29560, true), (29640, false)] {
        let s = running(base);
        let answers = s.root().join("prepare-answers");
        fs::write(&answers, b"").unwrap();
        let held = answers.clone();
        let streamer = restream(&s, |o| Options {
            hold_prepare: Some(held),
            ..o
        });
        let (tablet, phone) = played(&s);
        fs::remove_file(&answers).unwrap();
        let (ctx, caller) = (s.ctx.clone(), by(&phone));
        let asked =
            within(move || play::stream_ticket(&ctx, caller, beside(Sends::Watch), AT, FROM));
        let deadline = podstage_testkit::wait::deadline();
        while streamer.prepares().len() < 2 {
            assert!(std::time::Instant::now() < deadline, "no prepare");
            std::thread::sleep(Duration::from_millis(10));
        }
        if removed {
            devices::revoke(&s.ctx, &phone.id).unwrap();
        } else {
            let none = Sandboxes::Only(Vec::new());
            devices::set_sandboxes(&s.ctx, phone.id.as_str(), none).unwrap();
        }
        fs::write(&answers, b"").unwrap();
        let e = asked().unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{e}");
        assert_eq!(streamer.cancels(), [Some(phone.id.as_str().to_owned())]);
        let now = stream_json(&s);
        assert_eq!(now.beside, None);
        assert_eq!(now.device.as_deref(), Some(tablet.id.as_str()));
    }
}

/// Who may ask reads so, and nobody else; who watches is named to all that
/// open the sandbox.
#[test]
fn test_the_state_offers_a_stream_to_the_devices_that_may_join() {
    covers!("F-BSD-03");
    let s = running(29720);
    let (tablet, phone) = played(&s);
    let other = signed_in(&s, "other");
    let none = Sandboxes::Only(Vec::new());
    devices::set_sandboxes(&s.ctx, other.id.as_str(), none).unwrap();
    let can_join = |caller: Caller| reads(&s, caller).map(|stream| stream.can_join);
    streams(&s, StreamPhase::Starting, |_| ());
    assert_eq!(can_join(by(&phone)), Some(false), "it only starts");
    streams(&s, StreamPhase::Streaming, |_| ());
    assert_eq!(can_join(by(&phone)), Some(true));
    assert_eq!(can_join(by(&tablet)), Some(false), "its own stream");
    assert_eq!(can_join(Caller::Local), Some(false), "no device");
    assert_eq!(can_join(by(&other)), None, "no session it reads of");
    devices::set_right(&s.ctx, other.id.as_str(), DeviceRight::Manage).unwrap();
    assert_eq!(can_join(by(&other)), Some(false), "it reads, not opens");
    streams(&s, StreamPhase::Streaming, |now| now.lets_in = false);
    assert_eq!(can_join(by(&phone)), Some(false), "nobody takes questions");

    streams(&s, StreamPhase::Streaming, |now| {
        now.lets_in = true;
        now.beside = Some(Guest {
            device: phone.id.as_str().to_owned(),
            sends: Sends::Watch.into(),
        });
    });
    for caller in [by(&tablet), by(&phone), Caller::Local] {
        let stream = reads(&s, caller).unwrap();
        assert!(!stream.can_join, "there is one already");
        let guest = stream.beside.unwrap();
        assert_eq!(guest.device.as_deref(), Some("phone"));
        assert_eq!(guest.sends, Sends::Watch);
    }
    let guest = play::guest(&s.ctx, &sid("stream-a"), None).unwrap();
    assert_eq!(guest.device.as_deref(), Some("phone"));
}

/// With one device nothing says so anywhere: not the request to the
/// streamer, not its state, not the API's.
#[test]
fn test_one_device_meets_nothing_of_a_second_one() {
    covers!("F-BSD-01", "F-BSD-03");
    let s = running(29800);
    let deck = signed_in(&s, "steamdeck");
    ticket(&s, &deck, ask("stream-a")).unwrap();
    let sent = serde_json::to_value(prepares(&s, 0).pop().unwrap()).unwrap();
    streams(&s, StreamPhase::Streaming, |_| ());
    let file = serde_json::to_value(stream_json(&s)).unwrap();
    let read = serde_json::to_value(reads(&s, by(&deck)).unwrap()).unwrap();
    for said in [sent, file, read] {
        for key in ["beside", "lets_in", "can_join"] {
            assert!(said.get(key).is_none(), "{key}: {said}");
        }
    }
}

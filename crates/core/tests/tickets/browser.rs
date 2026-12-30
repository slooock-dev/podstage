//! The browser ticket: the streamer's `browser.prepare` behind the same
//! route and gates as a native ticket, its token kept out of files, logs
//! and `Debug`.

use std::fs;
use std::time::{Duration, Instant};

use podstage_core::auth::devices;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::apps;
use podstage_proto::Code;
use podstage_proto::api::{StreamKind, StreamMode, StreamTicket};
use podstage_proto::session_files::SessionFile;
use podstage_testkit::fake_streamer::{BROWSER_CERT_HASH, BROWSER_TOKEN, Options};
use podstage_testkit::{covers, logs};

use super::scene::*;
use super::{AT, CLIENT, FROM, ask, restream, running, signed_in, stored, ticket, within};

fn browser(name: &str) -> podstage_proto::api::StreamRequest {
    let mut req = ask(name);
    req.kind = StreamKind::Browser;
    req
}

#[test]
fn test_browser_ticket_is_the_streamers_ticket_for_the_client() {
    covers!("F-BRS-05");
    logs::capture();
    let s = running(20600);
    let tablet = signed_in(&s, "tablet");
    let caller = Caller::Device(tablet.id.clone());
    let answer = play::stream_ticket(&s.ctx, caller, browser("stream-a"), AT, FROM).unwrap();
    let StreamTicket::Browser(t) = answer else {
        panic!("not a browser ticket: {answer:?}");
    };
    // The session's browser port: port base +111, RTSP's +21.
    let path = s.ctx.paths.share_dir(&sid("stream-a")).join("session.json");
    let file: SessionFile = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let port = file.ports.browser.expect("a browser port");
    assert_eq!(port, file.ports.rtsp + 90);
    assert_eq!(t.sandbox, sid("stream-a"));
    assert_eq!(
        t.url,
        format!("https://192.168.1.50:{port}/stream?token={BROWSER_TOKEN}")
    );
    assert_eq!(
        (t.cert_hash.as_str(), t.token.as_str()),
        (BROWSER_CERT_HASH, BROWSER_TOKEN)
    );
    // The streamer heard the caller's device, the client's address and mode
    // and the address the request arrived on; no prepare, no keys.
    assert_eq!(
        s.streamer_requests(0),
        ["hello", "hello", "browser.prepare"]
    );
    let sent = s.streamers.lock().unwrap()[0].browsers();
    let b = &sent[0];
    assert_eq!(b.device.as_deref(), Some(tablet.id.as_str()));
    assert_eq!(b.app_id, apps::app_id(&sid("stream-a")));
    assert_eq!((b.mode.width, b.mode.height, b.mode.fps), (1280, 800, 60));
    assert_eq!(b.host, AT);
    assert_eq!(b.peer, CLIENT);
    assert!(
        b.app
            .as_ref()
            .is_some_and(|a| a.command.join(" ").contains("1280"))
    );
    // The token is in no file, no log line and no Debug output.
    assert!(!stored(&s.root(), BROWSER_TOKEN), "the token in a file");
    let lines = logs::lines();
    assert!(
        !lines.iter().any(|l| l.contains(BROWSER_TOKEN)),
        "the token in the log"
    );
    assert!(!format!("{t:?}").contains(BROWSER_TOKEN));
}

#[test]
fn test_browser_ticket_while_another_device_streams_names_it() {
    covers!("F-BRS-05");
    let s = running(21200);
    let deck = signed_in(&s, "steamdeck");
    let tablet = signed_in(&s, "tablet");
    ticket(&s, &deck, ask("stream-a")).unwrap();
    let caller = Caller::Device(tablet.id.clone());
    let e = play::stream_ticket(&s.ctx, caller, browser("stream-a"), AT, FROM).unwrap_err();
    assert_eq!(e.code, Code::Busy, "{e}");
    assert_eq!(e.detail, "stream-a is in use by steamdeck");
    assert_eq!(e.extra["in_use_by"], "steamdeck", "{e:?}");
    // The same gates as a native ticket: a session that does not run.
    let caller = Caller::Device(tablet.id.clone());
    let e = play::stream_ticket(&s.ctx, caller, browser("stream-b"), AT, FROM).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");
}

#[test]
fn test_browser_ticket_for_a_stream_no_page_started_names_the_reason() {
    covers!("F-BRS-05");
    let s = running(21400);
    let tablet = signed_in(&s, "tablet");
    let _streamer = restream(&s, |o| Options {
        no_page_join: true,
        ..o
    });
    let caller = Caller::Device(tablet.id.clone());
    let e = play::stream_ticket(&s.ctx, caller, browser("stream-a"), AT, FROM).unwrap_err();
    assert_eq!(e.code, Code::Busy, "{e}");
    assert_eq!(
        e.detail,
        format!(
            "stream-a streams to Moonlight or the podstage client; {}",
            play::BROWSER_JOIN_REFUSED
        )
    );
    assert!(!e.extra.contains_key("in_use_by"), "{e:?}");
}

/// A browser ticket the stream page would refuse at its start is refused
/// here, before the streamer holds the session for it; a native ticket
/// keeps its own bounds.
#[test]
fn test_browser_ticket_outside_the_page_modes_is_invalid() {
    covers!("F-BRS-05");
    let s = running(21800);
    let tablet = signed_in(&s, "tablet");
    let at = |width, height, fps, kind| {
        let mut req = browser("stream-a");
        req.kind = kind;
        req.mode = StreamMode { width, height, fps };
        play::stream_ticket(&s.ctx, Caller::Device(tablet.id.clone()), req, AT, FROM)
    };
    for (w, h, fps) in [
        (319, 800, 60),
        (7681, 800, 60),
        (1280, 199, 60),
        (1280, 4321, 60),
        (1280, 800, 9),
        (1280, 800, 241),
    ] {
        let e = at(w, h, fps, StreamKind::Browser).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{w}x{h}@{fps}: {e}");
        assert!(e.extra["fields"]["mode"].is_string(), "{e:?}");
    }
    assert!(s.streamers.lock().unwrap()[0].browsers().is_empty());
    at(320, 200, 10, StreamKind::Browser).expect("the lower bounds");
    at(7680, 4320, 240, StreamKind::Browser).expect("the upper bounds");
    at(319, 199, 9, StreamKind::Native).expect("a native ticket");
}

/// Rights that narrow while the streamer answers the prepare cancel the
/// ticket, a native and a browser one alike.
#[test]
fn test_rights_narrowed_during_the_prepare_cancel_the_ticket() {
    covers!("F-TKT-07", "F-BRS-05");
    let rows = [
        (13600, "steamdeck", ask("stream-a"), "prepare"),
        (22100, "tablet", browser("stream-a"), "browser.prepare"),
    ];
    for (base, device, req, prepare) in rows {
        let is_browser = req.kind == StreamKind::Browser;
        let s = running(base);
        let client = signed_in(&s, device);
        let gate = s.root().join("prepare-answers");
        let gated = gate.clone();
        let streamer = restream(&s, |o| Options {
            hold_prepare: Some(gated),
            ..o
        });
        let ctx = s.ctx.clone();
        let id = client.id.clone();
        let asked = within(move || play::stream_ticket(&ctx, Caller::Device(id), req, AT, FROM));
        let deadline = podstage_testkit::wait::deadline();
        while !streamer.requests().contains(&prepare.to_owned()) {
            assert!(Instant::now() < deadline, "no {prepare}");
            std::thread::sleep(Duration::from_millis(10));
        }
        devices::set_sandboxes(&s.ctx, client.id.as_str(), Sandboxes::Only(Vec::new())).unwrap();
        fs::write(&gate, b"").unwrap();
        let e = asked().unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{e}");
        assert_eq!(streamer.requests(), ["hello", prepare, "cancel"]);
        if is_browser {
            assert!(!format!("{e:?}").contains(BROWSER_TOKEN));
            assert_eq!(streamer.cancels(), [Some(client.id.as_str().to_owned())]);
        }
    }
}

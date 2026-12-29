//! A podstage client's way into a session (0.11 design 6.16): the
//! single-use stream ticket, Moonlight's connect facts and the streamed
//! login with its finish (`tickets/login.rs`), the queued app of a start
//! (`tickets/queued.rs`), the browser ticket (`tickets/browser.rs`). The
//! streamer is the testkit's fake on a real socket, podman the fake table.

#[path = "tickets/browser.rs"]
mod browser;
#[path = "tickets/input.rs"]
mod input;
#[path = "tickets/login.rs"]
mod login;
#[path = "tickets/no_codec.rs"]
mod no_codec;
#[path = "tickets/queued.rs"]
mod queued;
#[path = "lifecycle/scene.rs"]
mod scene;
#[path = "headlink/support.rs"]
mod support;

use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use podstage_core::auth::devices::{self, Device};
use podstage_core::auth::invite;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::error::Result;
use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::{apps, lifecycle};
use podstage_proto::Code;
use podstage_proto::api::{
    ConnectInfo, ConnectRequest, NativeTicket, StreamKind, StreamMode, StreamRequest, StreamTicket,
};
use podstage_proto::host::{CONTRACT, Peer, PrepareRequest, StreamState};
use podstage_proto::session_files::SessionFile;
use podstage_testkit::fake_streamer::{Options, Streamer};
use podstage_testkit::{covers, logs};
use serde_json::Value;

use crate::scene::*;
use crate::support::*;

/// The host's address a request arrived on.
const AT: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
/// The address the ticket request came from, as a dual-stack socket
/// shows an IPv4 client: TEST-NET-3, never an address of the machine the
/// test runs on.
const FROM: IpAddr = IpAddr::V6(Ipv4Addr::new(203, 0, 113, 60).to_ipv6_mapped());
/// [`FROM`] as the prepare carries it.
const CLIENT: Peer = Peer::Address(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 60)));

/// A podstage client signed in by an invite, as `name`.
pub fn signed_in(s: &Scene, name: &str) -> Device {
    let inv = invite::create(&s.ctx, None).unwrap();
    let token = invite::redeem(&s.ctx, inv.code.as_str(), name)
        .unwrap()
        .into_string();
    devices::verify(&s.ctx, &token).unwrap().unwrap()
}

/// A native ticket request for `name` at 1280x800@60.
pub fn ask(name: &str) -> StreamRequest {
    StreamRequest {
        sandbox: sid(name),
        kind: StreamKind::Native,
        mode: StreamMode {
            width: 1280,
            height: 800,
            fps: 60,
        },
    }
}

pub fn ticket(s: &Scene, device: &Device, req: StreamRequest) -> Result<NativeTicket> {
    match play::stream_ticket(&s.ctx, Caller::Device(device.id.clone()), req, AT, FROM)? {
        StreamTicket::Native(t) => Ok(t),
        other => panic!("not a native ticket: {other:?}"),
    }
}

/// The scene with stream-a running, its streamer proven.
fn running(base: u16) -> Scene {
    let s = scene(base);
    proven(&s);
    s.runs();
    s.start("stream-a").unwrap();
    s
}

/// The prepares the `n`-th streamer got.
pub fn prepares(s: &Scene, n: usize) -> Vec<PrepareRequest> {
    s.streamers.lock().unwrap()[n].prepares()
}

/// The RTSP port of `name`'s session file.
fn rtsp_of(s: &Scene, name: &str) -> u16 {
    let path = s.ctx.paths.share_dir(&sid(name)).join("session.json");
    let file: SessionFile = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    file.ports.rtsp
}

/// Whether a regular file below `root` holds `secret`.
fn stored(root: &Path, secret: &str) -> bool {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file()
                && fs::read(&path).is_ok_and(|b| String::from_utf8_lossy(&b).contains(secret))
            {
                return true;
            }
        }
    }
    false
}

/// Runs `f` on a thread of its own; the closure returned gives its result
/// within 30 s, or the test fails: a wait that never ends fails instead
/// of hanging the run.
fn within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> impl FnOnce() -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    move || {
        rx.recv_timeout(Duration::from_secs(30))
            .expect("the call did not end within 30 s")
    }
}

/// stream-a's streamer replaced by one with `opts` (the scene's own one
/// stopped and its socket gone first).
fn restream(s: &Scene, opts: impl FnOnce(Options) -> Options) -> Streamer {
    s.streamers.lock().unwrap().clear();
    let share = s.ctx.paths.share_dir(&sid("stream-a"));
    Streamer::start(opts(Options::new(&share, CONTRACT)))
}

#[test]
fn test_ticket_carries_fresh_keys_and_the_rtsp_port() {
    covers!("F-TKT-01", "F-TKT-02", "F-TKT-09");
    let s = running(10000);
    let deck = signed_in(&s, "steamdeck");
    let t = ticket(&s, &deck, ask("stream-a")).unwrap();
    let a = sid("stream-a");
    assert_eq!(t.sandbox, a);
    assert_eq!(t.address, AT);
    assert_eq!(t.rtsp_port, rtsp_of(&s, "stream-a"));
    assert_eq!(i64::from(t.app_id), i64::from(apps::app_id(&a)));
    assert_eq!(t.mode, ask("stream-a").mode);
    assert_eq!((t.audio.channels, t.audio.mask), (2, 3));
    assert_eq!(t.codecs, 1, "the streamer's hello");
    assert!(!t.hdr);
    assert_eq!(t.keys.key.len(), 32);
    assert!(
        t.keys
            .key
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert!((1..=0x7fff_ffff).contains(&t.keys.key_id));
    // The prepare carried the same keys, the caller's device id, the
    // client's mode and the app built for it.
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "prepare"]);
    let sent = prepares(&s, 0);
    assert_eq!(sent.len(), 1);
    let p = &sent[0];
    assert_eq!(p.keys.key, t.keys.key);
    assert_eq!(p.keys.key_id, i64::from(t.keys.key_id));
    assert_eq!(p.device.as_deref(), Some(deck.id.as_str()));
    assert_eq!(p.app_id, apps::app_id(&a));
    assert_eq!((p.mode.width, p.mode.height, p.mode.fps), (1280, 800, 60));
    assert_eq!((p.audio.channels, p.audio.mask), (2, 3));
    assert!(!p.hdr);
    // The handshake is taken from the requesting client's address alone.
    assert_eq!(p.peer, CLIENT);
    let app = p.app.as_ref().expect("an app for the client's mode");
    assert_eq!(app.title, "podstage");
    assert!(app.command.join(" ").contains("1280"), "{app:?}");
}

/// A ticket asked for on the host itself ("Play here", from loopback or
/// the unix socket) names the session's own address (the host address
/// pasta copied at the start, from the streamer's hello) while a host
/// interface still holds it, and its handshake comes from the map-guest
/// address: through loopback the stream passes pasta's splice socket,
/// whose receive buffer (the host's `rmem_default`, not settable per
/// namespace) drops a sixth of a 125 Mbit/s stream, silently. Of several
/// host addresses it is the session's, not the first. One the host no
/// longer holds, or none, keeps loopback.
#[test]
fn test_ticket_on_the_host_streams_through_the_sessions_address() {
    covers!("F-TKT-01", "F-TKT-09");
    let s = running(20200);
    let deck = signed_in(&s, "steamdeck");
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let copied = Ipv4Addr::new(192, 0, 2, 51);
    let streamer = restream(&s, |o| Options {
        addresses: vec![copied],
        ..o
    });
    let host_ticket = || {
        let id = Caller::Device(deck.id.clone());
        match play::stream_ticket(&s.ctx, id, ask("stream-a"), loopback, loopback) {
            Ok(StreamTicket::Native(t)) => t,
            other => panic!("not a native ticket: {other:?}"),
        }
    };
    let addrs = ["-4", "-o", "addr", "show", "scope", "global"];
    s.w.run().on("ip", addrs).once().ok(
        "2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n\
         2: eth0    inet 192.0.2.51/24 brd 192.0.2.255 scope global secondary eth0\n\
         5: podman0    inet 10.88.0.1/16 brd 10.88.255.255 scope global podman0\n",
    );
    let t = host_ticket();
    assert_eq!(t.address, IpAddr::V4(copied));
    assert_eq!(streamer.prepares()[0].peer, Peer::Host);

    // The lease changed: the host no longer holds the session's address.
    s.w.run()
        .on("ip", addrs)
        .once()
        .ok("2: eth0    inet 192.0.2.60/24 brd 192.0.2.255 scope global dynamic eth0\n");
    let t = host_ticket();
    assert_eq!(t.address, loopback);
    assert_eq!(streamer.prepares()[1].peer, Peer::Loopback);

    // A streamer that names no address: loopback, the host not asked.
    drop(streamer);
    let bare = restream(&s, |o| o);
    let before = s.w.run().calls().len();
    let t = host_ticket();
    assert_eq!(t.address, loopback);
    assert_eq!(bare.prepares()[0].peer, Peer::Loopback);
    let after = s.w.run().calls();
    assert!(after[before..].iter().all(|c| c.program != "ip"));
}

#[test]
fn test_ticket_is_single_use() {
    covers!("F-TKT-03");
    logs::capture();
    let s = running(10600);
    let deck = signed_in(&s, "steamdeck");
    let first = ticket(&s, &deck, ask("stream-a")).unwrap();
    // The holder asks again: a resume, with keys of its own.
    let second = ticket(&s, &deck, ask("stream-a")).unwrap();
    assert_ne!(first.keys.key, second.keys.key);
    assert_eq!(prepares(&s, 0).len(), 2);
    // Nothing of either ticket is stored, logged or printed by Debug.
    let lines = logs::lines();
    for t in [&first, &second] {
        let key = &t.keys.key;
        assert!(!stored(&s.root(), key), "a key in a file");
        assert!(
            !lines.iter().any(|l| l.contains(key.as_str())),
            "a key in the log"
        );
        assert!(!format!("{t:?}").contains(key.as_str()));
    }
}

#[test]
fn test_ticket_needs_a_running_session() {
    covers!("F-TKT-04");
    let s = scene(11200);
    proven(&s);
    s.runs();
    let deck = signed_in(&s, "steamdeck");
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");
    // A reservation without its container yet: not running either.
    s.plant("stream-a", "owner", 1, None);
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");
    // Nothing was started for it.
    assert_eq!(s.runs.load(Ordering::SeqCst), 0);
    // Stopped after a ticket: the next one is refused.
    fs::remove_file(s.state_file("stream-a")).unwrap();
    let started = s.start("stream-a").unwrap();
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");
}

#[test]
fn test_prepare_never_reaches_an_unproven_listener() {
    covers!("F-TKT-05");
    let s = running(11800);
    let deck = signed_in(&s, "steamdeck");
    // The container's init moved to another pid namespace: the listener in
    // the share dir is not the session's streamer.
    let other = 4_343_434;
    s.procs.add_complete(other, "init").ns(4_026_532_998);
    s.pod
        .set_pid(&s.ctx.paths.container_name(&sid("stream-a")), other);
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    // hello only (the start's and the ticket's), then the link closed: no
    // prepare, no keys.
    assert_eq!(s.streamer_requests(0), ["hello", "hello"]);
    assert!(prepares(&s, 0).is_empty());
}

#[test]
fn test_second_device_gets_in_use_with_the_device_name() {
    covers!("F-TKT-06");
    let s = running(12400);
    let deck = signed_in(&s, "steamdeck");
    let tablet = signed_in(&s, "tablet");
    ticket(&s, &deck, ask("stream-a")).unwrap();
    let e = ticket(&s, &tablet, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::Busy, "{e}");
    assert_eq!(e.detail, "stream-a is in use by steamdeck");
    assert_eq!(e.extra["in_use_by"], "steamdeck", "{e:?}");
    // The holder's stream is not cancelled for the refusal.
    assert_eq!(
        s.streamer_requests(0).last().map(String::as_str),
        Some("prepare")
    );
    // The holder itself resumes.
    let again = ticket(&s, &deck, ask("stream-a")).unwrap();
    assert_eq!(again.rtsp_port, rtsp_of(&s, "stream-a"));
    // A holder the register no longer knows is "another device".
    devices::revoke(&s.ctx, &deck.id).unwrap();
    let e = ticket(&s, &tablet, ask("stream-a")).unwrap_err();
    assert_eq!(e.detail, "stream-a is in use by another device");
    assert_eq!(e.extra["in_use_by"], "", "{e:?}");
}

#[test]
fn test_ticket_refuses_what_a_device_may_not_ask() {
    covers!("F-TKT-07");
    let s = running(13000);
    let deck = signed_in(&s, "steamdeck");
    let bad = |e: podstage_core::error::Error, field: &str| {
        assert_eq!(e.code, Code::Invalid, "{e}");
        assert!(e.extra["fields"].get(field).is_some(), "{e:?}");
    };
    for (width, height, fps) in [(0, 800, 60), (8193, 800, 60), (1280, 0, 60), (1280, 800, 0)] {
        let mut req = ask("stream-a");
        req.mode = StreamMode { width, height, fps };
        bad(ticket(&s, &deck, req).unwrap_err(), "mode");
    }
    let e = ticket(&s, &deck, ask("stream-c")).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    // A sandbox outside the device's rights: forbidden before anything,
    // also before the mode check, and no streamer hears of it.
    devices::set_sandboxes(
        &s.ctx,
        deck.id.as_str(),
        Sandboxes::Only(vec![sid("stream-b")]),
    )
    .unwrap();
    let mut req = ask("stream-a");
    req.mode.fps = 0;
    let e = ticket(&s, &deck, req).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert_eq!(s.streamer_requests(0), ["hello"]);
    // A streamer that encodes no codec gets no prepare.
    devices::set_sandboxes(&s.ctx, deck.id.as_str(), Sandboxes::All).unwrap();
    let streamer = restream(&s, |o| Options { codecs: 0, ..o });
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::GpuUnknown, "{e}");
    assert_eq!(streamer.requests(), ["hello"]);
}

#[test]
fn test_rights_narrowed_during_the_prepare_cancel_the_ticket() {
    covers!("F-TKT-07");
    let s = running(13600);
    let deck = signed_in(&s, "steamdeck");
    let gate = s.root().join("prepare-answers");
    let gated = gate.clone();
    let streamer = restream(&s, |o| Options {
        hold_prepare: Some(gated),
        ..o
    });
    let ctx = s.ctx.clone();
    let id = deck.id.clone();
    let asked =
        within(move || play::stream_ticket(&ctx, Caller::Device(id), ask("stream-a"), AT, FROM));
    let deadline = podstage_testkit::wait::deadline();
    while !streamer.requests().contains(&"prepare".to_owned()) {
        assert!(std::time::Instant::now() < deadline, "no prepare");
        std::thread::sleep(Duration::from_millis(10));
    }
    devices::set_sandboxes(&s.ctx, deck.id.as_str(), Sandboxes::Only(Vec::new())).unwrap();
    fs::write(&gate, b"").unwrap();
    let e = asked().unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert_eq!(streamer.requests(), ["hello", "prepare", "cancel"]);
}

#[test]
fn test_revoking_a_podstage_client_ends_its_stream() {
    covers!("F-TKT-08");
    let s = running(14200);
    let deck = signed_in(&s, "steamdeck");
    let a = sid("stream-a");
    ticket(&s, &deck, ask("stream-a")).unwrap();
    // stream.json names the client by its device id while it streams.
    let path = s.ctx.paths.share_dir(&a).join("stream.json");
    let state: StreamState = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(state.device.as_deref(), Some(deck.id.as_str()));
    assert_eq!(play::revoked_stream(&s.ctx, &a).unwrap(), None);
    devices::revoke(&s.ctx, &deck.id).unwrap();
    assert_eq!(
        play::revoked_stream(&s.ctx, &a).unwrap().as_deref(),
        Some(deck.id.as_str())
    );
    assert!(play::end_revoked(&s.ctx, &a, deck.id.as_str()).unwrap());
    let sent = s.streamer_requests(0);
    assert_eq!(sent.last().map(String::as_str), Some("cancel"), "{sent:?}");
    assert!(s.record("stream-a").is_some(), "the session runs on");
    // The stream ended: nothing more to end.
    assert!(!play::end_revoked(&s.ctx, &a, deck.id.as_str()).unwrap());
}

/// The rights read once more after the proof: a client whose rights came
/// back while the link was made keeps its stream.
#[test]
fn test_rights_back_during_the_proof_keep_the_stream() {
    covers!("F-TKT-08");
    let s = running(19600);
    let deck = signed_in(&s, "steamdeck");
    let open = s.root().join("hello-answers");
    fs::write(&open, b"").unwrap();
    let held = open.clone();
    let streamer = restream(&s, |o| Options {
        hold_hello: Some(held),
        ..o
    });
    ticket(&s, &deck, ask("stream-a")).unwrap();
    devices::set_sandboxes(&s.ctx, deck.id.as_str(), Sandboxes::Only(Vec::new())).unwrap();
    fs::remove_file(&open).unwrap();
    let (ctx, holder) = (s.ctx.clone(), deck.id.as_str().to_owned());
    let ended = within(move || play::end_revoked(&ctx, &sid("stream-a"), &holder));
    let deadline = podstage_testkit::wait::deadline();
    while streamer.requests().len() < 3 {
        assert!(std::time::Instant::now() < deadline, "no second hello");
        std::thread::sleep(Duration::from_millis(10));
    }
    devices::set_sandboxes(&s.ctx, deck.id.as_str(), Sandboxes::All).unwrap();
    fs::write(&open, b"").unwrap();
    assert!(!ended().unwrap());
    assert_eq!(streamer.requests(), ["hello", "prepare", "hello"]);
}

/// A prepare answered `launch_failed` can leave a launch whose keys
/// nobody holds: it is cancelled for its own device, on a link of its own,
/// before the refusal returns.
#[test]
fn test_a_failed_prepare_is_cancelled() {
    covers!("F-TKT-07");
    let s = running(20000);
    let deck = signed_in(&s, "steamdeck");
    let streamer = restream(&s, |o| Options {
        fail_prepare: true,
        ..o
    });
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::SessionDied, "{e}");
    assert_eq!(streamer.requests(), ["hello", "prepare", "hello", "cancel"]);
    assert_eq!(streamer.cancels(), [Some(deck.id.as_str().to_owned())]);
}

/// A prepare that gets no answer within the ticket's wait is cancelled
/// for its own device only: the stream another device holds runs on.
#[test]
fn test_a_prepare_without_an_answer_is_cancelled_for_its_device_only() {
    covers!("F-TKT-07");
    let s = running(22400);
    let deck = signed_in(&s, "steamdeck");
    let tablet = signed_in(&s, "tablet");
    let open = s.root().join("prepare-answers");
    fs::write(&open, b"").unwrap();
    let held = open.clone();
    let streamer = restream(&s, |o| Options {
        hold_prepare: Some(held),
        ..o
    });
    ticket(&s, &tablet, ask("stream-a")).unwrap();
    fs::remove_file(&open).unwrap();
    let (ctx, id) = (s.ctx.clone(), deck.id.clone());
    let asked =
        within(move || play::stream_ticket(&ctx, Caller::Device(id), ask("stream-a"), AT, FROM));
    let e = asked().unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    assert_eq!(
        streamer.requests(),
        ["hello", "prepare", "hello", "prepare", "hello", "cancel"]
    );
    assert_eq!(streamer.cancels(), [Some(deck.id.as_str().to_owned())]);
    let now: StreamState = serde_json::from_slice(
        &fs::read(s.ctx.paths.share_dir(&sid("stream-a")).join("stream.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(now.device.as_deref(), Some(tablet.id.as_str()));
}

#[test]
fn test_connect_names_head_port_and_sandbox_app() {
    covers!("F-BKD-03");
    let s = scene(14800);
    s.config_with("", "", "\n[host]\nname = \"podstage host\"\n");
    let deck = signed_in(&s, "steamdeck");
    let caller = Caller::Device(deck.id.clone());
    let lan = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 51));
    let mapped: IpAddr = "::ffff:192.168.1.50".parse().unwrap();
    let req = ConnectRequest {
        sandbox: sid("stream-a"),
    };
    let info = play::connect(&s.ctx, caller.clone(), req.clone(), || {
        vec![mapped, AT, lan]
    })
    .unwrap();
    let cfg = podstage_core::config::load(&s.ctx).unwrap();
    assert_eq!(
        info,
        ConnectInfo {
            name: "podstage-host".to_owned(),
            addresses: vec!["192.168.1.50".to_owned(), "192.0.2.51".to_owned()],
            port: cfg.host.port_base,
            app: "stream-a".to_owned(),
        }
    );
    // The session need not run; nothing was started or asked.
    assert!(s.podman_calls().iter().all(|c| c[0] != "run"));
    // A refused request reads no address.
    let unread = || -> Vec<IpAddr> { panic!("addresses read for a refused request") };
    let e = play::connect(
        &s.ctx,
        caller.clone(),
        ConnectRequest {
            sandbox: sid("stream-c"),
        },
        unread,
    )
    .unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    devices::set_sandboxes(&s.ctx, deck.id.as_str(), Sandboxes::Only(Vec::new())).unwrap();
    let e = play::connect(&s.ctx, caller, req, unread).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
}

/// The ticket serialises to the shape of `podstage-play`'s fixture,
/// field for field, and a ticket of the service has the same keys and
/// JSON kinds.
#[test]
fn test_ticket_matches_the_client_fixture() {
    covers!("F-TKT-01");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../play/tests/fixtures/ticket.json");
    let fixture: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let parsed: NativeTicket = serde_json::from_value(fixture.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), fixture);
    let s = running(15400);
    let deck = signed_in(&s, "steamdeck");
    let real = serde_json::to_value(ticket(&s, &deck, ask("stream-a")).unwrap()).unwrap();
    assert_eq!(shape(&real), shape(&fixture));
}

/// Each key path of `v` with the JSON kind of its value.
fn shape(v: &Value) -> Vec<(String, &'static str)> {
    fn walk(prefix: &str, v: &Value, out: &mut Vec<(String, &'static str)>) {
        let kind = match v {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(n) if n.is_u64() => "unsigned",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(map) => {
                for (k, v) in map {
                    walk(&format!("{prefix}.{k}"), v, out);
                }
                "object"
            }
        };
        out.push((prefix.to_owned(), kind));
    }
    let mut out = Vec::new();
    walk("", v, &mut out);
    out.sort();
    out
}

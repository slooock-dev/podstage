//! The streamer over a fake engine: the host contract's session messages,
//! the RTSP gate, the disconnect grace, the state files and the process
//! rules, the browser stream. No GPU and no stream session: the browser
//! tests run the stream library's WebTransport server on loopback.

#[path = "session/browser.rs"]
mod browser;
#[path = "session/gate.rs"]
mod gate;
#[path = "session/harness.rs"]
mod harness;
#[path = "session/probe.rs"]
mod probe;
#[path = "session/stats.rs"]
mod stats;
#[path = "session/writes.rs"]
mod writes;

use std::os::unix::fs::{MetadataExt, symlink};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use harness::{Harness, RTSP, WAIT, prepare_line};
use podstage_host::engine::{Phase, RtspStep};
use podstage_host::session::{Point, Probe};
use podstage_proto::host::StreamPhase;
use podstage_testkit::covers;

#[test]
fn prepare_answers_the_configured_rtsp_port() {
    covers!("F-HST-08", "F-IMG-03");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let answer = h.prepare(&mut c, 2, "steamdeck");
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["rtsp_port"], RTSP);
    assert_eq!(answer["resumed"], false);
    {
        let book = h.engine.book();
        let launch = &book.launches[0];
        assert_eq!(launch.app.command, ["/usr/local/bin/podstage-session-app"]);
        assert_eq!(
            (launch.mode.width, launch.mode.height, launch.mode.fps),
            (1280, 800, 60)
        );
        assert_eq!(launch.keys.key[15], 0x0f);
        assert_eq!(launch.keys.key_id, 7);
        assert_eq!(launch.device.as_deref(), Some("steamdeck"));
    }
    h.finish().expect("streamer");
}

#[test]
fn prepare_app_replaces_the_session_app_for_that_launch() {
    covers!("F-HST-08");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let app = serde_json::json!({ "title": "example-game", "command": ["/usr/bin/true"], "steam_integration": false });
    let answer = c.ask(&prepare_line(2, "steamdeck", Some(app)));
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(h.engine.book().launches[0].app.title, "example-game");
    assert_eq!(c.ask(r#"{"type":"cancel","id":3}"#)["ok"], true);
    h.prepare(&mut c, 4, "steamdeck");
    let book = h.engine.book();
    assert_eq!(book.launches[1].app.title, "Steam Big Picture");
}

#[test]
fn prepare_with_a_bad_key_is_a_bad_request() {
    covers!("F-HST-08");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let line =
        prepare_line(2, "steamdeck", None).replace("000102030405060708090a0b0c0d0e0f", "xyz");
    let answer = c.ask(&line);
    assert_eq!(answer["error"]["code"], "bad_request", "{answer}");
    assert!(h.engine.book().launches.is_empty());
}

#[test]
fn a_failed_launch_carries_its_status() {
    covers!("F-HST-08");
    let h = Harness::start(60);
    h.engine.book().fail_launch = Some(podstage_host::engine::Failed {
        status: 503,
        text: "the app did not start".to_owned(),
    });
    let mut c = h.greeted();
    let answer = h.prepare(&mut c, 2, "steamdeck");
    assert_eq!(answer["error"]["code"], "launch_failed", "{answer}");
    assert_eq!(answer["error"]["status"], 503);
    assert_eq!(h.until_phase("idle").device, None);
    assert!(!h.admit([192, 0, 2, 60], RtspStep::Options));
}

#[test]
fn prepare_from_a_second_device_while_streaming_is_in_use() {
    covers!("F-HST-08");
    let h = Harness::start(60);
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    // Starting: the device that launched holds the session.
    let answer = h.prepare(&mut c, 3, "tablet");
    assert_eq!(answer["error"]["code"], "in_use", "{answer}");
    h.stream_to_client();
    let answer = h.prepare(&mut c, 4, "tablet");
    assert_eq!(answer["error"]["code"], "in_use", "{answer}");
    assert_eq!(answer["error"]["status"], 409);
    assert_eq!(h.engine.book().launches.len(), 1);
    assert!(h.engine.book().resumes.is_empty());
    // The streaming device itself resumes.
    let answer = h.prepare(&mut c, 5, "steamdeck");
    assert_eq!(answer["resumed"], true, "{answer}");
}

#[test]
fn prepare_after_disconnect_is_a_resume() {
    covers!("F-HST-08", "F-HST-11");
    let h = Harness::start(60);
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    h.stream_to_client();
    h.engine.active(Duration::from_secs(5));
    h.until_phase("grace");
    let answer = h.prepare(&mut c, 3, "tablet");
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["resumed"], true);
    assert_eq!(answer["rtsp_port"], RTSP);
    {
        let book = h.engine.book();
        assert_eq!(book.launches.len(), 1);
        assert_eq!(book.resumes[0].device.as_deref(), Some("tablet"));
    }
    let now = h.until_phase("starting");
    assert_eq!(now.device.as_deref(), Some("tablet"));
    assert_eq!(now.app_id, Some(1));
}

#[test]
fn a_prepare_during_the_ticks_write_waits_for_it() {
    covers!("F-HST-08", "F-HST-11");
    // The tick holds `busy` while it writes and syncs `stream.json`; a
    // client reacting to that file prepares meanwhile. The probe holds the
    // tick in its write of grace until the prepare is seen waiting, so the
    // order is fixed: a prepare refused in_use there fails this test on
    // every run.
    let (entered, tick_holds) = mpsc::channel();
    let (waits, prepare_waits) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let probe: Probe = Arc::new(move |point| match point {
        Point::Written(state) if state.state == StreamPhase::Grace => {
            let _ = entered.send(());
            let held = released.lock().unwrap_or_else(|e| e.into_inner());
            let _ = held.recv_timeout(WAIT);
        }
        Point::Waits => {
            let _ = waits.send(());
        }
        Point::Written(_) | Point::Refresh(_) | Point::Cancelling => {}
    });
    let h = Harness::start_probed(60, probe);
    let mut c = h.greeted();
    // Connected first: the tick runs in the accept loop.
    let mut other = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    h.stream_to_client();
    h.engine.active(Duration::from_secs(5));
    tick_holds
        .recv_timeout(WAIT)
        .expect("the tick writes grace");
    other.send(&prepare_line(3, "tablet", None));
    let waited = prepare_waits.recv_timeout(WAIT).is_ok();
    release.send(()).expect("the tick waits");
    let answer = other.line().expect("an answer");
    assert!(waited, "the prepare did not wait for the tick: {answer}");
    assert_eq!(answer["resumed"], true, "{answer}");
}

#[test]
fn a_pinging_client_holds_the_session_while_no_frame_goes_out() {
    covers!("F-HST-08", "F-HST-11");
    let (h, refreshes) = Harness::start_refreshing(60, Duration::from_secs(2));
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    // The client pings; the screen sends nothing (a first-run Steam update).
    h.engine.active(Duration::ZERO);
    h.until_phase("streaming");
    // The answer's hold ran out, a tick saw it; the pings hold the session.
    h.advance(Duration::from_secs(10));
    refreshes.two();
    let answer = h.prepare(&mut c, 3, "tablet");
    assert_eq!(answer["error"]["code"], "in_use", "{answer}");
    assert_eq!(
        h.until_phase("streaming").device.as_deref(),
        Some("steamdeck")
    );
    assert!(h.engine.book().resumes.is_empty());
    // The pinging device itself resumes.
    let answer = h.prepare(&mut c, 4, "steamdeck");
    assert_eq!(answer["resumed"], true, "{answer}");
}

#[test]
fn a_static_screen_keeps_the_streaming_device() {
    covers!("F-HST-08", "F-HST-11");
    let h = Harness::start(60);
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    h.stream_to_client();
    // The frames stop, the client pings on.
    std::thread::sleep(Duration::from_secs(3));
    let answer = h.prepare(&mut c, 3, "tablet");
    assert_eq!(answer["error"]["code"], "in_use", "{answer}");
    assert_eq!(
        h.until_phase("streaming").device.as_deref(),
        Some("steamdeck")
    );
}

#[test]
fn the_hold_starts_at_the_answer_and_a_launched_session_resumes() {
    covers!("F-HST-08");
    let dir = tempfile::tempdir().expect("temp dir");
    let h = Harness::start_holding(dir, 60, Duration::from_secs(2));
    h.engine.book().launch_held = true;
    let mut c = h.greeted();
    c.send(&prepare_line(2, "steamdeck", None));
    h.until("the launch runs", |h| h.engine.book().calls == ["launch"]);
    h.advance(Duration::from_secs(3)); // the launch outlasts the hold
    h.engine.book().launch_held = false;
    let answer = c.line().expect("an answer");
    assert_eq!(answer["resumed"], false, "nobody connected: {answer}");
    let answer = h.prepare(&mut c, 3, "tablet");
    assert_eq!(answer["error"]["code"], "in_use", "{answer}");
    // Its device's retry, also the resume of a cold start whose answer
    // the client gave up on, takes the launched session.
    let answer = h.prepare(&mut c, 4, "steamdeck");
    assert_eq!(answer["resumed"], true, "{answer}");
    h.advance(Duration::from_secs(2));
    let answer = h.prepare(&mut c, 5, "tablet");
    assert_eq!(answer["resumed"], true, "{answer}");
    let book = h.engine.book();
    assert_eq!(book.launches.len(), 1);
    let devices: Vec<_> = book.resumes.iter().map(|r| r.device.as_deref()).collect();
    assert_eq!(devices, [Some("steamdeck"), Some("tablet")]);
    assert_eq!(book.status.map(|s| s.phase), Some(Phase::Launched));
}

#[test]
fn a_cancel_during_a_launch_stops_the_session_once_the_launch_returns() {
    covers!("F-HST-08");
    let (h, cancels) = Harness::start_cancelling(60);
    h.engine.book().launch_held = true;
    let mut launcher = h.greeted();
    let mut canceller = h.greeted();
    launcher.send(&prepare_line(2, "steamdeck", None));
    h.until("the launch runs", |h| h.engine.book().calls == ["launch"]);
    canceller.send(r#"{"type":"cancel","id":3}"#);
    // The launch returns only after the cancel is counted.
    cancels.recv_timeout(WAIT).expect("the cancel arrives");
    h.engine.book().launch_held = false;
    let done = canceller.line().expect("an answer");
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(h.engine.book().calls, ["launch", "launched", "cancel"]);
    assert!(h.engine.book().status.is_none());
    let answer = launcher.line().expect("an answer");
    assert_eq!(answer["error"]["code"], "launch_failed", "{answer}");
    assert_eq!(h.until_phase("idle").device, None);
    assert!(!h.admit([192, 0, 2, 60], RtspStep::Options));
}

/// A cancel naming a device ends that device's launch or stream only: a
/// prepare that failed for one device never ends another's stream.
#[test]
fn a_cancel_naming_a_device_ends_only_that_devices_stream() {
    covers!("F-HST-08");
    let (h, cancels) = Harness::start_cancelling(60);
    h.engine.book().launch_held = true;
    let mut launcher = h.greeted();
    let mut canceller = h.greeted();
    let launching = |h: &Harness, n: usize| h.engine.book().calls.len() == n;
    let arrives = || cancels.recv_timeout(WAIT).expect("the cancel arrives");
    launcher.send(&prepare_line(2, "steamdeck", None));
    h.until("the launch runs", |h| launching(h, 1));
    canceller.send(r#"{"type":"cancel","id":3,"device":"tablet"}"#);
    arrives();
    h.engine.book().launch_held = false;
    let done = canceller.line().expect("an answer");
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(launcher.line().expect("an answer")["ok"], true);
    h.stream_to_client();
    let done = canceller.ask(r#"{"type":"cancel","id":4,"device":"tablet"}"#);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(h.engine.book().calls, ["launch", "launched"]);
    assert_eq!(
        h.until_phase("streaming").device.as_deref(),
        Some("steamdeck")
    );
    assert!(
        h.admit([192, 0, 2, 60], RtspStep::Options),
        "the gate stays armed"
    );
    // Its own device's: the stream ends, and a launch under way of that
    // device is answered launch_failed.
    let done = canceller.ask(r#"{"type":"cancel","id":5,"device":"steamdeck"}"#);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(h.until_phase("idle").device, None);
    // The arrivals of the cancels so far.
    while cancels.try_recv().is_ok() {}
    h.engine.book().launch_held = true;
    launcher.send(&prepare_line(6, "steamdeck", None));
    h.until("the second launch runs", |h| launching(h, 4));
    canceller.send(r#"{"type":"cancel","id":7,"device":"steamdeck"}"#);
    arrives();
    h.engine.book().launch_held = false;
    let done = canceller.line().expect("an answer");
    assert_eq!(done["ok"], true, "{done}");
    let answer = launcher.line().expect("an answer");
    assert_eq!(answer["error"]["code"], "launch_failed", "{answer}");
    assert_eq!(h.engine.book().cancels, 2);
}

#[test]
fn grace_zero_never_expires() {
    covers!("F-HST-11");
    let h = Harness::start(0);
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    h.stream_to_client();
    h.engine.active(Duration::from_secs(86_400 * 30));
    h.until_phase("grace");
    std::thread::sleep(harness::TICK * 10);
    assert_eq!(h.engine.book().cancels, 0);
    assert!(
        h.stream()
            .is_some_and(|s| s.state == podstage_proto::host::StreamPhase::Grace)
    );
}

#[test]
fn grace_expiry_ends_the_app_and_goes_idle() {
    covers!("F-HST-11");
    let h = Harness::start(1);
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    h.stream_to_client();
    h.engine.active(Duration::from_secs(3));
    let now = h.until_phase("idle");
    assert_eq!(now.device, None);
    assert_eq!(h.engine.book().cancels, 1);
    assert!(!h.admit([192, 0, 2, 60], RtspStep::Options));
    // The next prepare launches again.
    let answer = h.prepare(&mut c, 3, "tablet");
    assert_eq!(answer["resumed"], false, "{answer}");
    assert_eq!(h.engine.book().launches.len(), 2);
}

#[test]
fn stream_json_follows_the_states() {
    covers!("F-HST-10", "F-HST-11");
    let h = Harness::start(60);
    let idle = h.until_phase("idle");
    assert_eq!(
        (idle.device.clone(), idle.app_id, idle.mode.clone()),
        (None, None, None)
    );
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    let starting = h.until_phase("starting");
    assert_eq!(starting.device.as_deref(), Some("steamdeck"));
    assert_eq!(starting.app_id, Some(1));
    assert_eq!(starting.mode.as_ref().map(|m| m.fps), Some(60));
    assert!(starting.since >= idle.since);
    h.stream_to_client();
    let streaming = h.stream().expect("stream.json");
    assert!(
        streaming
            .codec
            .is_some_and(|c| c == podstage_proto::host::Codec::Hevc)
    );
    // stats.json follows stream.json within the tick that wrote it: no
    // reader gets an order of the two files.
    h.until("stats.json names the stream", |h| {
        h.stats().is_some_and(|s| s.stream.is_some())
    });
    let stats = h.stats().expect("stats.json");
    assert_eq!(stats.round_trip_ms, Some(4.0));
    h.engine.active(Duration::from_secs(5));
    h.until_phase("grace");
    assert_eq!(c.ask(r#"{"type":"cancel","id":3}"#)["ok"], true);
    assert_eq!(h.until_phase("idle").codec, None);
    let status = c.ask(r#"{"type":"status","id":4}"#);
    assert_eq!(status["stream"]["state"], "idle", "{status}");
}

#[test]
fn subscribe_sends_each_change() {
    covers!("F-HST-10");
    let h = Harness::start(60);
    let mut watcher = h.greeted();
    let first = watcher.ask(r#"{"type":"subscribe","id":2}"#);
    assert_eq!(first["stream"]["state"], "idle", "{first}");
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    let event = watcher.line().expect("an event");
    assert_eq!(event["event"], "stream", "{event}");
    assert_eq!(event["state"], "starting");
    assert_eq!(event["device"], "steamdeck");
}

#[test]
fn state_files_are_replaced_atomically() {
    covers!("F-HST-10");
    let dir = tempfile::tempdir().expect("temp dir");
    let outside = tempfile::tempdir().expect("temp dir");
    let target = outside.path().join("kept");
    std::fs::write(&target, "kept").expect("write");
    symlink(&target, dir.path().join("stream.json")).expect("symlink");
    let h = Harness::start_in(dir, 60);
    h.until("stream.json is a file", |h| {
        std::fs::symlink_metadata(h.dir.path().join("stream.json"))
            .is_ok_and(|m| m.file_type().is_file())
    });
    assert_eq!(std::fs::read_to_string(&target).expect("read"), "kept");
    let stats = h.dir.path().join("stats.json");
    h.until("stats.json exists", |_| stats.exists());
    let first = std::fs::metadata(&stats).expect("stats").ino();
    h.until("stats.json is replaced", |_| {
        std::fs::metadata(&stats).is_ok_and(|m| m.ino() != first)
    });
    assert!(h.stats().is_some());
}

#[test]
fn first_request_other_than_hello_is_refused() {
    covers!("R-HST-02", "F-HST-12");
    let h = Harness::start(60);
    let mut c = h.connect();
    let answer = c.ask(r#"{"type":"status","id":5}"#);
    assert_eq!(answer["error"]["code"], "bad_request", "{answer}");
    assert_eq!(answer["id"], 5);
    assert_eq!(c.line(), None);
}

#[test]
fn contract_mismatch_closes_after_the_answer() {
    covers!("R-HST-02", "F-HST-12");
    let h = Harness::start(60);
    let mut c = h.connect();
    let answer = c.ask(r#"{"type":"hello","id":1,"contract":1}"#);
    assert_eq!(answer["error"]["code"], "contract_mismatch", "{answer}");
    assert_eq!(answer["contract"], 3);
    assert_eq!(c.line(), None);
}

#[test]
fn hello_names_the_session_and_its_capabilities() {
    covers!("R-HST-02", "F-HST-12");
    let h = Harness::start(60);
    let mut c = h.connect();
    let answer = c.ask(r#"{"type":"hello","id":1,"contract":3}"#);
    assert_eq!(answer["session"], "stream-a", "{answer}");
    assert_eq!(answer["build"], "test-build");
    assert_eq!(answer["capabilities"]["codecs"], 0x0101);
    // The session's own IPv4 addresses, as its namespace lists them: in a
    // session, what pasta copied from the host.
    let mut own: Vec<String> = Vec::new();
    for (_, address) in podstage_core::sys::interface_ipv4().unwrap() {
        if !own.contains(&address.to_string()) {
            own.push(address.to_string());
        }
    }
    match own.is_empty() {
        true => assert!(answer.get("addresses").is_none(), "{answer}"),
        false => assert_eq!(answer["addresses"], serde_json::json!(own), "{answer}"),
    }
}

#[test]
fn over_limit_line_closes_the_connection() {
    covers!("R-HST-01", "F-HST-12");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let line = format!(
        r#"{{"type":"status","id":2,"pad":"{}"}}"#,
        "x".repeat(70_000)
    );
    // The streamer closes after the limit; the rest of the line may not go out.
    c.send_lossy(&line);
    let answer = c.line().expect("an answer");
    assert_eq!(answer["error"]["code"], "bad_request", "{answer}");
    assert_eq!(answer["id"], 0);
    assert_eq!(c.line(), None);
}

/// A client in a child pid namespace, the shape of the app sandbox, gets
/// no answer; the same client outside it does. The host may close before
/// the hello is out: a broken pipe is no answer as well.
#[test]
fn peer_in_child_pid_namespace_is_dropped_without_answer() {
    covers!("R-HST-03", "F-HST-12");
    let h = Harness::start(60);
    let client = "import socket,sys\n\
        s=socket.socket(socket.AF_UNIX)\n\
        s.connect(sys.argv[1])\n\
        s.settimeout(5)\n\
        try:\n  s.sendall(b'{\"type\":\"hello\",\"id\":1,\"contract\":3}\\n')\n  data=s.recv(65536)\n\
        except (BrokenPipeError, ConnectionResetError):\n  data=b''\n\
        sys.stdout.write(repr(data))\n";
    let socket = h.socket();
    let run = |prefix: &[&str]| {
        let mut argv: Vec<&str> = prefix.to_vec();
        argv.extend(["python3", "-c", client]);
        let out = Command::new(argv[0])
            .args(&argv[1..])
            .arg(&socket)
            .stdin(Stdio::null())
            .output()
            .expect("run the client");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let plain = run(&[]);
    assert!(plain.contains(r#""ok":true"#), "{plain}");
    let nested = run(&["unshare", "-Upf", "--fork", "--map-root-user"]);
    assert_eq!(
        nested, "b''",
        "a peer in a child pid namespace got an answer"
    );
    assert!(h.socket().exists());
}

/// The entrypoint's saves watcher is a child of the streamer's process
/// that the streamer did not start: it is neither reaped nor signalled.
#[test]
fn never_reaps_a_foreign_child() {
    covers!("F-HST-12");
    let mut done = Command::new("true").spawn().expect("spawn true");
    let mut watcher = Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    let mut h = Harness::start(1);
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    h.stream_to_client();
    h.engine.active(Duration::from_secs(3));
    h.until_phase("idle");
    assert_eq!(c.ask(r#"{"type":"stop","id":3}"#)["ok"], true);
    h.join().expect("streamer");
    assert!(h.engine.book().closed);
    std::thread::sleep(Duration::from_millis(100));
    let reaped = done.try_wait();
    assert!(
        matches!(reaped, Ok(Some(_))),
        "the exited child was reaped by another wait: {reaped:?}"
    );
    assert!(
        matches!(watcher.try_wait(), Ok(None)),
        "the watcher was signalled"
    );
    watcher.kill().expect("kill sleep");
    let _ = watcher.wait();
}

#[test]
fn stop_and_sigterm_end_stream_and_app_and_remove_the_socket() {
    covers!("F-HST-12");
    let mut h = Harness::start(60);
    let mut c = h.greeted();
    h.prepare(&mut c, 2, "steamdeck");
    let answer = c.ask(r#"{"type":"stop","id":3}"#);
    assert_eq!(answer["ok"], true, "{answer}");
    h.join().expect("stop ends with success");
    assert!(h.engine.book().closed);
    assert!(!h.socket().exists());

    let h = Harness::start(60);
    let socket = h.socket();
    let engine = h.engine.clone();
    h.finish().expect("SIGTERM ends with success");
    assert!(engine.book().closed);
    assert!(!socket.exists());
}

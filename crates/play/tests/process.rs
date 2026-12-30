//! The binary as the client runs it: stdout, exit code, SIGTERM. SDL draws
//! offscreen with its software renderer and plays to its dummy audio
//! driver; the host is a local listener that never answers. No GPU, no
//! display.

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::os::unix::ffi::OsStrExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use podstage_testkit::covers;
use rustix::process::{Pid, Signal, kill_process};

const FIXTURE: &str = include_str!("fixtures/ticket.json");
const WAIT: Duration = podstage_testkit::wait::LIVENESS;

fn play(args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_podstage-play"));
    cmd.args(args)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("SDL_VIDEO_DRIVER", "offscreen")
        .env("SDL_RENDER_DRIVER", "software")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// Every stdout line as JSON, as it comes. A line that is not one JSON
/// object fails the test.
fn lines(child: &mut Child) -> Receiver<serde_json::Value> {
    let out = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            let line = line.expect("utf-8 line");
            let value: serde_json::Value =
                serde_json::from_str(&line).unwrap_or_else(|e| panic!("{line:?}: {e}"));
            assert!(value.is_object(), "{line}");
            if tx.send(value).is_err() {
                return;
            }
        }
    });
    rx
}

fn next(rx: &Receiver<serde_json::Value>) -> serde_json::Value {
    rx.recv_timeout(WAIT).expect("an event line")
}

fn wait(child: &mut Child) -> i32 {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        if let Some(status) = child.try_wait().expect("wait") {
            return status.code().expect("an exit code, not a signal");
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("podstage-play did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn bad_ticket_exits_4_with_ended_error() {
    covers!("F-PLY-01", "F-PLY-02");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("ticket.json");
    std::fs::write(&path, "{\"sandbox\": \"stream-a\"}").expect("write");
    let mut child = play(&["--ticket", path.to_str().expect("path")])
        .spawn()
        .expect("start");
    let rx = lines(&mut child);
    let ended = next(&rx);
    assert_eq!(ended["event"], "ended", "{ended}");
    assert_eq!(ended["reason"], "error", "{ended}");
    assert!(ended["detail"].as_str().is_some_and(|d| !d.is_empty()));
    assert_eq!(wait(&mut child), 4);
    assert!(
        rx.recv_timeout(Duration::from_secs(1)).is_err(),
        "ended is the last line"
    );
    assert!(!path.exists(), "a refused ticket is removed too");
}

#[test]
fn a_missing_ticket_exits_4() {
    covers!("F-PLY-01", "F-PLY-02");
    for args in [&["--ticket", "/nonexistent/ticket.json"][..], &[]] {
        let mut child = play(args).spawn().expect("start");
        let rx = lines(&mut child);
        let ended = next(&rx);
        assert_eq!(
            (ended["event"].as_str(), ended["reason"].as_str()),
            (Some("ended"), Some("error"))
        );
        assert_eq!(wait(&mut child), 4, "{args:?}");
    }
}

#[test]
fn a_usage_error_removes_every_named_ticket() {
    covers!("F-PLY-01", "F-PLY-02");
    let dir = tempfile::tempdir().expect("tempdir");
    let (a, b) = (dir.path().join("a.json"), dir.path().join("b.json"));
    let (sa, sb) = (a.to_str().expect("path"), b.to_str().expect("path"));
    for args in [
        &["--ticket", sa, "--bogus"][..],
        &["--bogus", "--ticket", sa],
        &["--ticket", sa, "--ticket", sb],
    ] {
        for p in [&a, &b] {
            std::fs::write(p, FIXTURE).expect("write");
        }
        let mut child = play(args).spawn().expect("start");
        let rx = lines(&mut child);
        let ended = next(&rx);
        assert_eq!(
            (ended["event"].as_str(), ended["reason"].as_str()),
            (Some("ended"), Some("error"))
        );
        assert_eq!(wait(&mut child), 4, "{args:?}");
        assert!(!a.exists(), "{args:?}");
        let named_b = args.contains(&sb);
        assert_eq!(b.exists(), !named_b, "{args:?}: only named files go");
    }
}

#[test]
fn the_absolute_mouse_flag_is_accepted() {
    covers!("F-RMT-07");
    let mut child = play(&["--absolute-mouse", "--ticket", "/nonexistent/ticket.json"])
        .spawn()
        .expect("start");
    let rx = lines(&mut child);
    let detail = next(&rx)["detail"].as_str().unwrap_or("").to_owned();
    assert!(!detail.contains("unknown argument"), "{detail}");
    assert_eq!(wait(&mut child), 4);
}

#[test]
fn sigterm_emits_ended_user() {
    covers!("F-PLY-07", "F-PLY-02");
    // Takes the RTSP connection and never answers: the stream stays in
    // its handshake until the signal.
    let host = TcpListener::bind("127.0.0.1:0").expect("listener");
    let port = host.local_addr().expect("addr").port();
    let (accepted, got) = mpsc::channel();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for conn in host.incoming().flatten() {
            held.push(conn);
            let _ = accepted.send(());
        }
    });
    let mut ticket: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    ticket["address"] = "127.0.0.1".into();
    ticket["rtsp_port"] = port.into();
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("ticket.json");
    std::fs::write(&path, ticket.to_string()).expect("write");

    let mut child = play(&["--ticket", path.to_str().expect("path"), "--stats"])
        .spawn()
        .expect("start");
    let rx = lines(&mut child);
    assert_eq!(next(&rx)["event"], "connecting");
    got.recv_timeout(WAIT).expect("the RTSP connection");
    kill_process(Pid::from_child(&child), Signal::TERM).expect("SIGTERM");
    let ended = loop {
        let event = next(&rx);
        // Stats lines may come first; nothing else may.
        match event["event"].as_str() {
            Some("stats") => continue,
            Some("ended") => break event,
            _ => panic!("unexpected {event}"),
        }
    };
    assert_eq!(ended["reason"], "user", "{ended}");
    assert_eq!(wait(&mut child), 0);
}

#[test]
fn a_missing_ticket_is_named_whatever_its_bytes() {
    covers!("F-PLY-01", "F-PLY-02");
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir
        .path()
        .join(std::ffi::OsStr::from_bytes(b"ticket-\xff.json"));
    // A folder reads as unreadable for every user, root included.
    for path in [missing.as_path(), dir.path()] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_podstage-play"))
            .arg("--ticket")
            .arg(path)
            .stdout(Stdio::piped())
            .spawn()
            .expect("start");
        let rx = lines(&mut child);
        let ended = next(&rx);
        let detail = ended["detail"].as_str().unwrap_or_default();
        assert!(detail.starts_with("cannot read the ticket "), "{detail}");
        assert_eq!(wait(&mut child), 4, "{path:?}");
    }
}

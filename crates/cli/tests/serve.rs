//! `podstage serve` as a process: it answers on its socket, ends cleanly
//! on SIGTERM and SIGINT, and a second one refuses.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use podstage_testkit::covers;
use rustix::process::{Pid, Signal, kill_process};

/// A scratch install: every XDG folder below `root`, instance `dev`, and a
/// config naming a free web port (the loopback listener is always bound;
/// the default port may be taken on the machine that runs the test).
fn serve(root: &Path) -> Command {
    let config = root.join("config/podstage/podstage.toml");
    if !config.exists() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, format!("schema = 1\n\n[web]\nport = {port}\n")).unwrap();
    }
    let mut cmd = podstage(root);
    cmd.arg("serve");
    cmd
}

/// The binary in the scratch install of `root`.
fn podstage(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_podstage"));
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .env("PODSTAGE_INSTANCE", "dev")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn socket(root: &Path) -> PathBuf {
    root.join("runtime/podstage-api-dev/api.sock")
}

fn hello(socket: &Path) -> Option<String> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    stream
        .write_all(b"GET /api/v1/hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut out = String::new();
    stream.read_to_string(&mut out).ok()?;
    Some(out)
}

/// Waits until the service answers on its socket.
fn answering(child: &mut Child, socket: &Path) -> String {
    let deadline = podstage_testkit::wait::deadline();
    loop {
        if let Some(answer) = hello(socket) {
            return answer;
        }
        if let Ok(Some(status)) = child.try_wait() {
            panic!("serve ended early with {status}");
        }
        assert!(Instant::now() < deadline, "serve never answered");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// How long an idle serve may take to end after a signal: its stop grace
/// (5 s) and slack. The end in time is what the tests check; raised to the
/// liveness bound, a serve that waits out a 30 s timer passes them.
const ENDS_WITHIN: Duration = Duration::from_secs(10);

fn exits_within(child: &mut Child, limit: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("serve did not end within {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn signal(child: &Child, signal: Signal) {
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    kill_process(pid, signal).unwrap();
}

#[test]
fn test_serve_ends_cleanly_on_sigterm() {
    covers!("R-SRV-08", "T-API-09", "F-SVC-05");
    for sig in [Signal::TERM, Signal::INT] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut child = serve(root).spawn().unwrap();
        let answer = answering(&mut child, &socket(root));
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        signal(&child, sig);
        let status = exits_within(&mut child, ENDS_WITHIN);
        assert!(status.success(), "{sig:?}: {status}");
        assert!(!socket(root).exists(), "the socket file is removed");
    }
}

#[test]
fn test_a_second_serve_refuses_and_exits_1() {
    covers!("F-SVC-05");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut first = serve(root).spawn().unwrap();
    answering(&mut first, &socket(root));
    let second = serve(root).output().unwrap();
    assert_eq!(second.status.code(), Some(1));
    let err = String::from_utf8_lossy(&second.stderr);
    assert!(err.contains("busy"), "{err}");
    assert!(err.contains("api.sock"), "{err}");
    signal(&first, Signal::TERM);
    assert!(exits_within(&mut first, ENDS_WITHIN).success());
}

/// Starts `serve` with `args`, waits for its socket, ends it and answers
/// its log.
fn served_log(root: &Path, args: &[&str]) -> String {
    let mut child = serve(root).args(args).spawn().unwrap();
    answering(&mut child, &socket(root));
    kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn test_bind_and_port_override_the_config() {
    covers!("F-CLI-10");
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let log = served_log(dir.path(), &["--bind", "lan", "--port", &port.to_string()]);
    assert!(
        log.contains(&format!("serving the LAN on 0.0.0.0:{port}")),
        "{log}"
    );

    let config = dir.path().join("config/podstage/podstage.toml");
    std::fs::write(&config, "schema = 1\n\n[web]\nlan = true\n").unwrap();
    let port = free_port();
    let log = served_log(
        dir.path(),
        &["--bind", "127.0.0.1", "--port", &port.to_string()],
    );
    assert!(
        log.contains(&format!(
            "serving the local web session on 127.0.0.1:{port}"
        )),
        "{log}"
    );
}

#[test]
fn test_the_web_commands_name_the_port_the_service_serves() {
    covers!("F-CLI-11", "F-CLI-12");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let port = free_port();
    let mut child = serve(root)
        .args(["--port", &port.to_string()])
        .spawn()
        .unwrap();
    answering(&mut child, &socket(root));
    for args in [["web", "status"], ["web", "invite"]] {
        let out = podstage(root).args(args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{out:?}");
        assert!(text.contains(&format!("http://127.0.0.1:{port}")), "{text}");
    }
    signal(&child, Signal::TERM);
    assert!(exits_within(&mut child, ENDS_WITHIN).success());
}

#[test]
fn test_a_bad_bind_or_port_is_a_usage_error() {
    covers!("F-CLI-10", "T-CLI-04");
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["--bind", "0.0.0.0"][..],
        &["--bind", ""],
        &["--port", "0"],
        &["--port", "65536"],
        &["--port", "x"],
    ] {
        let out = serve(dir.path()).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
    }
}

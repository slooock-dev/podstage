//! What every version keeps for the one before it (CONTRIBUTING, Releases).
//! The watcher of an update is the older program and the way back from a
//! version it cannot know: a change that breaks one of these answers turns
//! every update to it into a way back, and nobody sees it before the
//! release is out.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use podstage_testkit::net::free_port;
use podstage_testkit::{covers, put};
use serde_json::Value;

/// The binary in a scratch install below `root`, as the unit runs it: no
/// instance, hence the paths of the real one.
fn podstage(root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_podstage"));
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn config(root: &Path, text: &str) {
    put(root.join("config/podstage/podstage.toml"), text);
}

/// Ends the service whatever the test says.
struct Served(Child);

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The body of `hello`, asked as plain HTTP/1.1 over the socket an older
/// version knows.
fn hello(root: &Path) -> Option<Value> {
    let mut stream = UnixStream::connect(root.join("runtime/podstage-api/api.sock")).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    stream
        .write_all(b"GET /api/v1/hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut out = String::new();
    stream.read_to_string(&mut out).ok()?;
    let (head, body) = out.split_once("\r\n\r\n")?;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    serde_json::from_str(body).ok()
}

#[test]
fn test_an_older_version_finds_what_it_asks_for() {
    covers!("F-UPD-06");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    config(
        root,
        &format!("schema = 1\n\n[web]\nport = {}\n", free_port()),
    );
    let said = podstage(root, &["--version"]).output().unwrap();
    let own = env!("CARGO_PKG_VERSION");
    assert_eq!(
        String::from_utf8_lossy(&said.stdout).trim(),
        format!("podstage {own}")
    );
    let mut serve = Served(podstage(root, &["serve"]).spawn().unwrap());
    let end = podstage_testkit::wait::deadline();
    let answer = loop {
        if let Some(answer) = hello(root) {
            break answer;
        }
        if let Ok(Some(status)) = serve.0.try_wait() {
            panic!("serve ended early with {status}");
        }
        assert!(Instant::now() < end, "serve never answered");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(answer["version"], own);
}

#[test]
fn test_reads_says_whether_the_settings_are_this_versions() {
    covers!("F-UPD-06");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let reads = || {
        let out = podstage(root, &["update-watch", "--reads"])
            .output()
            .unwrap();
        out.status.success()
    };
    assert!(reads(), "nothing lies there yet");
    config(root, "schema = 1\n\n[host]\nname = \"a pc\"\n");
    assert!(reads());
    config(root, "schema = 1\n\n[host]\na_later_key = true\n");
    assert!(!reads());
    config(root, "schema = 1\n");
    put(
        root.join("data/podstage/state/web/devices.json"),
        r#"{"version": 99, "devices": "of a later version"}"#,
    );
    assert!(!reads());
}

/// Started by hand with nothing under way it touches nothing.
#[test]
fn test_the_watcher_does_nothing_without_an_update() {
    covers!("F-UPD-05");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    config(root, "schema = 1\n");
    let out = podstage(root, &["update-watch"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!root.join("data/podstage/state/update.json").exists());
    assert!(!root.join("runtime/systemd").exists());
}

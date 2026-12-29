//! gamescope's helpers in the session's app: `perf-probe` against a
//! stand-in gamescope that speaks the control protocol, `touch-pin`
//! against stand-ins of `xprop` and `gamescopectl`.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_proto::session_files::PerfFile;
use podstage_testkit::covers;

use super::podstage;

/// An executable `sh` script at `path`.
fn exe(path: &Path, body: &str) {
    podstage_testkit::script(path, format!("#!/bin/sh\n{body}"));
}

/// `bin` first on the caller's `PATH`.
fn path_with(bin: &Path) -> String {
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

/// A `gamescopectl` that appends its arguments to `calls`.
fn gamescopectl(bin: &Path, calls: &Path) {
    exe(
        &bin.join("gamescopectl"),
        &format!("echo \"$*\" >> '{}'\n", calls.display()),
    );
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .map(|t| t.lines().map(String::from).collect())
        .unwrap_or_default()
}

/// How long the perf probe may take to end after gamescope went. The end
/// in time is what the tests check: raised to the liveness bound, a probe
/// that waits out its 60 s connect wait passes them.
const PROBE_ENDS: Duration = Duration::from_secs(10);

fn wait_exit(child: &mut Child, within: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

// ---- a stand-in gamescope ---------------------------------------------------

/// One Wayland message.
fn message(object: u32, opcode: u16, args: &[u8]) -> Vec<u8> {
    let size = (args.len() + 8) as u32;
    let mut m = object.to_ne_bytes().to_vec();
    m.extend_from_slice(&(size << 16 | u32::from(opcode)).to_ne_bytes());
    m.extend_from_slice(args);
    m
}

fn uint(v: u32) -> Vec<u8> {
    v.to_ne_bytes().to_vec()
}

fn string(s: &str) -> Vec<u8> {
    let mut b = uint(s.len() as u32 + 1);
    b.extend_from_slice(s.as_bytes());
    b.push(0);
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
    b
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes(b[at..at + 4].try_into().unwrap())
}

/// Serves one client: the registry lists an unrelated global and
/// `gamescope_control` v6; a frame time request is answered with 60 fps
/// frames once `answer` is set; held ones are answered then. Ends when
/// `stop` is set, closing the connection.
fn gamescope(listener: UnixListener, answer: Arc<AtomicBool>, stop: Arc<AtomicBool>) {
    let (mut conn, _) = listener.accept().unwrap();
    conn.set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    let mut buf = Vec::new();
    let (mut registry, mut control) = (0, 0);
    let mut held: Vec<u32> = Vec::new();
    let frame_ns: u64 = 16_666_667;
    let send = |conn: &mut UnixStream, m: Vec<u8>| {
        let _ = conn.write_all(&m);
    };
    while !stop.load(Ordering::SeqCst) {
        let mut chunk = [0u8; 4096];
        match conn.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
        while buf.len() >= 8 {
            let size = (word(&buf, 4) >> 16) as usize;
            if buf.len() < size {
                break;
            }
            let (object, opcode) = (word(&buf, 0), word(&buf, 4) & 0xffff);
            let body = buf[8..size].to_vec();
            buf.drain(..size);
            match (object, opcode) {
                (1, 1) => {
                    registry = word(&body, 0);
                    let mut other = uint(1);
                    other.extend(string("wl_compositor"));
                    other.extend(uint(4));
                    send(&mut conn, message(registry, 0, &other));
                    let mut ctl = uint(7);
                    ctl.extend(string("gamescope_control"));
                    ctl.extend(uint(6));
                    send(&mut conn, message(registry, 0, &ctl));
                }
                (1, 0) => send(&mut conn, message(word(&body, 0), 0, &uint(1))),
                (r, 0) if r == registry && registry != 0 => {
                    // name, interface, version, new id
                    assert_eq!(word(&body, 0), 7, "binds gamescope_control");
                    let len = word(&body, 4) as usize;
                    let at = 8 + len.next_multiple_of(4);
                    assert_eq!(word(&body, at), 6, "at version 6");
                    control = word(&body, at + 4);
                }
                (c, 6) if c == control && control != 0 => held.push(word(&body, 0)),
                _ => {}
            }
        }
        if answer.load(Ordering::SeqCst) {
            for app_id in held.drain(..) {
                let mut args = uint(app_id);
                args.extend(uint(frame_ns as u32));
                args.extend(uint((frame_ns >> 32) as u32));
                send(&mut conn, message(control, 3, &args));
            }
        }
    }
}

/// Waits for a `perf.json` that `ok` takes.
fn perf_until(file: &Path, ok: impl Fn(&PerfFile) -> bool) -> (String, PerfFile) {
    let deadline = podstage_testkit::wait::deadline();
    loop {
        if let Ok(text) = fs::read_to_string(file)
            && let Ok(perf) = serde_json::from_str::<PerfFile>(&text)
            && ok(&perf)
        {
            return (text, perf);
        }
        assert!(Instant::now() < deadline, "no such perf.json in time");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn test_perf_probe_writes_perf_json_in_the_contract_shape() {
    let _procs = super::procs_shared();
    covers!("F-MON-04");
    let t = tempfile::tempdir().unwrap();
    let (bin, share, runtime) = (
        t.path().join("bin"),
        t.path().join("share"),
        t.path().join("runtime"),
    );
    // The probe writes into the share dir's app folder.
    let app = share.join("app");
    for d in [&app, &runtime] {
        fs::create_dir_all(d).unwrap();
    }
    let calls = t.path().join("gamescopectl.calls");
    gamescopectl(&bin, &calls);
    let listener = UnixListener::bind(runtime.join("gamescope-0")).unwrap();
    let (answer, stop) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let server = {
        let (answer, stop) = (answer.clone(), stop.clone());
        thread::spawn(move || gamescope(listener, answer, stop))
    };
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut probe = podstage()
        .arg("perf-probe")
        .env("HOME", t.path())
        .env("PATH", path_with(&bin))
        .env("PS_SHARE_DIR", &share)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("GAMESCOPE_WAYLAND_DISPLAY", "gamescope-0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let file: PathBuf = app.join("perf.json");

    // Nothing drawn yet: samples 0 and no fps, which differs from no file.
    let (text, idle) = perf_until(&file, |_| true);
    assert_eq!(idle.samples, 0, "{text}");
    assert_eq!(idle.fps, None, "{text}");
    assert!(!text.contains("fps"), "{text}");
    answer.store(true, Ordering::SeqCst);

    // Steam's menu draws at 60 fps.
    let (text, perf) = perf_until(&file, |p| p.samples > 0);
    assert_eq!(perf.schema, 1);
    assert_eq!(perf.source, "gamescope_control");
    assert_eq!(perf.app_id, 769, "Steam's own windows without a game");
    assert_eq!(perf.fps, Some(60.0), "{text}");
    assert!(perf.ts >= started && perf.ts <= started + 30, "{text}");
    assert!(text.len() <= 4096);
    assert_eq!(text.matches('\n').count(), 1, "one line: {text:?}");
    assert!(text.ends_with("}\n"), "{text:?}");
    assert!(text.contains("\"fps\":60.0"), "one decimal: {text}");
    assert!(!app.join("perf.json.tmp").exists());
    assert_eq!(lines(&calls), ["mangoapp_use_output_timing 0"]);

    // gamescope goes: the probe ends with it.
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    let status = wait_exit(&mut probe, PROBE_ENDS);
    let mut err = String::new();
    probe
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    assert_eq!(status.and_then(|s| s.code()), Some(0), "{err}");
}

#[test]
fn test_perf_probe_keys_the_focused_window_without_steam() {
    let _procs = super::procs_shared();
    covers!("F-MON-04");
    let t = tempfile::tempdir().unwrap();
    let (bin, share, runtime) = (
        t.path().join("bin"),
        t.path().join("share"),
        t.path().join("runtime"),
    );
    let app = share.join("app");
    for d in [&app, &runtime] {
        fs::create_dir_all(d).unwrap();
    }
    gamescopectl(&bin, &t.path().join("gamescopectl.calls"));
    // gamescope's focus property of a launcher session: a window id.
    let focus = t.path().join("focus");
    fs::write(&focus, "GAMESCOPE_FOCUSED_WINDOW = 4194307\n").unwrap();
    exe(&bin.join("xprop"), &format!("cat '{}'\n", focus.display()));
    let listener = UnixListener::bind(runtime.join("gamescope-0")).unwrap();
    let (answer, stop) = (
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
    );
    let server = {
        let (answer, stop) = (answer.clone(), stop.clone());
        thread::spawn(move || gamescope(listener, answer, stop))
    };
    let mut probe = podstage()
        .args(["perf-probe", "--focused"])
        .env("HOME", t.path())
        .env("PATH", path_with(&bin))
        .env("PS_SHARE_DIR", &share)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("GAMESCOPE_WAYLAND_DISPLAY", "gamescope-0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let file: PathBuf = app.join("perf.json");

    let (text, perf) = perf_until(&file, |p| p.samples > 0);
    assert_eq!(perf.app_id, 4_194_307, "{text}");
    assert_eq!(perf.fps, Some(60.0), "{text}");
    // The focus moves: the other window's frames are reported.
    fs::write(&focus, "GAMESCOPE_FOCUSED_WINDOW = 6291458\n").unwrap();
    perf_until(&file, |p| p.app_id == 6_291_458 && p.samples > 0);
    // No focused window: nothing is measured.
    fs::write(&focus, "GAMESCOPE_FOCUSED_WINDOW:  not found.\n").unwrap();
    perf_until(&file, |p| p.app_id == 0 && p.samples == 0);

    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    let status = wait_exit(&mut probe, PROBE_ENDS);
    assert_eq!(status.and_then(|s| s.code()), Some(0));
}

#[test]
fn test_touch_pin_repins_on_a_differing_write() {
    let _procs = super::procs_shared();
    covers!("F-IMG-07");
    let t = tempfile::tempdir().unwrap();
    let bin = t.path().join("bin");
    let calls = t.path().join("gamescopectl.calls");
    let spy = t.path().join("xprop.args");
    gamescopectl(&bin, &calls);
    // Steam's writes as `xprop -spy` prints them, then the spy ends.
    exe(
        &bin.join("xprop"),
        &format!(
            "echo \"$*\" > '{}'\n\
             echo 'STEAM_TOUCH_CLICK_MODE:  not found.'\n\
             echo 'STEAM_TOUCH_CLICK_MODE(CARDINAL) = 1'\n\
             echo 'STEAM_TOUCH_CLICK_MODE(CARDINAL) = 4'\n\
             echo 'STEAM_TOUCH_CLICK_MODE(CARDINAL) = 1'\n\
             echo 'STEAM_TOUCH_CLICK_MODE(CARDINAL) = 0'\n",
            spy.display()
        ),
    );
    let run = |pin: Option<&str>| {
        let _ = fs::remove_file(&calls);
        let _ = fs::remove_file(&spy);
        let mut cmd = podstage();
        cmd.arg("touch-pin")
            .env("HOME", t.path())
            .env("PATH", path_with(&bin))
            .env_remove("PS_TOUCH_CLICK_MODE");
        if let Some(pin) = pin {
            cmd.env("PS_TOUCH_CLICK_MODE", pin);
        }
        cmd.output().unwrap()
    };

    // The default pin 1: set once, then again on each write of another
    // mode (4, 0), not on a write of the pin itself.
    let out = run(None);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(lines(&spy), ["-spy -root STEAM_TOUCH_CLICK_MODE"]);
    assert_eq!(lines(&calls), ["touch_click_mode 1"; 3], "{err}");
    assert!(err.contains("pinned to 1"), "{err}");
    // The spy's end is said: pointer input dies at Steam's next write.
    assert!(err.contains("pin stopped"), "{err}");
    assert_eq!(out.status.code(), Some(1), "{err}");

    // Another pin: Steam's 1 differs from it too.
    let out = run(Some("2"));
    assert_eq!(lines(&calls), ["touch_click_mode 2"; 5], "{out:?}");

    // `steam` leaves Steam's choice: nothing is set, nothing followed.
    let out = run(Some("steam"));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(lines(&calls).is_empty());
    assert!(lines(&spy).is_empty());
}

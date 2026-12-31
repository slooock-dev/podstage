//! `perf-probe` beside the session's app, against the message queue
//! ferriscope feeds and a stand-in of `xprop`.

use std::fs;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_core::sys::MessageQueue;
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

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .map(|t| t.lines().map(String::from).collect())
        .unwrap_or_default()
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

/// The messages ferriscope sends `mangoapp`, in a queue keyed by a file of
/// the working directory, become `perf.json` in the contract's shape.
#[test]
fn test_perf_probe_writes_the_frame_times_ferriscope_sends() {
    let _procs = super::procs_shared();
    covers!("F-MON-04");
    let t = tempfile::tempdir().unwrap();
    let (bin, app) = (t.path().join("bin"), t.path().join("share/app"));
    fs::create_dir_all(&app).unwrap();
    let asked = t.path().join("xprop.args");
    exe(
        &bin.join("xprop"),
        &format!(
            "echo \"$*\" > '{}'\necho 'GAMESCOPE_FOCUSED_APP_GFX = 480'\n",
            asked.display()
        ),
    );
    // A file of its own keys this test's queue.
    let key = t.path().join("mangoapp");
    fs::write(&key, "").unwrap();
    let key = std::ffi::CString::new(key.into_os_string().into_encoded_bytes()).unwrap();
    let queue = MessageQueue::of_file(&key, 65).unwrap();
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut probe = podstage()
        .arg("perf-probe")
        .current_dir(t.path())
        .env("HOME", t.path())
        .env("PATH", path_with(&bin))
        .env("PS_SHARE_DIR", t.path().join("share"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let file = app.join("perf.json");

    // Nothing draws: the file says so.
    let (text, idle) = perf_until(&file, |_| true);
    assert_eq!((idle.samples, idle.fps), (0, None), "{text}");
    assert!(!text.contains("fps"), "{text}");
    // 25 ms per frame, sent faster than that: the rate is the app's.
    let mut message = vec![0u8; 91];
    message[8..16].copy_from_slice(&25_000_000u64.to_ne_bytes());
    let sending = Arc::new(AtomicBool::new(true));
    let sender = {
        let sending = sending.clone();
        thread::spawn(move || {
            while sending.load(Ordering::SeqCst) {
                let _ = queue.put(&message);
                thread::sleep(Duration::from_millis(10));
            }
        })
    };
    let (text, perf) = perf_until(&file, |p| p.samples > 0);
    assert_eq!((perf.schema, perf.source.as_str()), (1, "ferriscope"));
    assert_eq!((perf.app_id, perf.fps), (480, Some(40.0)), "{text}");
    assert!(perf.ts >= started && perf.ts <= started + 30, "{text}");
    assert_eq!(text.matches('\n').count(), 1, "one line: {text:?}");
    assert!(text.ends_with("}\n"), "{text:?}");
    assert!(text.contains("\"fps\":40.0"), "one decimal: {text}");
    assert_eq!(
        lines(&asked),
        ["-root -notype GAMESCOPE_FOCUSED_APP_GFX"],
        "the app whose picture is shown"
    );
    sending.store(false, Ordering::SeqCst);
    sender.join().unwrap();
    perf_until(&file, |p| p.samples == 0);

    probe.kill().unwrap();
    probe.wait().unwrap();
}

/// The image's `mangoapp`: the probe with frame metrics on, else nothing.
#[test]
fn test_the_images_mangoapp_is_the_probe() {
    let _procs = super::procs_shared();
    covers!("F-MON-04");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../containers/session/mangoapp.sh");
    let t = tempfile::tempdir().unwrap();
    let (bin, calls) = (t.path().join("podstage"), t.path().join("calls"));
    exe(&bin, &format!("echo \"$*\" >> '{}'\n", calls.display()));
    let run = |metrics: Option<&str>| {
        let mut cmd = std::process::Command::new("sh");
        cmd.arg(&script)
            .env("PS_EXEC_BIN", &bin)
            .env_remove("PS_PERF_METRICS");
        if let Some(value) = metrics {
            cmd.env("PS_PERF_METRICS", value);
        }
        assert!(cmd.status().unwrap().success());
        lines(&calls)
    };
    assert_eq!(run(None), Vec::<String>::new());
    assert_eq!(run(Some("disabled")), Vec::<String>::new());
    assert_eq!(run(Some("enabled")), ["perf-probe"]);
}

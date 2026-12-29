//! What a session plants where the monitor reads: nothing but a regular
//! file below its own folders is read (F-MON-04, F-MON-05).

use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use podstage_core::config::Surface;
use podstage_core::monitor;
use podstage_core::session::state;
use podstage_core::sys::Clock;
use podstage_testkit::covers;

use super::scene::{NOW, STARTED, Scene, put_at, scene, scene_with, sid};

/// A clock at the time of a planted entry: a link and a fifo carry the
/// real time, which the age limit would refuse before any other guard.
struct At(SystemTime);

impl Clock for At {
    fn now(&self) -> SystemTime {
        self.0
    }

    fn monotonic(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, _: Duration) {}
}

fn perf_json() -> String {
    format!(
        r#"{{"schema":1,"source":"x","ts":{},"app_id":1,"samples":60,"fps":60.0}}"#,
        STARTED + 1
    )
}

/// A running session with an empty app folder in its share dir; returns
/// where its `perf.json` goes.
fn session() -> (Scene, PathBuf) {
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    let app = s.w.paths().share_dir(&sid("stream-a")).join("app");
    fs::create_dir_all(&app).unwrap();
    (s, app.join("perf.json"))
}

fn at_time_of(s: &mut Scene, path: &Path) -> SystemTime {
    let at = fs::symlink_metadata(path).unwrap().modified().unwrap();
    s.ctx.clock = Arc::new(At(at));
    at
}

/// A fifo at `path` with a writer that hands `bytes` to whoever reads it
/// as a plain file. The writer stays blocked when nobody does.
fn fed_fifo(path: &Path, bytes: Vec<u8>) {
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
    let path = path.to_path_buf();
    thread::spawn(move || {
        let _ = fs::write(path, bytes);
    });
}

#[test]
fn test_perf_link_is_not_followed() {
    covers!("F-MON-04");
    let (mut s, perf) = session();
    let outside = s.w.root().join("outside.json");
    fs::write(&outside, perf_json()).unwrap();
    symlink(&outside, &perf).unwrap();
    let at = at_time_of(&mut s, &perf);
    File::options()
        .write(true)
        .open(&outside)
        .unwrap()
        .set_modified(at)
        .unwrap();
    assert!(s.one("stream-a").perf.is_none());
}

#[test]
fn test_perf_fifo_is_not_read() {
    covers!("F-MON-04");
    let (mut s, perf) = session();
    fed_fifo(&perf, perf_json().into_bytes());
    at_time_of(&mut s, &perf);
    assert!(s.one("stream-a").perf.is_none());
}

#[test]
fn test_perf_over_the_limit_is_not_read() {
    covers!("F-MON-04");
    let (s, _) = session();
    // Valid JSON of the right shape, over 4 KiB.
    let big = perf_json().replace('}', &format!(r#","later":"{}"}}"#, "x".repeat(4096)));
    s.perf("stream-a", &big, 0);
    assert!(s.one("stream-a").perf.is_none());
}

#[test]
fn test_perf_share_folder_link_is_not_followed() {
    covers!("F-MON-04");
    let (s, perf) = session();
    let outside = s.w.root().join("outside");
    put_at(&outside.join("perf.json"), perf_json().as_bytes(), NOW);
    let share = perf.parent().unwrap();
    fs::remove_dir(share).unwrap();
    symlink(&outside, share).unwrap();
    assert!(s.one("stream-a").perf.is_none());
}

#[test]
fn test_thumb_fifo_is_not_read() {
    covers!("F-MON-05");
    // A fifo carries the real time, and a write moves it: a kept frame of
    // a session started long ago leaves the open as the only guard.
    let s = scene_with("\n[host]\npreview_keep_last = true\n");
    s.running("stream-a", Surface::Podstage, 1);
    let a = sid("stream-a");
    let mut record = state::load(&s.ctx, &a).unwrap().unwrap();
    record.started = 1;
    state::save(&s.ctx, &a, &record).unwrap();
    let thumb = s.home("stream-a").join(".cache/podstage/thumb.png");
    fs::create_dir_all(thumb.parent().unwrap()).unwrap();
    fed_fifo(&thumb, b"png".to_vec());
    assert_eq!(monitor::preview(&s.ctx, &a), None);
}

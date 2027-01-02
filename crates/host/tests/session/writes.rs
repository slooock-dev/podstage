//! `stream.json` has two writers, a change of the state (a `prepare`, a
//! `cancel`, the tick's own judgement) and the tick's refresh of the files.
//! Each takes its look at the state and writes it in one hold, so the file
//! never goes back to an older state: a stale `idle` after a `starting`
//! would have a reader launch into a session a ticket or launch holds, and
//! be refused `in_use`.

use super::*;

use std::os::unix::fs::{MetadataExt, symlink};
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn no_state_is_written_while_the_tick_holds_its_look_at_the_state() {
    covers!("F-HST-08", "F-HST-11");
    let (entered, tick_holds) = mpsc::channel();
    let (wrote, written) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let armed = Arc::new(AtomicBool::new(false));
    let arm = armed.clone();
    let probe: Probe = Arc::new(move |point| match point {
        // The first refresh of an idle session once armed stops between its
        // look at the state and its write.
        Point::Refresh(state)
            if state.state == StreamPhase::Idle && armed.swap(false, Ordering::SeqCst) =>
        {
            let _ = entered.send(());
            let held = released.lock().unwrap_or_else(|e| e.into_inner());
            let _ = held.recv_timeout(WAIT);
        }
        Point::Written(state) => {
            let _ = wrote.send(state.state.clone());
        }
        Point::Refresh(_) | Point::Waits | Point::Cancelling => {}
    });
    let h = Harness::start_probed(60, probe);
    // Armed after the greeting: the refresh before the accept loop would
    // hold the greeting up.
    let mut c = h.greeted();
    arm.store(true, Ordering::SeqCst);
    tick_holds
        .recv_timeout(WAIT)
        .expect("the tick refreshes idle");
    // A launch while the tick holds its look: its `starting` waits for the
    // tick's write. Written in between, the tick's stale idle would land
    // last.
    c.send(&prepare_line(2, "steamdeck", None));
    let early = written.recv_timeout(Duration::from_secs(1)).ok();
    release.send(()).expect("the tick waits");
    assert!(
        early.is_none(),
        "{early:?} was written while the tick held its look at idle"
    );
    let answer = c.line().expect("an answer");
    assert_eq!(answer["ok"], true, "{answer}");
    let next = written.recv_timeout(WAIT).expect("starting written");
    assert!(next == StreamPhase::Starting, "{next:?}");
    assert_eq!(
        h.until_phase("starting").device.as_deref(),
        Some("steamdeck")
    );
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

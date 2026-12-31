//! The switch `[web] access_requests`, changed through the settings: a
//! request filed before a switch-off is never allowed, also when a deny
//! failed and the switch goes back on; a switch-on that cannot deny
//! writes nothing; the request list per caller while off. The busy store
//! lock waits `lock_wait` (100 ms here), not 5 s. Two tests sleep up to
//! 300 ms so a thread reaches a lock.

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::auth::lock_wait;
use podstage_core::auth::requests::{self, AccessState};
use podstage_core::auth::rights::Grant;
use podstage_core::fsx;
use podstage_core::locks;
use podstage_core::ops::devices::{self as ops, Ask};
use podstage_core::ops::settings;
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::DeviceRight;
use podstage_testkit::covers;

use crate::auth_support::{
    A, B, World, ask, capture_logs, log_lines, poll, refused, switch, switch_patch, token,
};

const SHORT: Duration = Duration::from_millis(100);

/// Runs `f` while another holder keeps the store lock, this thread's
/// wait for it cut to [`SHORT`].
fn while_busy<T>(w: &World, f: impl FnOnce() -> T) -> T {
    let held = locks::file_lock(&w.file("auth.lock"), Duration::ZERO).unwrap();
    lock_wait::set(Some(SHORT));
    let out = f();
    lock_wait::set(None);
    drop(held);
    out
}

fn config(w: &World) -> Vec<u8> {
    fs::read(w.ctx.paths.config_file()).unwrap()
}

/// A folder made read-only (0500) until dropped, also on unwind: a
/// folder left so cannot be removed with the temp dir.
struct ReadOnly(PathBuf);

impl ReadOnly {
    fn new(dir: PathBuf) -> ReadOnly {
        fs::set_permissions(&dir, Permissions::from_mode(0o500)).unwrap();
        ReadOnly(dir)
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, Permissions::from_mode(0o700));
    }
}

/// Returns once another holder has the lock `path`.
fn wait_until_held(path: &Path) {
    let deadline = podstage_testkit::wait::deadline();
    while let Ok(probe) = locks::file_lock(path, Duration::ZERO) {
        drop(probe);
        assert!(Instant::now() < deadline, "nobody took {}", path.display());
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn test_requests_switched_off() {
    covers!("F-AUT-04");
    let w = World::new();
    let early = ask(&w, "tablet", A);
    requests::allow(&w.ctx, &early.id, Grant::of(DeviceRight::Play)).unwrap();
    let waiting = ask(&w, "steamdeck", B);

    // Switched off through the settings: final for what waits.
    switch(&w, false);
    assert_eq!(refused(&w, "tablet", "192.0.2.62"), Code::RequestsOff);
    let e = ops::allow(&w.ctx, Caller::Local, &waiting.id, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::RequestsOff);
    assert!(requests::pending(&w.ctx).is_empty());
    let listed = ops::requests(&w.ctx, Caller::Local).unwrap();
    assert!(!listed.enabled);
    assert!(listed.requests.is_empty());
    // The poll still works: the host said yes before the switch.
    token(poll(&w, &early));
    // Deny is not switched off.
    let e = ops::deny(&w.ctx, Caller::Local, "ffffffff").unwrap_err();
    assert_eq!(e.code, Code::NotFound);

    // Back on within the request's lifetime: it is not offered again and
    // holds no slot; its device learns the deny at its next poll.
    switch(&w, true);
    assert!(ops::requests(&w.ctx, Caller::Local).unwrap().enabled);
    assert!(requests::pending(&w.ctx).is_empty());
    let e = ops::allow(&w.ctx, Caller::Local, &waiting.id, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    let next = ask(&w, "tablet", "192.0.2.62");
    assert!(matches!(poll(&w, &waiting), AccessState::Denied));

    // A change that leaves the switch on denies nothing.
    switch(&w, true);
    assert!(matches!(poll(&w, &next), AccessState::Pending));
}

#[test]
fn test_a_failed_deny_at_the_switch_off_is_caught_by_the_switch_on() {
    covers!("F-AUT-04");
    capture_logs();
    let w = World::new();

    // The deny cannot save: its folder is read-only (the suite runs
    // unprivileged). The config goes off all the same.
    let first = ask(&w, "steamdeck", A);
    {
        let _read_only = ReadOnly::new(w.web());
        switch(&w, false);
    }
    let logged = |text: &str| log_lines().iter().any(|l| l.contains(text));
    assert!(logged("the pending ones not denied"));
    assert_eq!(requests::pending(&w.ctx).len(), 1, "the deny did not fail");
    let e = ops::allow(&w.ctx, Caller::Local, &first.id, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::RequestsOff);
    // The switch-on denies it before the switch is on.
    switch(&w, true);
    assert!(
        ops::requests(&w.ctx, Caller::Local)
            .unwrap()
            .requests
            .is_empty()
    );
    let e = ops::allow(&w.ctx, Caller::Local, &first.id, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert!(matches!(poll(&w, &first), AccessState::Denied));

    // The store lock is busy at the switch-off: the config goes off
    // without it, and the switch-on catches the request the same way.
    let second = ask(&w, "steamdeck", B);
    while_busy(&w, || switch(&w, false));
    assert!(logged("switched off without the auth store lock"));
    assert_eq!(requests::pending(&w.ctx).len(), 1);
    switch(&w, true);
    assert!(requests::pending(&w.ctx).is_empty());
    let e = ops::allow(&w.ctx, Caller::Local, &second.id, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}

#[test]
fn test_a_switch_on_that_cannot_deny_writes_nothing() {
    covers!("F-AUT-04");
    let w = World::new();
    let waiting = ask(&w, "steamdeck", B);
    // Off without the deny: what a failed deny leaves.
    w.set_access_requests(false);
    let before = config(&w);

    // Another holder keeps the store lock past the wait.
    let on = || settings::patch(&w.ctx, Caller::Local, switch_patch(true));
    let e = while_busy(&w, on).unwrap_err();
    assert_eq!(e.code, Code::Busy);
    assert_eq!(config(&w), before);
    // The deny's save fails at its first write step.
    fsx::failpoint::arm(1);
    let e = on().unwrap_err();
    fsx::failpoint::disarm();
    assert_eq!(e.code, Code::Internal);
    assert_eq!(config(&w), before);
    assert_eq!(requests::pending(&w.ctx).len(), 1);

    // A switch-on whose other keys are refused writes nothing; the
    // request it denied first stays denied, a leftover of the switch-off.
    let mut patch = switch_patch(true);
    patch.host.max_sessions = Some(0);
    let e = settings::patch(&w.ctx, Caller::Local, patch).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert_eq!(config(&w), before);
    assert!(requests::pending(&w.ctx).is_empty());
    assert!(matches!(poll(&w, &waiting), AccessState::Denied));
}

#[test]
fn test_a_switch_on_across_a_switch_off_without_the_store_lock_is_refused() {
    covers!("F-AUT-04");
    let w = World::new();
    w.set_access_requests(false);
    let off = config(&w);
    w.set_access_requests(true);
    let waiting = ask(&w, "steamdeck", B);

    // The patch to on holds the store lock and has read "on" (its read
    // follows the lock at once), then waits for the config lock held
    // here. Meanwhile a switch-off without the store lock writes "off".
    let config_lock = w.ctx.paths.config_dir.join("podstage.toml.lock");
    let held = locks::file_lock(&config_lock, Duration::ZERO).unwrap();
    thread::scope(|s| {
        let on = s.spawn(|| settings::patch(&w.ctx, Caller::Local, switch_patch(true)));
        wait_until_held(&w.file("auth.lock"));
        thread::sleep(Duration::from_millis(200));
        fs::write(w.ctx.paths.config_file(), &off).unwrap();
        drop(held);
        let e = on.join().unwrap().unwrap_err();
        assert_eq!(e.code, Code::Busy);
    });
    assert_eq!(config(&w), off);
    assert_eq!(requests::pending(&w.ctx).len(), 1);
    let e = ops::allow(&w.ctx, Caller::Local, &waiting.id, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::RequestsOff);
}

#[test]
fn test_the_deny_of_a_switch_on_fails_on_a_store_it_cannot_read() {
    covers!("F-AUT-04");
    let w = World::new();
    let waiting = ask(&w, "steamdeck", B);
    w.set_access_requests(false);
    let before = config(&w);

    // A folder where `requests.json` belongs cannot be read, for any uid:
    // the switch-on is refused and writes nothing.
    let file = w.file("requests.json");
    let stored = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let e = settings::patch(&w.ctx, Caller::Local, switch_patch(true)).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    assert_eq!(config(&w), before);
    fs::remove_dir(&file).unwrap();
    fs::write(&file, &stored).unwrap();
    assert_eq!(requests::pending(&w.ctx).len(), 1);

    // A file that does not read as a store, here one of another schema
    // with the request inside, is replaced by an empty store: nothing of
    // it can return.
    let mut other = w.json("requests.json");
    other["schema"] = 2.into();
    w.put("requests.json", &other.to_string());
    switch(&w, true);
    assert_eq!(
        w.json("requests.json"),
        serde_json::json!({"schema": 1, "requests": [], "last": {}})
    );
    assert!(matches!(poll(&w, &waiting), AccessState::Unknown));
}

#[test]
fn test_off_while_off_denies_again() {
    covers!("F-AUT-04");
    let w = World::new();
    let waiting = ask(&w, "steamdeck", B);
    w.set_access_requests(false);
    let before = config(&w);
    switch(&w, false);
    assert_eq!(config(&w), before);
    assert!(requests::pending(&w.ctx).is_empty());
    assert!(matches!(poll(&w, &waiting), AccessState::Denied));
}

#[test]
fn test_an_allow_that_waited_through_a_switch_off_is_refused() {
    covers!("F-AUT-04");
    let w = World::new();
    let waiting = ask(&w, "steamdeck", B);
    let held = locks::file_lock(&w.file("auth.lock"), Duration::ZERO).unwrap();
    thread::scope(|s| {
        let allow = s.spawn(|| ops::allow(&w.ctx, Caller::Local, &waiting.id, Ask::default()));
        thread::sleep(Duration::from_millis(300));
        // What a switch-off writes under the store lock it holds.
        w.set_access_requests(false);
        drop(held);
        let e = allow.join().unwrap().unwrap_err();
        assert_eq!(e.code, Code::RequestsOff);
    });
    assert!(matches!(poll(&w, &waiting), AccessState::Pending));
}

#[test]
fn test_requests_listed_while_switched_off() {
    covers!("F-AUT-04");
    let w = World::new();
    let waiting = ask(&w, "steamdeck", B);
    // Off without the deny, as a hand-edited config or a failed deny
    // leaves it.
    w.set_access_requests(false);

    let local = ops::requests(&w.ctx, Caller::Local).unwrap();
    assert!(!local.enabled);
    assert_eq!(local.requests.len(), 1);
    assert_eq!(local.requests[0].id, waiting.id);
    let device = podstage_testkit::device();
    let listed = ops::requests(&w.ctx, device).unwrap();
    assert!(!listed.enabled);
    assert!(listed.requests.is_empty());
}

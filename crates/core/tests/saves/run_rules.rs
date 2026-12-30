//! Rules of one run: what it reads under the lock, what one unreadable
//! pair stops, the bounds of what it writes, and what it says while it
//! waits.

use std::fs::{self, File};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use podstage_core::run::Ctx;
use podstage_core::saves::engine::{self, Ending, Step};
use podstage_core::sys::Clock;
use podstage_proto::Code;
use podstage_proto::session_files::limits;
use podstage_testkit::{Facet, covers, fake_pid};

use super::bench::{Bench, GAME, RUNNER, files, kind, put, said, synced, tree};

/// Gives a folder its mode back, so the temp dir can be removed.
struct Unlock(PathBuf);

impl Drop for Unlock {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// A clock whose first wait runs `on_wait`: a test changes the vault while
/// a run waits for its lock.
struct WaitClock {
    inner: Arc<dyn Clock>,
    on_wait: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Clock for WaitClock {
    fn now(&self) -> SystemTime {
        self.inner.now()
    }
    fn monotonic(&self) -> Instant {
        self.inner.monotonic()
    }
    fn sleep(&self, d: Duration) {
        if let Some(f) = self.on_wait.lock().unwrap().take() {
            f();
        }
        self.inner.sleep(d);
    }
}

#[test]
fn test_restore_reads_the_snapshot_under_the_lock() {
    covers!("R-SAV-10");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    put(&b.host(0), "a.sav", "2");
    b.pre(); // a sync snapshot of the sandbox
    b.runner_gone();
    let name = b.snapshots().pop().unwrap();
    // Another run holds the vault; while restore waits, it prunes the
    // snapshot and lets go.
    let holder = File::open(b.vault_dir().join("lock")).unwrap();
    holder.lock().unwrap();
    let gone = b.vault_dir().join("snapshots").join(&name);
    let ctx = Ctx {
        clock: Arc::new(WaitClock {
            inner: b.clock.clone(),
            on_wait: Mutex::new(Some(Box::new(move || {
                fs::remove_dir_all(&gone).unwrap();
                drop(holder);
            }))),
        }),
        ..b.ctx.clone()
    };
    let before = files(&b.sandbox(0));
    let e = engine::restore(&ctx, &b.vault(), &name).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert_eq!(e.detail, format!("no such snapshot: {name}"));
    assert_eq!(files(&b.sandbox(0)), before);
}

#[test]
fn test_restore_reports_a_snapshot_it_cannot_open() {
    covers!("R-SAV-10");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    put(&b.host(0), "a.sav", "2");
    b.pre(); // a sync snapshot of the sandbox
    b.runner_gone();
    let name = b.snapshots().pop().unwrap();
    let dir = b.vault_dir().join("snapshots").join(&name);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    let _unlock = Unlock(dir.clone());
    if fs::read_dir(&dir).is_ok() {
        return; // root: the mode locks nobody out, the case cannot be built
    }
    let before = files(&b.sandbox(0));
    let e = b.restore(&name).unwrap_err();
    assert_ne!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.ends_with("Permission denied (os error 13)"), "{e}");
    assert_eq!(files(&b.sandbox(0)), before);
}

#[test]
fn test_a_side_root_that_cannot_be_opened_leaves_its_pair_out() {
    covers!("R-SAV-33");
    // Pair 0: a sandbox root without permission; pair 2: a sandbox root
    // that is a link to nothing. Read as missing, pre would make them.
    let b = Bench::new(3);
    for i in 0..3 {
        put(&b.host(i), "a.sav", &format!("{i}"));
    }
    let locked = b.sandbox(0);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let _unlock = Unlock(locked.clone());
    if fs::read_dir(&locked).is_ok() {
        return; // root: the mode locks nobody out, the case cannot be built
    }
    fs::remove_dir(b.sandbox(2)).unwrap();
    symlink(b.root.join("nowhere"), b.sandbox(2)).unwrap();
    let out = b.pre();
    assert_eq!(out.left_out, [0, 2]);
    assert_eq!(
        said(&out),
        [
            format!(
                "pair 0: left out, cannot open {}: Permission denied (os error 13)",
                b.sandbox(0).display()
            ),
            "pair 1: first sync, host -> sandbox".to_owned(),
            format!(
                "pair 2: left out, cannot open {}: a symlink to nothing",
                b.sandbox(2).display()
            ),
        ]
    );
    assert_eq!(files(&b.sandbox(1)).unwrap(), tree(&[("a.sav", "1")]));
    assert_eq!(kind(&b.sandbox(2)), "link");
    assert_eq!(kind(&b.root.join("nowhere")), "absent");
    let out = b.post(Ending::Returned);
    assert_eq!(out.left_out, [0, 2]);
    assert!(b.state().running.is_none());
}

#[test]
fn test_an_unreadable_pair_is_left_out_and_the_others_sync() {
    covers!("R-SAV-33");
    let b = Bench::new(3);
    for i in 0..3 {
        put(&b.host(i), "a.sav", &format!("{i}"));
    }
    put(&b.sandbox(1), "locked/b.sav", "only copy");
    let locked = b.sandbox(1).join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let _unlock = Unlock(locked.clone());
    if fs::read_dir(&locked).is_ok() {
        return; // root: the mode locks nobody out, the case cannot be built
    }
    let out = b.pre();
    assert_eq!(out.left_out, [1]);
    let lines = said(&out);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0], "pair 0: first sync, host -> sandbox");
    let sandbox = b.sandbox(1);
    assert_eq!(
        lines[1],
        format!(
            "pair 1: left out, cannot read {}: Permission denied (os error 13)",
            sandbox.display()
        )
    );
    assert_eq!(lines[2], "pair 2: first sync, host -> sandbox");
    assert_eq!(files(&b.sandbox(2)).unwrap(), tree(&[("a.sav", "2")]));
    assert_eq!(files(&b.host(1)).unwrap(), tree(&[("a.sav", "1")]));
    let state = b.state();
    assert!(state.pairs["1"].manifest.is_none());
    assert_eq!(b.status(2).as_deref(), Some("synced"));
    assert_eq!(state.running.unwrap().pid, RUNNER);
    // post leaves it out the same way and removes the marker.
    put(&b.sandbox(0), "a.sav", "changed");
    let out = b.post(Ending::Returned);
    assert_eq!(out.left_out, [1]);
    assert_eq!(said(&out)[0], "pair 0: sandbox -> host");
    assert!(b.state().running.is_none());
}

#[test]
fn test_a_state_past_its_bounds_is_never_written() {
    covers!("R-SAV-32");
    // The writer checks what the reader would refuse.
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    let before = b.vault_bytes();
    let mut state = b.state();
    let entry = state.pairs.get_mut("0").unwrap();
    let manifest = entry.manifest.as_mut().unwrap();
    for i in 0..limits::PAIR_STATE_MANIFEST_ITEMS {
        manifest.insert(format!("f{i}"), (0, 0, String::new()));
    }
    let vault = b.vault();
    let guard = vault.lock(&b.ctx).unwrap();
    let e = guard.write_state(&state).unwrap_err();
    assert_eq!(e.code, Code::SaveRefused, "{e}");
    drop(guard);
    assert_eq!(b.vault_bytes(), before);

    // A run that would add a pair past the bound refuses before it writes.
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    let removed: serde_json::Map<String, serde_json::Value> = (0
        ..limits::VAULT_STATE_FILE_PAIRS_ITEMS)
        .map(|i| {
            (
                format!("{}", 2000 + i),
                serde_json::json!({"status": "synced"}),
            )
        })
        .collect();
    fs::write(
        b.vault_dir().join("state.json"),
        serde_json::to_vec(&serde_json::json!({ "pairs": removed })).unwrap(),
    )
    .unwrap();
    let before = b.vault_bytes();
    let e = b.try_pre().unwrap_err();
    assert_eq!(e.code, Code::SaveRefused, "{e}");
    assert_eq!(b.vault_bytes(), before);
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[]));
}

#[test]
fn test_post_names_a_process_it_cannot_read() {
    covers!("R-SAV-13");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    // Below the runner: in the game's tree, so it may hold the game.
    b.procs
        .add_child(fake_pid(700), RUNNER, "game")
        .unreadable(Facet::Environ);
    let out = b.post(Ending::Returned);
    assert_eq!(out.step, Step::Running);
    assert_eq!(
        said(&out),
        [format!(
            "game '{GAME}' may still run: cannot read process {}, synced when it ends",
            fake_pid(700)
        )]
    );
    let log = fs::read_to_string(b.vault_dir().join("log.txt")).unwrap();
    assert!(
        log.ends_with(&format!(
            "cannot read process {}, synced when it ends\n",
            fake_pid(700)
        )),
        "{log}"
    );
}

#[test]
fn test_last_sync_stays_while_no_host_side_is_there() {
    covers!("R-SAV-01");
    let b = Bench::new(2);
    for i in 0..2 {
        fs::remove_dir(b.host(i)).unwrap();
    }
    b.pre();
    assert_eq!(b.state().last_sync, None, "never synced");
    b.post(Ending::Returned);
    assert_eq!(b.state().last_sync, None);
    // One pair reached is a sync.
    fs::create_dir_all(b.host(0)).unwrap();
    put(&b.host(0), "a.sav", "1");
    b.pre();
    let first = b.state().last_sync.unwrap();
    // Gone again: the stamp stays, in pre and in post.
    b.clock.advance(Duration::from_secs(60));
    fs::remove_dir_all(b.host(0)).unwrap();
    b.post(Ending::Returned);
    assert_eq!(b.state().last_sync, Some(first));
    b.pre();
    assert_eq!(b.state().last_sync, Some(first));
}

#[test]
fn test_last_sync_stays_while_every_pair_is_left_out() {
    covers!("R-SAV-01", "R-SAV-33");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    let first = b.state().last_sync.unwrap();
    b.clock.advance(Duration::from_secs(60));
    fs::remove_dir_all(b.host(0)).unwrap();
    symlink(b.root.join("nowhere"), b.host(0)).unwrap();
    let out = b.pre();
    assert_eq!(out.left_out, [0]);
    assert_eq!(b.state().last_sync, Some(first));
}

#[test]
fn test_last_sync_stays_when_the_post_finds_no_sandbox_side() {
    covers!("R-SAV-03");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    let first = b.state().last_sync;
    b.clock.advance(Duration::from_secs(60));
    fs::remove_dir_all(b.sandbox(0)).unwrap();
    b.post(Ending::Returned);
    assert_eq!(b.state().last_sync, first);
}

#[test]
fn test_last_sync_stays_while_every_pair_is_in_conflict() {
    covers!("R-SAV-04");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    put(&b.host(0), "a.sav", "host");
    put(&b.sandbox(0), "a.sav", "sandbox");
    b.pre();
    assert_eq!(b.status(0).as_deref(), Some("conflict"));
    let first = b.state().last_sync;
    b.clock.advance(Duration::from_secs(60));
    b.pre();
    assert_eq!(b.state().last_sync, first);
    b.post(Ending::Returned);
    assert_eq!(b.state().last_sync, first);
}

#[test]
fn test_a_restore_moves_last_sync_only_with_the_host_side_there() {
    covers!("R-SAV-10");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    put(&b.host(0), "a.sav", "2");
    b.pre(); // a sync snapshot of the sandbox
    b.runner_gone();
    let name = b.snapshots().pop().unwrap();
    let first = b.state().last_sync.unwrap();
    b.clock.advance(Duration::from_secs(60));
    let away = b.root.join("away");
    fs::rename(b.host(0), &away).unwrap();
    b.restore(&name).unwrap();
    assert_eq!(b.state().last_sync, Some(first));
    fs::rename(&away, b.host(0)).unwrap();
    b.restore(&name).unwrap();
    assert!(b.state().last_sync.unwrap() > first);
}

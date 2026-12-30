//! Rules of the vault itself: retention, identity rebase, the lock, and a
//! state that cannot be read.

use std::fs::{self, File};
use std::path::PathBuf;
use std::time::Duration;

use podstage_core::saves::engine::{self, Ending};
use podstage_core::saves::vault::Vault;
use podstage_core::sys::Clock;
use podstage_proto::Code;
use podstage_testkit::covers;

use super::bench::{Bench, files, put, said, tree};

#[test]
fn test_retention_keeps_conflict_and_moved_in_snapshots() {
    covers!("R-SAV-09", "T-SAV-18");
    let b = Bench::new(2);
    put(&b.host(0), "a.sav", "0");
    put(&b.host(1), "b.sav", "0");
    b.pre();
    b.post(Ending::Returned);
    // Moved in from another vault, older than everything: kept, not counted.
    let snaps = b.vault_dir().join("snapshots");
    let moved_in = "20000101T000000Z-host-from-stream-b-sync";
    put(&snaps.join(moved_in).join("0"), "a.sav", "b");
    // Entries podstage did not name are left alone and not counted.
    let foreign = [
        "notes",
        "20000101T000001Z-host-sync",
        "20000101T000002Z-elsewhere-sync",
    ];
    put(&snaps.join(foreign[0]), "readme.txt", "kept");
    put(&snaps, foreign[1], "a file, not a snapshot");
    put(&snaps.join(foreign[2]), "x", "kept");
    // Pair 0 conflicts; its snapshots are held while pair 1 syncs on.
    put(&b.host(0), "a.sav", "h");
    put(&b.sandbox(0), "a.sav", "s");
    b.pre();
    let c = b.state().pairs["0"].conflict.clone().unwrap();
    let held = [
        c.host_snapshot.flatten().unwrap(),
        c.sandbox_snapshot.flatten().unwrap(),
    ];
    for i in 1..=14 {
        put(&b.host(1), "b.sav", &format!("{i}"));
        b.clock.advance(Duration::from_secs(10));
        b.pre();
        b.post(Ending::Returned);
    }
    let all = b.snapshots();
    let free: Vec<&String> = all
        .iter()
        .filter(|n| n.starts_with("2027") && !held.contains(n))
        .collect();
    assert_eq!(free.len(), 10, "{all:?}");
    assert_eq!(
        free[0], "20270115T080050Z-sandbox-sync",
        "the newest are kept: {all:?}"
    );
    for kept in held
        .iter()
        .map(String::as_str)
        .chain([moved_in])
        .chain(foreign)
    {
        assert!(all.iter().any(|n| n == kept), "{kept} is gone: {all:?}");
    }
    // Resolved, the conflict holds them no longer: they count again.
    b.runner_gone();
    engine::resolve(&b.ctx, &b.vault(), podstage_proto::api::Side::Host).unwrap();
    let all = b.snapshots();
    assert_eq!(
        all.iter().filter(|n| n.starts_with("2027")).count(),
        10,
        "{all:?}"
    );
    assert!(all.iter().any(|n| n == moved_in));
}

#[test]
fn test_rebase_only_on_an_exact_root() {
    covers!("R-SAV-08");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    b.post(Ending::Returned);
    put(&b.host(0), "a.sav", "2");
    b.pre(); // a sandbox snapshot with an identity
    let old = b.root.join("sandbox");
    let new = b.root.join("moved");
    let near = b.root.join("sandbox/saves");
    let ident = |p: &str| b.root.join(p).to_string_lossy().into_owned();
    assert!(engine::names_root_read(&b.vault_dir(), &ident("sandbox/saves-0")).unwrap());
    assert!(!engine::names_root_read(&b.vault_dir(), &ident("sandbox/saves")).unwrap());
    // `.../saves` is no root of `.../saves-0`: nothing moves.
    engine::rebase(&b.ctx, &b.vault_dir(), &[(near, new.clone())]).unwrap();
    assert_eq!(
        b.state().pairs["0"].identity,
        Some(podstage_proto::session_files::Loose::Typed([
            ident("real/saves-0"),
            ident("sandbox/saves-0")
        ]))
    );
    // `/` and an empty root name no folder: nothing moves.
    let identity = || b.state().pairs["0"].identity.clone();
    let before = identity();
    engine::rebase(&b.ctx, &b.vault_dir(), &[(PathBuf::from("/"), new.clone())]).unwrap();
    engine::rebase(&b.ctx, &b.vault_dir(), &[(old.clone(), PathBuf::new())]).unwrap();
    assert_eq!(identity(), before);
    // The root itself moves, in the state and in every snapshot.
    engine::rebase(&b.ctx, &b.vault_dir(), &[(old, new)]).unwrap();
    assert!(engine::names_root_read(&b.vault_dir(), &ident("moved")).unwrap());
    assert!(!engine::names_root_read(&b.vault_dir(), &ident("sandbox/saves-0")).unwrap());
    let snap = b.snapshots().pop().unwrap();
    let text =
        fs::read_to_string(b.vault_dir().join("snapshots").join(snap).join("0.json")).unwrap();
    assert_eq!(
        text,
        format!(
            r#"{{"identity": ["{}", "{}"]}}"#,
            ident("real/saves-0"),
            ident("moved/saves-0")
        )
    );
    // No vault: nothing, and nothing made.
    let none = b.root.join("data/saves/stream-b/example-game");
    engine::rebase(&b.ctx, &none, &[(PathBuf::from("/a"), PathBuf::from("/b"))]).unwrap();
    assert!(!none.exists());
    assert!(!engine::names_root_read(&none, "/a").unwrap());
}

#[test]
fn test_busy_vault_changes_nothing() {
    covers!("R-SAV-10");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    let lock = File::open(b.vault_dir().join("lock")).unwrap();
    lock.lock().unwrap();
    let before = b.vault_bytes();
    let start = b.clock.monotonic();
    let e = b.try_pre().unwrap_err();
    assert_eq!(e.code, Code::LockBusy);
    assert_eq!(b.clock.monotonic() - start, Duration::from_secs(60));
    assert_eq!(b.vault_bytes(), before);
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[]));
    drop(lock);
    // A missing lock refuses in a session; a host taker makes it.
    fs::remove_file(b.vault_dir().join("lock")).unwrap();
    assert_eq!(b.try_pre().unwrap_err().code, Code::SaveRefused);
    let vault = Vault::open(&b.vault_dir()).unwrap();
    drop(vault.lock_creating(&b.ctx).unwrap());
    assert!(b.vault_dir().join("lock").is_file());
    assert_eq!(said(&b.pre()), ["pair 0: first sync, host -> sandbox"]);
}

#[test]
fn test_unreadable_state_is_never_rewritten() {
    covers!("R-SAV-01");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    for broken in [
        "",
        "{\"pairs\": ",
        "[]",
        "{\"pairs\": {\"0\": {\"manifest\": 5}}}",
    ] {
        fs::write(b.vault_dir().join("state.json"), broken).unwrap();
        for e in [
            b.try_pre().unwrap_err(),
            b.try_post(Ending::Returned).unwrap_err(),
            b.resolve(podstage_proto::api::Side::Host).unwrap_err(),
        ] {
            assert_eq!(e.code, Code::StoreInvalid, "{broken}: {e}");
            assert!(e.detail.contains("state.json"), "{e}");
        }
        assert_eq!(
            fs::read_to_string(b.vault_dir().join("state.json")).unwrap(),
            broken
        );
        assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[]));
    }
}

//! The save engine: the recordings of 0.10, the pre and post tables line
//! by line, and the rules that are silent when broken (inventory R-SAV-01
//! to R-SAV-16, T-SAV).

#[path = "saves/bench.rs"]
pub(crate) mod bench;
#[path = "saves/golden.rs"]
pub(crate) mod golden;
#[path = "saves/hold_rules.rs"]
mod hold_rules;
#[path = "saves/interim_cuts.rs"]
mod interim_cuts;
#[path = "saves/interim_rules.rs"]
mod interim_rules;
#[path = "saves/link_rules.rs"]
mod link_rules;
#[path = "saves/liveness_rules.rs"]
mod liveness_rules;
#[path = "saves/name_table.rs"]
mod name_table;
#[path = "saves/outside_rules.rs"]
mod outside_rules;
#[path = "saves/run_rules.rs"]
mod run_rules;
#[path = "saves/vault_rules.rs"]
mod vault_rules;

use std::fs;

use bench::{Bench, files, put, said, synced, touch, tree};
use podstage_core::saves::engine::{Ending, Step};
use podstage_proto::Code;
use podstage_proto::api::Side;
use podstage_testkit::covers;

/// Cases whose calls include a service call (`status`, `request`,
/// `reconcile`); `save_host` replays them whole.
const NOT_REPLAYED: [&str; 11] = [
    "lock-free-reconcile",
    "lock-held",
    "lock-held-reconcile",
    "pre-both-differ",
    "pre-first-conflict",
    "rebase-no-vault",
    "removed-pair",
    "request-and-status",
    "resolve-keep-host",
    "resolve-keep-sandbox",
    "retention",
];

/// The recordings the port answers differently: a name that is not a
/// regular file or a folder on either side is outside the sync and the
/// stored agreed state. In `behind-symlink` the host's `d/x.dat` lies below
/// the sandbox's link `d`: the recording pushed it (snapshot, a line for
/// the file not written, the sandbox's `save.dat` rewritten with the
/// host's mtime, `d/x.dat` in the state); the port finds nothing changed.
/// `symlinks-skipped` answers as recorded: its links name no agreed file.
/// `pre-host-unavailable` records no `last_sync`: nothing was synced.
const DEVIATIONS: [golden::Deviation; 3] = [
    golden::Deviation {
        case: "behind-symlink",
        outside: &["d"],
        returned: &[(
            0,
            &[
                "2001-02-03T04:05:06Z pre pair 0: skipped symlink or special file d",
                "2001-02-03T04:05:06Z pre pair 0: unchanged",
            ],
        )],
        absent: &[
            "/fix/data/saves/stream-a/example-game/snapshots",
            "/fix/data/saves/stream-a/example-game/snapshots/20010203T040506Z-sandbox-sync",
            "/fix/data/saves/stream-a/example-game/snapshots/20010203T040506Z-sandbox-sync/0",
            "/fix/data/saves/stream-a/example-game/snapshots/20010203T040506Z-sandbox-sync/0.json",
            "/fix/data/saves/stream-a/example-game/snapshots/20010203T040506Z-sandbox-sync/0/d",
            "/fix/data/saves/stream-a/example-game/snapshots/20010203T040506Z-sandbox-sync/0/save.dat",
        ],
        as_input: &["/fix/sandbox/saves-0/save.dat"],
        never_synced: false,
    },
    golden::Deviation {
        case: "symlinks-skipped",
        outside: &["link.dat", "linked"],
        returned: &[],
        absent: &[],
        as_input: &[],
        never_synced: false,
    },
    golden::Deviation {
        case: "pre-host-unavailable",
        outside: &[],
        returned: &[],
        absent: &[],
        as_input: &[],
        never_synced: true,
    },
];

fn deviation(name: &str) -> Option<&'static golden::Deviation> {
    DEVIATIONS.iter().find(|d| d.case == name)
}

#[test]
fn test_all_40_scenarios_match_the_recordings() {
    covers!(
        "R-SAV-01", "R-SAV-02", "R-SAV-03", "R-SAV-04", "R-SAV-05", "R-SAV-06", "R-SAV-07",
        "R-SAV-08", "R-SAV-09", "R-SAV-10", "R-SAV-13", "T-SAV-06", "T-SAV-16"
    );
    let mut replayed = Vec::new();
    let mut skipped = Vec::new();
    let mut failed = Vec::new();
    for case in golden::cases() {
        let name = case.file_name().unwrap().to_string_lossy().into_owned();
        let calls = golden::calls(&case);
        if calls
            .iter()
            .any(|c| ["status", "request", "reconcile"].contains(&c.as_str()))
        {
            skipped.push(name);
            continue;
        }
        let diffs = golden::replay(&case, &[], None, deviation(&name));
        if !diffs.is_empty() {
            failed.push(format!("== {name}\n{}", diffs.join("\n")));
        }
        replayed.push(name);
    }
    assert_eq!(skipped, NOT_REPLAYED);
    assert_eq!(replayed.len(), 40);
    for d in &DEVIATIONS {
        assert!(
            replayed.contains(&d.case.to_owned()),
            "{} is replayed",
            d.case
        );
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The cases that add only a read-only `status` call: the engine calls and
/// the tree match; `save_host` compares the status too.
#[test]
fn test_status_cases_match_apart_from_the_status() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-08", "R-SAV-09", "T-SAV-18");
    let mut failed = Vec::new();
    for name in [
        "pre-both-differ",
        "pre-first-conflict",
        "rebase-no-vault",
        "removed-pair",
        "resolve-keep-host",
        "resolve-keep-sandbox",
        "retention",
    ] {
        let diffs = golden::replay(&case(name), &["status"], None, None);
        if !diffs.is_empty() {
            failed.push(format!("== {name}\n{}", diffs.join("\n")));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// `lock-held`: its first two calls, the refused resolve and restore,
/// change nothing. The calls after them are the service's.
#[test]
fn test_lock_held_refusals_match_the_recording() {
    covers!("R-SAV-14", "T-SAV-13");
    let diffs = golden::replay(&case("lock-held"), &[], Some(2), None);
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

fn case(name: &str) -> std::path::PathBuf {
    golden::cases()
        .into_iter()
        .find(|c| c.ends_with(name))
        .unwrap()
}

#[test]
fn test_pre_table() {
    covers!("R-SAV-02", "T-SAV-02", "T-SAV-03");
    // Open conflict: nothing.
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    put(&b.host(0), "a.sav", "host");
    put(&b.sandbox(0), "a.sav", "sandbox");
    assert_eq!(said(&b.pre()), ["pair 0: conflict, both sides changed"]);
    assert_eq!(said(&b.pre()), ["pair 0: conflict open, nothing changed"]);
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "host")]));
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "sandbox")]));
    // The marker is set even when pairs conflict.
    assert_eq!(b.state().running.unwrap().pid, bench::RUNNER);

    // Host missing: nothing.
    let b = Bench::new(1);
    fs::remove_dir(b.host(0)).unwrap();
    put(&b.sandbox(0), "a.sav", "1");
    assert_eq!(
        said(&b.pre()),
        ["pair 0: host unavailable, nothing changed"]
    );
    assert!(!b.host(0).exists());
    assert!(b.state().pairs["0"].manifest.is_none());

    // No agreed state: both empty agree on nothing.
    let b = Bench::new(1);
    assert_eq!(said(&b.pre()), ["pair 0: first sync, both sides empty"]);
    assert_eq!(b.state().pairs["0"].manifest, Some(Default::default()));
    // One side with content goes to the empty one, either way.
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    assert_eq!(said(&b.pre()), ["pair 0: first sync, host -> sandbox"]);
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "1")]));
    let b = Bench::new(1);
    put(&b.sandbox(0), "d/a.sav", "1");
    assert_eq!(said(&b.pre()), ["pair 0: first sync, sandbox -> host"]);
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("d/a.sav", "1")]));
    // Equal sides agree; differing sides conflict.
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    put(&b.sandbox(0), "a.sav", "1");
    assert_eq!(said(&b.pre()), ["pair 0: first sync, sides equal"]);
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    put(&b.sandbox(0), "a.sav", "2");
    assert_eq!(said(&b.pre()), ["pair 0: conflict, both sides changed"]);
    assert_eq!(b.status(0).as_deref(), Some("conflict"));

    // Sandbox missing: host to sandbox.
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    fs::remove_dir_all(b.sandbox(0)).unwrap();
    assert_eq!(said(&b.pre()), ["pair 0: sandbox missing, host -> sandbox"]);
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "1")]));

    // Against the agreed state: unchanged, only host, only sandbox (a missed
    // post), both identically, both differently.
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    assert_eq!(said(&b.pre()), ["pair 0: unchanged"]);
    put(&b.host(0), "a.sav", "2");
    assert_eq!(said(&b.pre()), ["pair 0: host changed, host -> sandbox"]);
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "2")]));
    put(&b.sandbox(0), "b.sav", "3");
    assert_eq!(said(&b.pre()), ["pair 0: sandbox changed, sandbox -> host"]);
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("a.sav", "2"), ("b.sav", "3")])
    );
    put(&b.host(0), "a.sav", "4");
    put(&b.sandbox(0), "a.sav", "4");
    assert_eq!(said(&b.pre()), ["pair 0: both changed identically"]);
    put(&b.host(0), "a.sav", "5");
    put(&b.sandbox(0), "a.sav", "6");
    assert_eq!(said(&b.pre()), ["pair 0: conflict, both sides changed"]);
    assert_eq!(files(&b.host(0)).unwrap()["a.sav"], "5");
    assert_eq!(files(&b.sandbox(0)).unwrap()["a.sav"], "6");
}

#[test]
fn test_a_source_changed_during_a_push_is_not_agreed() {
    covers!("R-SAV-05");
    use podstage_core::fsx::failpoint;
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1"), ("b.sav", "1")]);
    put(&b.host(0), "a.sav", "2");
    // A sync client writes the host folder after the mirror copied it.
    let host = b.host(0);
    failpoint::set_hook(move |name, _| {
        if name == "save push" {
            put(&host, "a.sav", "3, newer");
        }
    });
    let pre = b.pre();
    failpoint::disarm();
    assert_eq!(said(&pre), ["pair 0: host changed, host -> sandbox"]);
    let agreed = b.state().pairs["0"].manifest.clone().unwrap();
    assert!(!agreed.contains_key("a.sav"), "{agreed:?}");
    assert!(agreed.contains_key("b.sav"), "{agreed:?}");
    // The next run: both sides differ from the agreed state and each other.
    assert_eq!(said(&b.pre()), ["pair 0: conflict, both sides changed"]);
    assert_eq!(files(&b.host(0)).unwrap()["a.sav"], "3, newer");
    assert_eq!(files(&b.sandbox(0)).unwrap()["a.sav"], "2");
}

#[test]
fn test_post_table() {
    covers!("R-SAV-03");
    // Open conflict, host missing, sandbox missing: nothing; the marker goes.
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    put(&b.host(0), "a.sav", "h");
    put(&b.sandbox(0), "a.sav", "s");
    b.pre();
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: conflict open, nothing changed"]
    );
    assert!(b.state().running.is_none());
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    fs::remove_dir_all(b.host(0)).unwrap();
    put(&b.sandbox(0), "a.sav", "2");
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: host unavailable, nothing changed"]
    );
    assert!(!b.host(0).exists());
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    fs::remove_dir_all(b.sandbox(0)).unwrap();
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: sandbox unavailable, nothing changed"]
    );
    assert!(!b.sandbox(0).exists(), "a missing sandbox is not made");

    // No agreed state: the first-sync rule.
    let b = Bench::new(1);
    put(&b.sandbox(0), "a.sav", "1");
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: first sync, sandbox -> host"]
    );
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "1")]));

    // Sandbox unchanged: nothing, a host change waits for the next pre.
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: sandbox unchanged"]
    );
    put(&b.host(0), "a.sav", "2");
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: sandbox unchanged, host changed"]
    );
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "1")]));
    // Only the sandbox changed: sandbox to host.
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    b.pre();
    put(&b.sandbox(0), "a.sav", "2");
    assert_eq!(said(&b.post(Ending::Returned)), ["pair 0: sandbox -> host"]);
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "2")]));
    assert!(b.state().running.is_none(), "the marker is removed");
    // Both changed: identical agrees, else a conflict ("parallel play").
    put(&b.host(0), "a.sav", "3");
    put(&b.sandbox(0), "a.sav", "3");
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: both changed identically"]
    );
    put(&b.host(0), "a.sav", "4");
    put(&b.sandbox(0), "a.sav", "5");
    assert_eq!(
        said(&b.post(Ending::Returned)),
        [
            "pair 0: conflict, both sides changed",
            "pair 0: parallel play"
        ]
    );
    assert_eq!(files(&b.sandbox(0)).unwrap()["a.sav"], "5");
}

#[test]
fn test_missing_side_changes_nothing() {
    covers!("R-SAV-01", "T-SAV-01", "T-SAV-15");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    let snaps = b.snapshots();
    fs::remove_dir_all(b.host(0)).unwrap();
    put(&b.sandbox(0), "a.sav", "2");
    b.pre();
    b.post(Ending::Returned);
    assert!(!b.host(0).exists());
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "2")]));
    assert_eq!(b.snapshots(), snaps);
    // A host restore with the host missing restores nothing.
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    put(&b.host(0), "a.sav", "2");
    b.pre(); // snapshots the sandbox before the push
    let snap = b.snapshots().pop().unwrap();
    fs::rename(
        b.vault_dir().join("snapshots").join(&snap),
        b.vault_dir().join("snapshots/20000101T000000Z-host-sync"),
    )
    .unwrap();
    fs::remove_dir_all(b.host(0)).unwrap();
    b.runner_gone();
    let out = b.restore("20000101T000000Z-host-sync").unwrap();
    assert_eq!(
        said(&out),
        ["pair 0: host unavailable, 20000101T000000Z-host-sync not restored"]
    );
    assert!(!b.host(0).exists());
    // Resolve refuses before it writes anything; keeping the sandbox never
    // makes a missing host folder.
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    put(&b.sandbox(0), "a.sav", "2");
    b.pre();
    b.runner_gone();
    fs::remove_dir_all(b.host(0)).unwrap();
    let before = b.vault_bytes();
    let e = b.resolve(Side::Sandbox).unwrap_err();
    assert_eq!(e.code, Code::SaveRefused);
    assert!(e.detail.starts_with("host unavailable: "), "{e}");
    assert!(!b.host(0).exists());
    assert_eq!(b.vault_bytes(), before);
    fs::remove_dir_all(b.sandbox(0)).unwrap();
    fs::create_dir_all(b.host(0)).unwrap();
    let e = b.resolve(Side::Sandbox).unwrap_err();
    assert!(e.detail.starts_with("cannot keep sandbox: "), "{e}");
}

#[test]
fn test_conflict_freezes_the_pair() {
    covers!("R-SAV-04", "T-SAV-03");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    put(&b.host(0), "a.sav", "h");
    put(&b.sandbox(0), "a.sav", "s");
    b.pre();
    let conflict = b.state().pairs["0"].conflict.clone().unwrap();
    let host_snap = conflict.host_snapshot.flatten().unwrap();
    let sandbox_snap = conflict.sandbox_snapshot.flatten().unwrap();
    assert!(host_snap.ends_with("-host-conflict") && sandbox_snap.ends_with("-sandbox-conflict"));
    // Frozen: no automatic write on either side, and pre records the new run.
    for i in 0..12 {
        put(&b.host(0), "a.sav", &format!("h{i}"));
        put(&b.sandbox(0), "a.sav", &format!("s{i}"));
        b.clock.advance(std::time::Duration::from_secs(1));
        assert_eq!(said(&b.pre()), ["pair 0: conflict open, nothing changed"]);
        assert_eq!(b.state().running.unwrap().since, 1_800_000_001.0 + i as f64);
        assert_eq!(
            said(&b.post(Ending::Returned)),
            ["pair 0: conflict open, nothing changed"]
        );
        assert_eq!(files(&b.host(0)).unwrap()["a.sav"], format!("h{i}"));
        assert_eq!(files(&b.sandbox(0)).unwrap()["a.sav"], format!("s{i}"));
    }
    // Held snapshots are never pruned, even past the retention count.
    let snaps = b.snapshots();
    assert!(snaps.contains(&host_snap) && snaps.contains(&sandbox_snap));
    let kept = fs::read_to_string(
        b.vault_dir()
            .join("snapshots")
            .join(&host_snap)
            .join("0/a.sav"),
    )
    .unwrap();
    assert_eq!(kept, "h");
}

#[test]
fn test_snapshot_before_every_write() {
    covers!("R-SAV-05");
    let b = Bench::new(1);
    // An empty side is not snapshotted.
    put(&b.host(0), "a.sav", "1");
    b.pre();
    assert!(b.snapshots().is_empty());
    b.post(Ending::Returned);
    // A push snapshots its target first (`sync`), with the old content.
    put(&b.host(0), "a.sav", "2");
    b.clock.advance(std::time::Duration::from_secs(5));
    b.pre();
    let snaps = b.snapshots();
    assert_eq!(snaps, ["20270115T080005Z-sandbox-sync"]);
    let dir = b.vault_dir().join("snapshots").join(&snaps[0]);
    assert_eq!(files(&dir.join("0")).unwrap(), tree(&[("a.sav", "1")]));
    let ident: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("0.json")).unwrap()).unwrap();
    assert_eq!(
        ident["identity"][1],
        b.sandbox(0).to_string_lossy().as_ref()
    );
    // A post push snapshots the host; a restore snapshots its target
    // (`restore`); names in one second are bumped to stay unique.
    put(&b.sandbox(0), "a.sav", "3");
    b.post(Ending::Returned);
    assert_eq!(b.snapshots()[1], "20270115T080006Z-host-sync");
    let out = b.restore("20270115T080005Z-sandbox-sync").unwrap();
    assert_eq!(out.step, Step::Ran);
    let snaps = b.snapshots();
    assert_eq!(snaps[2], "20270115T080007Z-sandbox-restore");
    let restored = b.vault_dir().join("snapshots").join(&snaps[2]).join("0");
    assert_eq!(files(&restored).unwrap(), tree(&[("a.sav", "3")]));
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "1")]));
}

#[test]
fn test_equality_is_content_not_mtime() {
    covers!("R-SAV-06", "T-SAV-04");
    let b = Bench::new(1);
    synced(&b, &[("a.sav", "1")]);
    // A touch is no change.
    touch(&b.sandbox(0), "a.sav", 1_900_000_000);
    touch(&b.host(0), "a.sav", 1_700_000_000);
    assert_eq!(said(&b.pre()), ["pair 0: unchanged"]);
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: sandbox unchanged"]
    );
    assert!(b.snapshots().is_empty());
    // Same size, new content and mtime: a change.
    put(&b.sandbox(0), "a.sav", "2");
    assert_eq!(said(&b.post(Ending::Returned)), ["pair 0: sandbox -> host"]);
    // The hash is reused while size and mtime match the agreed entry: a
    // forged agreed hash with the file's size and mtime is believed.
    let state_path = b.vault_dir().join("state.json");
    let text = fs::read_to_string(&state_path).unwrap();
    let hash = b.state().pairs["0"].manifest.clone().unwrap()["a.sav"]
        .2
        .clone();
    fs::write(&state_path, text.replace(&hash, &"0".repeat(64))).unwrap();
    assert_eq!(
        said(&b.post(Ending::Returned)),
        ["pair 0: sandbox unchanged"]
    );
    assert_eq!(
        b.state().pairs["0"].manifest.clone().unwrap()["a.sav"].2,
        "0".repeat(64)
    );
}

#[test]
fn test_changed_identity_loses_the_agreed_state() {
    covers!("R-SAV-08", "T-SAV-05");
    let b = Bench::new(2);
    put(&b.host(0), "a.sav", "a");
    put(&b.host(1), "b.sav", "b");
    b.pre();
    b.post(Ending::Returned);
    // A changed session path is a first sync: both hold content, a conflict.
    let mut pairs = vec![b.pair(0), b.pair(1)];
    let moved = b.root.join("sandbox/moved-0");
    put(&moved, "a.sav", "other");
    pairs[0].sandbox = moved.to_string_lossy().into_owned();
    b.set_pairs(&pairs);
    assert_eq!(
        said(&b.pre()),
        [
            "pair 0: folders changed, synced as a new pair",
            "pair 0: conflict, both sides changed",
            "pair 1: unchanged"
        ]
    );
    assert_eq!(files(&moved).unwrap(), tree(&[("a.sav", "other")]));
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "a")]));
    // A reordered list loses nothing: each index is new, and equal sides agree.
    let b = Bench::new(2);
    put(&b.host(0), "a.sav", "a");
    put(&b.host(1), "b.sav", "b");
    b.pre();
    b.post(Ending::Returned);
    b.set_pairs(&[b.pair(1), b.pair(0)]);
    let out = b.pre();
    assert_eq!(
        said(&out)[0],
        "pair 0: folders changed, synced as a new pair"
    );
    assert!(said(&out).contains(&"pair 1: first sync, sides equal"));
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "a")]));
    assert_eq!(files(&b.sandbox(1)).unwrap(), tree(&[("b.sav", "b")]));
}

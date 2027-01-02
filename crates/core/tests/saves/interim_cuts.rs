//! The interim sync cut off or overtaken: at each of its writes, between its
//! copy and the host, and the start after one that never finished.

use std::fs;
use std::time::Duration;

use podstage_core::fsx::failpoint;
use podstage_core::saves::interim::{Interim, Why};
use podstage_testkit::covers;

use super::bench::{RUNNER, files, put, said, tree};
use super::interim_rules::{HELPER, bench, host, left, lines, quiet, returned, sync, tick, waits};

/// The game writes after the last look and before the host is written: the
/// copy is thrown away, whatever it holds.
#[test]
fn test_a_write_while_the_copy_is_made_reaches_no_host() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-05");
    for (rel, text) in [("a.sav", "TWO"), ("b.sav", "new"), ("d/c.sav", "")] {
        // The folder that changed meanwhile holds the other one too: a save
        // may span them.
        let b = bench(2);
        put(&b.sandbox(1), "other.sav", "1");
        left(&b);
        put(&b.sandbox(1), "other.sav", "2");
        quiet(&b, 61);
        let side = b.sandbox(0);
        let (mine, before) = (host(&b), b.state());
        failpoint::set_hook(move |name, _| {
            if name == "save interim" {
                // Past the kernel's coarse clock, which stamps `ctime`.
                std::thread::sleep(Duration::from_millis(20));
                put(&side, rel, text);
            }
        });
        let done = sync(&b);
        failpoint::disarm();
        assert_eq!(done.unwrap(), Interim::Waits(Why::Moved), "{rel}");
        assert_eq!(host(&b), mine, "{rel}");
        let other = files(&b.host(1)).unwrap();
        assert_eq!(other, tree(&[("other.sav", "1")]), "{rel}");
        assert!(b.snapshots().is_empty(), "{rel}");
        assert_eq!(b.state(), before, "{rel}: not unfinished");
        assert!(!b.vault_dir().join("interim").exists());
        // Quiet again: the newer state goes.
        quiet(&b, 61);
        lines(sync(&b));
        assert_eq!(host(&b), files(&b.sandbox(0)).unwrap());
    }
}

/// Every write step fails once. Until the host is written it holds its old
/// save; then the old one is a snapshot. The next interim sync leaves the
/// run alone, so no try adds a second snapshot, and the post at the end
/// syncs or records the conflict with both sides kept.
#[test]
fn test_an_interim_sync_cut_off_at_any_step_leaves_the_rest_to_the_post() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-05", "R-SAV-15");
    let old = tree(&[("a.sav", "one"), ("gone.sav", "x")]);
    let new = tree(&[("a.sav", "two"), ("d/b.sav", "y")]);
    let mut steps = Vec::new();
    for n in 1u32.. {
        let b = bench(1);
        put(&b.host(0), "gone.sav", "x");
        put(&b.host(0), "a.sav", "one");
        b.pre();
        put(&b.sandbox(0), "a.sav", "two");
        put(&b.sandbox(0), "d/b.sav", "y");
        fs::remove_file(b.sandbox(0).join("gone.sav")).unwrap();
        returned(&b);
        quiet(&b, 61);
        failpoint::arm(n);
        let done = sync(&b);
        let armed = failpoint::pending();
        failpoint::disarm();
        assert_eq!(files(&b.sandbox(0)).unwrap(), new, "step {n}");
        if armed {
            assert_eq!(lines(done), ["pair 0: sandbox -> host"]);
            break;
        }
        let Err(e) = done else {
            continue; // a log line or a prune that failed: logged only
        };
        let step = e.detail.rsplit_once("failpoint at ").unwrap().1.to_owned();
        let snaps = b.snapshots();
        assert!(snaps.len() <= 1, "{step}: {snaps:?}");
        if host(&b) != old {
            let kept = b.vault_dir().join("snapshots").join(&snaps[0]).join("0");
            assert_eq!(files(&kept).unwrap(), old, "{step}");
        }
        let marked = b.state().running.unwrap().failed_at.is_some();
        if !marked {
            // Cut off in the marker's own write before anything else, or
            // after the last one: the state that says "synced" is in place.
            let done = (host(&b), snaps.len());
            let through = (new.clone(), 1);
            assert!(
                done == (old.clone(), 0) || done == through,
                "{step}: {done:?}"
            );
            let synced = b.agreed(0) == ["a.sav", "d/b.sav"];
            assert_eq!(synced, done == through, "{step}");
        }
        if marked {
            waits(&b, Why::Unfinished);
            assert_eq!(b.snapshots(), snaps, "{step}");
        }
        let whole = host(&b) == old || host(&b) == new;
        b.procs.remove(HELPER);
        let post = tick(&b);
        assert!(b.state().running.is_none(), "{step}: {post:?}");
        if whole {
            assert_eq!(host(&b), new, "{step}: {post:?}");
        } else {
            assert_eq!(b.status(0).as_deref(), Some("conflict"), "{step}: {post:?}");
            let conflict = b.state().pairs["0"].conflict.clone().unwrap();
            let side = conflict.sandbox_snapshot.flatten().unwrap();
            let kept = b.vault_dir().join("snapshots").join(side).join("0");
            assert_eq!(files(&kept).unwrap(), new, "{step}");
        }
        steps.push(step);
    }
    for step in ["snapshot", "copy", "rename", "delete"] {
        assert!(steps.iter().any(|s| s == step), "{step} not in {steps:?}");
    }
}

/// The next start after a session that was cut off during an interim sync:
/// `pre` takes the marker over and syncs.
#[test]
fn test_a_start_after_an_unfinished_interim_sync_syncs() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-02");
    let b = bench(1);
    left(&b);
    failpoint::set_hook(|name, _| assert_ne!(name, "save interim", "the container dies here"));
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync(&b)));
    failpoint::disarm();
    assert!(died.is_err());
    assert!(b.state().running.unwrap().failed_at.is_some());
    b.procs.remove(HELPER);
    b.procs.add_complete(RUNNER, "podstage");
    assert_eq!(said(&b.pre()), ["pair 0: sandbox changed, sandbox -> host"]);
    assert_eq!(host(&b), tree(&[("a.sav", "two")]));
    assert!(b.state().running.unwrap().failed_at.is_none());
}

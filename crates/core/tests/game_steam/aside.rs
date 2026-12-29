//! A backup listed at the carry's target (R-PFX-05, T-SAV-24): set aside
//! before the move, kept listed whatever step a kill cuts, and a delete of
//! a backup under way holds the carry only when one is listed there.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use podstage_core::fsx::failpoint;
use podstage_testkit::covers;
use serde_json::json;

use crate::world::*;

/// The renamed world with a backup of example-game (marker `backup`)
/// listed at the new appid of stream-a; returns it, the old and the new
/// appid.
fn with_backup_at_target() -> (Fix, u32, u32) {
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    let target = at(&f, "stream-a", new);
    make_prefix(&target, "backup");
    list(&f, &[&target]);
    (f, old, new)
}

fn list(f: &Fix, paths: &[&Path]) {
    let entries: Vec<_> = paths
        .iter()
        .map(|p| {
            json!({"path": p.to_str().unwrap(), "sandbox": "stream-a", "why": "not chosen",
                   "size": 10, "measured": "2001-02-03T04:05:06+00:00"})
        })
        .collect();
    put(
        &f.game_dir("example-game").join("backups.json"),
        &serde_json::to_string_pretty(&entries).unwrap(),
    );
}

/// The folder of stream-a's compatdata holding `marker`.
fn holding(f: &Fix, marker_: &str) -> Vec<PathBuf> {
    fs::read_dir(compat(f, "stream-a"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| marker(p).as_deref() == Some(marker_))
        .collect()
}

fn listed_paths(f: &Fix) -> Vec<String> {
    f.backups("example-game")
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn test_backup_listed_at_the_new_appid_is_set_aside_first() {
    covers!("T-SAV-24", "R-PFX-05", "R-GAM-21");
    let (f, old, new) = with_backup_at_target();
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    let target = at(&f, "stream-a", new);
    let listed = listed_paths(&f);
    assert_eq!(listed.len(), 1);
    let aside = PathBuf::from(&listed[0]);
    let stamp = aside
        .to_str()
        .unwrap()
        .strip_prefix(&format!("{}.backup-", target.display()));
    assert!(
        stamp.is_some_and(|s| s.len() == 16 && s.ends_with('Z')),
        "{aside:?}"
    );
    assert_eq!(
        marker(&target).as_deref(),
        Some("own"),
        "{:?}",
        report.lines()
    );
    assert!(!exists(&at(&f, "stream-a", old)));
    assert_eq!(marker(&aside).as_deref(), Some("backup"));
    assert_eq!(f.journals("example-game").len(), 1);
    let line = format!(
        "example-game: backup {} set aside as {}",
        target.display(),
        aside.display()
    );
    assert!(report.lines().contains(&line), "{:?}", report.lines());
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));

    // A listed backup whose folder is gone leaves the list.
    let (f, _, new) = with_backup_at_target();
    fs::remove_dir_all(at(&f, "stream-a", new)).unwrap();
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(listed_paths(&f).is_empty());
    assert!(
        report
            .lines()
            .iter()
            .any(|l| l.contains("dropped from the list")),
        "{:?}",
        report.lines()
    );
    assert_eq!(marker(&at(&f, "stream-a", new)).as_deref(), Some("own"));
}

#[test]
fn test_kill_anywhere_in_a_set_aside_keeps_the_backup_listed() {
    covers!("T-SAV-24", "R-PFX-05", "R-PFX-01");
    for n in 1.. {
        let (f, _, new) = with_backup_at_target();
        failpoint::arm(n);
        let got = run(&f, "stream-a", &["example-game"]);
        let fired = !failpoint::pending();
        failpoint::disarm();
        // Nothing is lost: each prefix is in one folder.
        assert_eq!(holding(&f, "backup").len(), 1, "step {n}");
        assert_eq!(holding(&f, "own").len(), 1, "step {n}");
        if fired {
            assert!(got.is_err(), "step {n}");
            run(&f, "stream-a", &["example-game"]).unwrap();
        } else {
            got.unwrap();
        }
        let backup = holding(&f, "backup");
        assert_eq!(
            listed_paths(&f),
            [backup[0].to_str().unwrap()],
            "step {n}: the backup is listed where it is"
        );
        assert_eq!(
            marker(&at(&f, "stream-a", new)).as_deref(),
            Some("own"),
            "step {n}"
        );
        if !fired {
            break;
        }
    }
}

#[test]
fn test_delete_under_way_holds_the_carry_only_with_a_backup_at_the_target() {
    covers!("T-SAV-24", "R-PFX-05");
    let hold = |f: &Fix| {
        let path = f.game_dir("example-game").join(".backups.lock");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = fs::File::create(path).unwrap();
        file.lock().unwrap();
        file
    };
    // A backup at the target: the carry waits for the next call.
    let (f, old, new) = with_backup_at_target();
    let lock = hold(&f);
    let started = Instant::now();
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(started.elapsed().as_secs() >= 4, "the lock is waited for");
    assert!(
        report
            .lines()
            .iter()
            .any(|l| l.contains("a backup of it is being deleted")),
        "{:?}",
        report.lines()
    );
    assert_eq!(marker(&at(&f, "stream-a", old)).as_deref(), Some("own"));
    assert_eq!(marker(&at(&f, "stream-a", new)).as_deref(), Some("backup"));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": old}));
    drop(lock);
    run(&f, "stream-a", &["example-game"]).unwrap();
    assert_eq!(marker(&at(&f, "stream-a", new)).as_deref(), Some("own"));

    // Another backup listed, none at the target: the lock is not asked.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    let elsewhere = at(&f, "stream-b", new);
    make_prefix(&elsewhere, "backup");
    list(&f, &[&elsewhere]);
    let _lock = hold(&f);
    let started = Instant::now();
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(started.elapsed().as_secs() < 4);
    assert_eq!(report.moved, ["Example Game Deluxe"]);
    assert!(!exists(&at(&f, "stream-a", old)));
    assert_eq!(listed_paths(&f), [elsewhere.to_str().unwrap()]);
}

#[test]
fn test_unreadable_backup_list_holds_the_carry() {
    covers!("T-SAV-24", "R-PFX-05", "R-GAM-21");
    // A backup at the target: unread, it would read as Steam's folder and
    // keep the move.
    let (f, old, new) = with_backup_at_target();
    put(
        &f.game_dir("example-game").join("backups.json"),
        "{not json",
    );
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert_eq!(marker(&at(&f, "stream-a", old)).as_deref(), Some("own"));
    assert_eq!(marker(&at(&f, "stream-a", new)).as_deref(), Some("backup"));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": old}));
    assert!(
        report
            .lines()
            .iter()
            .any(|l| l.contains("its backups do not read")),
        "{:?}",
        report.lines()
    );

    // A backup at the old appid: unread, it would move into the live slot.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    put(
        &f.game_dir("example-game").join("backups.json"),
        "{not json",
    );
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(exists(&at(&f, "stream-a", old)));
    assert!(!exists(&at(&f, "stream-a", new)));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": old}));
    assert!(
        report
            .lines()
            .iter()
            .any(|l| l.contains("its backups do not read")),
        "{:?}",
        report.lines()
    );
}

#[test]
fn test_a_backup_listed_under_another_spelling_of_the_home_is_set_aside() {
    covers!("T-SAV-24", "R-PFX-05");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    make_prefix(&at(&f, "stream-a", new), "backup");
    let alias = f.data().parent().unwrap().join("home-alias");
    std::os::unix::fs::symlink(f.home("stream-a"), &alias).unwrap();
    let spelled = alias.join(format!(".local/share/Steam/steamapps/compatdata/{new}"));
    list(&f, &[&spelled]);
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert_eq!(
        marker(&at(&f, "stream-a", new)).as_deref(),
        Some("own"),
        "{:?}",
        report.lines()
    );
    assert!(!exists(&at(&f, "stream-a", old)));
    assert_eq!(holding(&f, "backup").len(), 1);
}

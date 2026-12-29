//! A move left under way by a kill (R-PFX-05, T-SAV-20, T-SAV-21,
//! T-SAV-25): settled only on the folder it moved, proven by its inode
//! plus the recorded stamp or the agreed state on the new root; the
//! identities follow the folder and never lead it.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use podstage_core::config::SANDBOX_HOME;
use podstage_testkit::{Chmod, covers};
use serde_json::json;

use crate::world::*;

/// The game whose appid is the new one of the recorded 0.10 sample.
const RECORDED: &str = r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/fix/games/Example Game/game.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "parallel"
"#;

/// The 0.10 record of a move under way, as recorded (`game-appids-moving`):
/// 4040770936 to 2512678696, the inode replaced by `ino`.
fn recorded_moving(ino: u64) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/data_files/game-appids-moving/expected/game-appids.json");
    fs::read_to_string(path)
        .unwrap()
        .replace("1234567", &ino.to_string())
}

/// A move of example-game from `old` to `new` recorded under way with the
/// folder at `new` (the rename done): its inode and `stamp`.
fn under_way(f: &Fix, old: u32, new: u32, ino_: u64, stamp: i64) {
    write_record(
        f,
        "stream-a",
        &json!({"example-game": old, "~moving": {"example-game": [old, new, ino_, stamp]}}),
    );
}

#[test]
fn test_recorded_moving_entry_of_0_10_is_finished() {
    covers!("R-PFX-05", "T-SAV-20", "F-SAV-11");
    let f = fix(RECORDED);
    let new = f.game("example-game").appid();
    assert_eq!(new, 2_512_678_696);
    let old = 4_040_770_936;
    let dir = at(&f, "stream-a", new);
    make_prefix(&dir, "own");
    set_times(&dir, 981_086_709);
    plant_vault(&f, "stream-a", &root(old), &root(old));
    put(&record_path(&f, "stream-a"), &recorded_moving(ino(&dir)));
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
    assert_eq!(
        identities(&f, "stream-a"),
        (under(&root(new)), under(&root(new)))
    );
}

#[test]
fn test_moved_folder_run_before_the_next_carry_still_settles() {
    covers!("T-SAV-25", "R-PFX-05");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    let dir = at(&f, "stream-a", new);
    fs::rename(at(&f, "stream-a", old), &dir).unwrap();
    // The rename and the state's rebase happened, the snapshot's not yet;
    // then Wine ran there: the stamp moved on.
    set_times(&dir, 1_000);
    under_way(&f, old, new, ino(&dir), 1_000_000_000_000);
    plant_vault(&f, "stream-a", &root(new), &root(old));
    set_times(&dir, 2_000);
    run(&f, "stream-a", &["example-game"]).unwrap();
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
    assert_eq!(
        identities(&f, "stream-a"),
        (under(&root(new)), under(&root(new)))
    );

    // Only the agreed state proves it: a snapshot on the new root is no
    // proof (it can be left from an earlier period at that appid).
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let dir = at(&f, "stream-a", new);
    fs::rename(at(&f, "stream-a", old), &dir).unwrap();
    set_times(&dir, 2_000);
    under_way(&f, old, new, ino(&dir), 1_000_000_000_000);
    plant_vault(&f, "stream-a", &root(old), &root(new));
    run(&f, "stream-a", &["example-game"]).unwrap();
    assert_eq!(identities(&f, "stream-a").0, under(&root(old)));
    assert!(record(&f, "stream-a").get("~moving").is_none());
}

#[test]
fn test_inode_alone_never_settles_a_move() {
    covers!("T-SAV-25", "T-SAV-20", "R-PFX-05");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    let dir = at(&f, "stream-a", new);
    fs::rename(at(&f, "stream-a", old), &dir).unwrap();
    set_times(&dir, 2_000);
    under_way(&f, old, new, ino(&dir), 1_000_000_000_000);
    plant_vault(&f, "stream-a", &root(old), &root(old));
    run(&f, "stream-a", &["example-game"]).unwrap();
    // Not proven: the entry goes, the identities stay where they were.
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
    assert_eq!(
        identities(&f, "stream-a"),
        (under(&root(old)), under(&root(old)))
    );

    // A move settles only on the folder it moved: another folder made at
    // the new appid has another inode, whatever its stamp.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let moved = at(&f, "stream-a", old);
    let stamp_of_moved = 1_000_000_000_000;
    set_times(&moved, 1_000);
    let recorded_ino = ino(&moved);
    fs::rename(&moved, f.root().join("elsewhere")).unwrap();
    let dir = at(&f, "stream-a", new);
    make_prefix(&dir, "steam made it");
    set_times(&dir, 1_000);
    assert_ne!(ino(&dir), recorded_ino);
    under_way(&f, old, new, recorded_ino, stamp_of_moved);
    plant_vault(&f, "stream-a", &root(old), &root(old));
    run(&f, "stream-a", &["example-game"]).unwrap();
    assert_eq!(identities(&f, "stream-a").0, under(&root(old)));
    assert!(record(&f, "stream-a").get("~moving").is_none());
}

#[test]
fn test_a_carry_killed_at_its_move_then_held_leaves_the_host_saves() {
    covers!("T-SAV-21", "R-PFX-05");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    let src = at(&f, "stream-a", old);
    // Killed after the record, before the rename: the folder is at the old
    // appid. Now a desktop process holds it.
    under_way(&f, old, new, ino(&src), 7);
    plant_vault(&f, "stream-a", &root(old), &root(old));
    f.w.procs()
        .add_complete(2001, "wine64")
        .cmdline(["wine64", "C:\\game.exe"])
        .environ([("WINEPREFIX", src.join("pfx").to_str().unwrap())]);
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(
        report.lines().iter().any(|l| l.contains("desktop process")),
        "{:?}",
        report.lines()
    );
    assert!(exists(&src));
    assert!(!exists(&at(&f, "stream-a", new)));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": old}));
    // The identities never moved ahead of the folder.
    assert_eq!(
        identities(&f, "stream-a"),
        (under(&root(old)), under(&root(old)))
    );
}

#[test]
fn test_a_carried_rename_keeps_the_agreed_state_and_the_snapshots() {
    covers!("T-SAV-20", "F-SAV-11", "R-PFX-05");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    plant_vault(&f, "stream-a", &root(old), &root(old));
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    let new = f.game("example-game").appid();
    assert_eq!(report.moved, ["Example Game Deluxe"]);
    assert_eq!(
        identities(&f, "stream-a"),
        (under(&root(new)), under(&root(new)))
    );
    // A vault that cannot be written keeps its identities and the move
    // under way, named; the next start finishes it.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    plant_vault(&f, "stream-a", &root(old), &root(old));
    put(&vault(&f, "stream-a").join("state.json"), "{not json");
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(
        report
            .lines()
            .iter()
            .any(|l| l.contains("keep the old shortcut id")),
        "{:?}",
        report.lines()
    );
    let rec = record(&f, "stream-a");
    assert_eq!(rec["example-game"], json!(new));
    assert_eq!(rec["~moving"]["example-game"][0], json!(old));
    plant_vault(&f, "stream-a", &root(old), &root(old));
    run(&f, "stream-a", &["example-game"]).unwrap();
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
    assert_eq!(
        identities(&f, "stream-a"),
        (under(&root(new)), under(&root(new)))
    );
}

#[test]
fn test_no_answer_keeps_the_move_under_way() {
    covers!("R-PFX-05", "T-SAV-25", "F-SAV-11");
    // `compatdata` that does not open, then one whose entries cannot be
    // looked at.
    for m in [0o000, 0o600] {
        let (f, old) = renamed_world(EXAMPLE, RENAMED);
        let new = f.game("example-game").appid();
        let dir = at(&f, "stream-a", new);
        fs::rename(at(&f, "stream-a", old), &dir).unwrap();
        under_way(&f, old, new, ino(&dir), 7);
        plant_vault(&f, "stream-a", &root(old), &root(old));
        let before = record(&f, "stream-a");
        let compat = compat(&f, "stream-a");
        let closed = Chmod::set(&compat, m);
        let got = run(&f, "stream-a", &["example-game"]);
        drop(closed);
        assert!(got.is_err(), "{m:o}: {got:?}");
        assert_eq!(record(&f, "stream-a"), before, "{m:o}");
        assert_eq!(
            identities(&f, "stream-a"),
            (under(&root(old)), under(&root(old))),
            "{m:o}"
        );
    }

    // The folder's stamp and the agreed state both unreadable.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    let dir = at(&f, "stream-a", new);
    fs::rename(at(&f, "stream-a", old), &dir).unwrap();
    under_way(&f, old, new, ino(&dir), 7);
    plant_vault(&f, "stream-a", &root(old), &root(old));
    put(&vault(&f, "stream-a").join("state.json"), "{not json");
    let before = record(&f, "stream-a");
    let closed = Chmod::set(&dir.join("pfx"), 0o000);
    let got = run(&f, "stream-a", &["example-game"]);
    drop(closed);
    assert!(got.is_err(), "{got:?}");
    assert_eq!(record(&f, "stream-a"), before);
}

/// umu-run's layout: the prefix in the folder itself, `pfx` a link naming
/// the folder by its session path. A carry renames the folder and the
/// link keeps the name it had, or one from a carry before: a move left
/// under way still settles on the folder, and the carry goes on.
#[test]
fn test_a_renamed_umu_prefix_settles() {
    covers!("R-PFX-05", "T-SAV-25", "F-SAV-11");
    let session = |appid: u32| {
        Path::new(SANDBOX_HOME)
            .join(".local/share/Steam/steamapps/compatdata")
            .join(appid.to_string())
    };
    for earlier in [0, 4242] {
        let (f, old) = renamed_world(EXAMPLE, RENAMED);
        let new = f.game("example-game").appid();
        let dir = at(&f, "stream-a", new);
        fs::rename(at(&f, "stream-a", old), &dir).unwrap();
        set_times(&dir, 1_000);
        fs::remove_dir_all(dir.join("pfx")).unwrap();
        let named = if earlier == 0 { old } else { earlier };
        symlink(session(named), dir.join("pfx")).unwrap();
        under_way(&f, old, new, ino(&dir), 1_000_000_000_000);
        plant_vault(&f, "stream-a", &root(old), &root(old));
        let report = run(&f, "stream-a", &["example-game"]).unwrap();
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
        assert_eq!(
            identities(&f, "stream-a"),
            (under(&root(new)), under(&root(new)))
        );
    }
}

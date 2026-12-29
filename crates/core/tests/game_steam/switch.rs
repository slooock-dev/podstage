//! The carry before a prefix switch (R-GAM-21, R-PFX-05): each sandbox
//! with a Steam folder carries first; a carry held there refuses the
//! switch with its reason.

use std::fs;
use std::time::Instant;

use podstage_core::config;
use podstage_core::error::Result;
use podstage_core::games::carry;
use podstage_proto::Code;
use podstage_testkit::{Chmod, covers};
use serde_json::json;

use crate::world::*;

fn before_switch(f: &Fix) -> Result<Vec<String>> {
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    carry::before_switch(&ctx, &cfg, &f.game("example-game"))
}

/// The renamed world with the own prefix of example-game at its old appid
/// in stream-b too.
fn both() -> (Fix, u32) {
    let (f, old) = renamed_world(EXAMPLE, EXAMPLE);
    make_prefix(&at(&f, "stream-b", old), "own-b");
    run(&f, "stream-b", &["example-game"]).unwrap();
    f.write_config(RENAMED);
    (f, old)
}

#[test]
fn test_before_switch_carries_in_every_sandbox_with_steam() {
    covers!("R-GAM-21", "R-PFX-05", "F-GAM-10");
    let (f, old) = both();
    let new = f.game("example-game").appid();
    let lines = before_switch(&f).unwrap();
    assert_eq!(
        lines,
        [
            "stream-a: Proton prefix moved to the new shortcut id: Example Game Deluxe",
            "stream-b: Proton prefix moved to the new shortcut id: Example Game Deluxe",
        ]
    );
    for (s, m) in [("stream-a", "own"), ("stream-b", "own-b")] {
        assert_eq!(marker(&at(&f, s, new)).as_deref(), Some(m));
        assert!(!exists(&at(&f, s, old)));
        assert_eq!(record(&f, s), json!({"example-game": new}));
    }

    // A HOME without a Steam folder is left alone: no record, no folder.
    let (f, _) = renamed_world(EXAMPLE, RENAMED);
    fs::remove_dir_all(f.home("stream-b").join(".local/share/Steam")).unwrap();
    let before = fs::read_dir(f.home("stream-b")).unwrap().count();
    before_switch(&f).unwrap();
    assert_eq!(fs::read_dir(f.home("stream-b")).unwrap().count(), before);
    assert!(!exists(&record_path(&f, "stream-b")));
}

#[test]
fn test_before_switch_records_the_new_appid_of_a_game_it_does_not_move() {
    covers!("R-GAM-21");
    let shared = |t: &str| t.replace("prefix_mode = \"parallel\"", "prefix_mode = \"shared\"");
    let (f, old) = renamed_world(EXAMPLE, &shared(RENAMED));
    let new = f.game("example-game").appid();
    let lines = before_switch(&f).unwrap();
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(marker(&at(&f, "stream-a", old)).as_deref(), Some("own"));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
}

#[test]
fn test_before_switch_refused_while_a_desktop_process_holds_the_old_prefix() {
    covers!("R-GAM-21", "T-GAM-15");
    let (f, old) = both();
    let pfx = at(&f, "stream-b", old).join("pfx");
    f.w.procs()
        .add_complete(2001, "wine64")
        .cmdline(["wine64", "C:\\game.exe"])
        .environ([("WINEPREFIX", pfx.to_str().unwrap())]);
    let e = before_switch(&f).unwrap_err();
    assert_eq!(e.code, Code::DesktopUsesPrefix, "{e:?}");
    let old_dir = at(&f, "stream-b", old);
    assert!(
        e.detail
            .contains(&format!("{} (pid 2001)", old_dir.display())),
        "{}",
        e.detail
    );
    assert!(e.detail.contains("stream-b"), "{}", e.detail);
    assert_eq!(marker(&old_dir).as_deref(), Some("own-b"));
    assert_eq!(record(&f, "stream-b"), json!({"example-game": old}));
}

#[test]
fn test_before_switch_waits_for_a_delete_only_with_a_backup_at_the_target() {
    covers!("R-GAM-21", "T-SAV-24");
    let hold = |f: &Fix| {
        let path = f.game_dir("example-game").join(".backups.lock");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = fs::File::create(path).unwrap();
        file.lock().unwrap();
        file
    };
    let listed = |f: &Fix, path: &std::path::Path| {
        put(
            &f.game_dir("example-game").join("backups.json"),
            &json!([{"path": path.to_str().unwrap(), "sandbox": "stream-a",
                     "why": "not chosen", "size": 10, "measured": ""}])
            .to_string(),
        );
    };
    // A backup at the target: refused for the delete under way.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let target = f.p("stream-a", "example-game");
    make_prefix(&target, "backup");
    listed(&f, &target);
    let _lock = hold(&f);
    let e = before_switch(&f).unwrap_err();
    assert_eq!(e.code, Code::Busy, "{e:?}");
    assert!(e.detail.contains("being deleted"), "{}", e.detail);
    assert_eq!(marker(&at(&f, "stream-a", old)).as_deref(), Some("own"));

    // A backup elsewhere: the lock is not asked, the carry moves.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let elsewhere = f.p("stream-b", "example-game");
    make_prefix(&elsewhere, "backup");
    listed(&f, &elsewhere);
    let _lock = hold(&f);
    let started = Instant::now();
    let lines = before_switch(&f).unwrap();
    assert!(started.elapsed().as_secs() < 4);
    assert!(!exists(&at(&f, "stream-a", old)));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("stream-a: Proton prefix moved")),
        "{lines:?}"
    );
}

#[test]
fn test_before_switch_refused_on_a_list_or_a_folder_it_cannot_read() {
    covers!("R-GAM-21", "R-PFX-05");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    put(
        &f.game_dir("example-game").join("backups.json"),
        "{not json",
    );
    let e = before_switch(&f).unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid, "{e:?}");
    assert_eq!(record(&f, "stream-a")["example-game"], json!(old));

    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let compat = compat(&f, "stream-a");
    let closed = Chmod::set(&compat, 0o000);
    let got = before_switch(&f);
    drop(closed);
    let e = got.unwrap_err();
    assert!(
        e.detail
            .starts_with("the prefix of Example Game Deluxe in stream-a did not move"),
        "{}",
        e.detail
    );
    assert_eq!(marker(&at(&f, "stream-a", old)).as_deref(), Some("own"));
}

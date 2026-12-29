//! A removed game's record cleared in every sandbox (R-GAM-22, T-GAM-16,
//! T-GAM-17) and a rename carried right after its write (F-GAM-10).

use std::fs;

use podstage_core::games::carry;
use podstage_core::locks;
use podstage_testkit::{Chmod, covers};
use serde_json::json;

use crate::world::*;

const NATIVE_ONLY: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer"
prefix_mode = "none"
"#;

#[test]
fn test_forget_skips_a_home_without_steam() {
    covers!("R-GAM-22", "T-GAM-16");
    let f = fix(EXAMPLE);
    let old = f.game("example-game").appid();
    make_prefix(&f.p("stream-a", "example-game"), "removed game's");
    run(&f, "stream-a", &["example-game"]).unwrap();
    // stream-b holds a record but no Steam folder; stream-c no HOME.
    run(&f, "stream-b", &["example-game"]).unwrap();
    fs::remove_dir_all(f.home("stream-b").join(".local/share/Steam")).unwrap();
    let kept = record(&f, "stream-b");
    f.write_config(&format!(
        "{NATIVE_ONLY}\n[[sandbox]]\nname = \"stream-c\"\nport_base = 48589\n"
    ));
    carry::forget(&f.ctx(), &gid("example-game"));
    assert_eq!(record(&f, "stream-a"), json!({}));
    assert_eq!(record(&f, "stream-b"), kept);
    assert!(!exists(&f.home("stream-c")), "no HOME made");

    // A new game under the removed id is new: the removed game's prefix
    // stays where it is.
    f.write_config(RENAMED);
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(report.moved.is_empty());
    assert_eq!(
        marker(&at(&f, "stream-a", old)).as_deref(),
        Some("removed game's")
    );
    assert!(!exists(&f.p("stream-a", "example-game")));
    assert_eq!(
        record(&f, "stream-a"),
        json!({"example-game": f.game("example-game").appid()})
    );
}

#[test]
fn test_forget_keeps_listed_records_and_goes_on_past_an_unreadable_sandbox() {
    covers!("T-GAM-17", "R-GAM-22");
    let f = fix(EXAMPLE);
    for s in ["stream-a", "stream-b"] {
        make_prefix(&f.p(s, "example-game"), "own");
        run(&f, s, &["example-game"]).unwrap();
    }
    let rec = record(&f, "stream-a");
    // Still listed: the record stays.
    carry::forget(&f.ctx(), &gid("example-game"));
    assert_eq!(record(&f, "stream-a"), rec);

    // A move under way goes with the id.
    let mut with_moving = rec.clone();
    with_moving["~moving"] = json!({"example-game": [1, 2, 3, 4], "sample-quest": [5, 6, 7, 8]});
    write_record(&f, "stream-b", &with_moving);
    f.write_config(NATIVE_ONLY);
    let state_dir = f.home("stream-a").join(".local/share/podstage");
    let closed = Chmod::set(&state_dir, 0o500);
    carry::forget(&f.ctx(), &gid("example-game"));
    drop(closed);
    assert_eq!(record(&f, "stream-a"), rec, "stream-a cannot be written");
    assert_eq!(
        record(&f, "stream-b"),
        json!({"~moving": {"sample-quest": [5, 6, 7, 8]}})
    );
}

#[test]
fn test_rename_carries_in_every_stopped_sandbox() {
    covers!("F-GAM-10", "R-GAM-21");
    let f = fix(EXAMPLE);
    let old = f.game("example-game").appid();
    for s in ["stream-a", "stream-b"] {
        make_prefix(&f.p(s, "example-game"), s);
        run(&f, s, &["example-game"]).unwrap();
    }
    f.write_config(RENAMED);
    f.session_runs("stream-b");
    let game = f.game("example-game");
    let new = game.appid();
    let lines = carry::after_rename(&f.ctx(), old, new, &game);
    assert_eq!(
        marker(&at(&f, "stream-a", new)).as_deref(),
        Some("stream-a")
    );
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
    // The running session keeps its carry for its next start.
    assert_eq!(
        marker(&at(&f, "stream-b", old)).as_deref(),
        Some("stream-b")
    );
    assert_eq!(record(&f, "stream-b"), json!({"example-game": old}));
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        lines[0],
        "stream-a: Proton prefix moved to the new shortcut id: Example Game Deluxe"
    );
    assert!(
        lines[1].starts_with("Example Game Deluxe: prefix in stream-b moves at its next start, "),
        "{lines:?}"
    );

    // An unchanged appid or a game the carry does not move: nothing.
    assert!(carry::after_rename(&f.ctx(), new, new, &game).is_empty());
}

#[test]
fn test_rename_leaves_a_home_without_steam_alone_and_waits_for_a_busy_one() {
    covers!("R-GAM-21");
    let f = fix(EXAMPLE);
    let old = f.game("example-game").appid();
    f.write_config(RENAMED);
    let game = f.game("example-game");
    let new = game.appid();
    // No Steam folder: no line, no HOME, no record.
    fs::remove_dir_all(f.home("stream-a").join(".local")).ok();
    fs::remove_dir_all(f.home("stream-b")).ok();
    assert!(carry::after_rename(&f.ctx(), old, new, &game).is_empty());
    assert!(!exists(&f.home("stream-b")));
    assert!(!exists(&record_path(&f, "stream-a")));

    let next_start = |lines: &[String]| {
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0]
                .starts_with("Example Game Deluxe: prefix in stream-a moves at its next start, "),
            "{lines:?}"
        );
    };
    fs::create_dir_all(f.home("stream-a").join(".local/share/Steam")).unwrap();
    // The session lock is held.
    let held = locks::sandbox(&f.ctx(), &sid("stream-a"), locks::SESSION_WAIT).unwrap();
    next_start(&carry::after_rename(&f.ctx(), old, new, &game));
    drop(held);
    // The sandbox's Steam is open.
    let home = f.home("stream-a");
    f.w.procs()
        .add_complete(2002, "steam")
        .cmdline(["/usr/lib/steam/steam"])
        .environ([("HOME", home.to_str().unwrap())]);
    next_start(&carry::after_rename(&f.ctx(), old, new, &game));
}

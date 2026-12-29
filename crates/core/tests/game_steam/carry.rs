//! The appid carry, rule by rule (R-GAM-21, R-PFX-05): which games move,
//! what the record keeps, what holds or keeps a move, and a rename that
//! fails or is cut at any step.

use std::fs;

use podstage_core::fsx::failpoint;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::world::*;

const QUEST_PARALLEL: &str = r#"
[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "proton"
target = "/srv/games/quest/Quest.exe"
compat_tool = "proton_experimental"
prefix_mode = "parallel"
"#;

const QUEST_RENAMED: &str = r#"
[[game]]
id = "sample-quest"
name = "Sample Quest II"
kind = "proton"
target = "/srv/games/quest/Quest.exe"
compat_tool = "proton_experimental"
prefix_mode = "parallel"
"#;

/// One line of R-GAM-21: the world after the rename, then what the carry
/// of example-game must leave.
struct Case {
    clause: &'static str,
    /// Config after the rename (example-game renamed in every case).
    after: String,
    /// Changes the world after the rename, before the carry.
    setup: fn(&Fix, u32),
    /// The own prefix sits at the new appid afterwards.
    moved: bool,
    /// The record names the new appid afterwards (else the old one).
    recorded_new: bool,
    /// A line of the report holds this text ("" for no line).
    line: &'static str,
}

fn mode(after: &str, mode: &str) -> String {
    after.replace("prefix_mode = \"parallel\"", mode)
}

#[test]
fn test_carry_table() {
    covers!(
        "R-GAM-21", "R-PFX-05", "F-GAM-10", "F-SAV-11", "T-GAM-12", "T-GAM-13", "T-GAM-14",
        "T-GAM-15"
    );
    let cases = vec![
        Case {
            clause: "a parallel proton prefix of its own moves",
            after: RENAMED.to_owned(),
            setup: |_, _| {},
            moved: true,
            recorded_new: true,
            line: "Proton prefix moved to the new shortcut id: Example Game Deluxe",
        },
        Case {
            clause: "only parallel proton: a shared game records only",
            after: mode(RENAMED, "prefix_mode = \"shared\""),
            setup: |_, _| {},
            moved: false,
            recorded_new: true,
            line: "",
        },
        Case {
            clause: "only without an env prefix",
            after: RENAMED.replace(
                "prefix_mode = \"parallel\"",
                "prefix_mode = \"parallel\"\nenv = { STEAM_COMPAT_DATA_PATH = \"/srv/pfx/example\" }",
            ),
            setup: |_, _| {},
            moved: false,
            recorded_new: true,
            line: "",
        },
        Case {
            clause: "no move when the old appid is a listed game's left out of this start",
            after: format!(
                "{RENAMED}\n[[game]]\nid = \"example-old\"\nname = \"Example Game\"\n\
                 kind = \"proton\"\ntarget = \"/srv/games/example/Example.exe\"\n\
                 compat_tool = \"GE-Proton9-20\"\nprefix_mode = \"parallel\"\n"
            ),
            setup: |_, _| {},
            moved: false,
            recorded_new: true,
            line: "",
        },
        Case {
            clause: "no move when the old folder is a listed backup",
            after: RENAMED.to_owned(),
            setup: |f, old| {
                let path = at(f, "stream-a", old);
                put(
                    &f.game_dir("example-game").join("backups.json"),
                    &json!([{"path": path.to_str().unwrap(), "sandbox": "stream-a",
                             "why": "not chosen", "size": 0, "measured": ""}])
                    .to_string(),
                );
            },
            moved: false,
            recorded_new: true,
            line: "",
        },
        Case {
            clause: "a non-empty entry at the new appid is kept, reported",
            after: RENAMED.to_owned(),
            setup: |f, _| {
                let new = f.p("stream-a", "example-game");
                put(&new.join("pfx/system.reg"), "steam made one");
            },
            moved: false,
            recorded_new: true,
            line: "already exists",
        },
        Case {
            clause: "an empty folder at the new appid is replaced",
            after: RENAMED.to_owned(),
            setup: |f, _| fs::create_dir_all(f.p("stream-a", "example-game")).unwrap(),
            moved: true,
            recorded_new: true,
            line: "Proton prefix moved",
        },
        Case {
            clause: "a host process in the prefix defers, the record keeps the old appid",
            after: RENAMED.to_owned(),
            setup: |f, old| {
                let pfx = at(f, "stream-a", old).join("pfx");
                f.w.procs()
                    .add_complete(2001, "wine64")
                    .cmdline(["wine64", "C:\\game.exe"])
                    .environ([("WINEPREFIX", pfx.to_str().unwrap())]);
            },
            moved: false,
            recorded_new: false,
            line: "(pid 2001)",
        },
    ];
    for case in cases {
        let (f, old) = renamed_world(EXAMPLE, &case.after);
        (case.setup)(&f, old);
        let new = f.game("example-game").appid();
        assert_ne!(old, new);
        let report = run(&f, "stream-a", &["example-game"])
            .unwrap_or_else(|e| panic!("{}: {e:?}", case.clause));
        let lines = report.lines();
        let c = case.clause;
        assert_eq!(
            marker(&at(&f, "stream-a", new)).as_deref() == Some("own"),
            case.moved,
            "{c}: {lines:?}"
        );
        assert_eq!(exists(&at(&f, "stream-a", old)), !case.moved, "{c}");
        let want = if case.recorded_new { new } else { old };
        assert_eq!(record(&f, "stream-a")["example-game"], json!(want), "{c}");
        assert!(record(&f, "stream-a").get("~moving").is_none(), "{c}");
        if case.line.is_empty() {
            assert!(lines.is_empty(), "{c}: {lines:?}");
        } else {
            assert!(
                lines.iter().any(|l| l.contains(case.line)),
                "{c}: {lines:?}"
            );
        }
    }
}

#[test]
fn test_a_deferred_carry_moves_at_the_next_start() {
    covers!("T-GAM-15", "R-GAM-21");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let pfx = at(&f, "stream-a", old).join("pfx");
    f.w.procs()
        .add_complete(2001, "wine64")
        .cmdline(["wine64", "C:\\game.exe"])
        .environ([("WINEPREFIX", pfx.to_str().unwrap())]);
    run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(exists(&at(&f, "stream-a", old)));
    f.w.procs().remove(2001);
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert_eq!(report.moved, ["Example Game Deluxe"]);
    assert_eq!(
        marker(&f.p("stream-a", "example-game")).as_deref(),
        Some("own")
    );
}

#[test]
fn test_record_keeps_every_listed_id_and_drops_the_rest() {
    covers!("R-GAM-21", "T-GAM-12");
    let (f, old) = renamed_world(&format!("{EXAMPLE}{QUEST}"), &format!("{RENAMED}{QUEST}"));
    let mut rec = record(&f, "stream-a");
    rec["gone-game"] = json!(1234);
    rec["sample-quest"] = json!(5678);
    write_record(&f, "stream-a", &rec);
    // sample-quest is listed but not in this start (hidden or left out):
    // its appid stays as it was.
    run(&f, "stream-a", &["example-game"]).unwrap();
    let new = f.game("example-game").appid();
    assert_eq!(
        record(&f, "stream-a"),
        json!({"example-game": new, "sample-quest": 5678})
    );
    assert_ne!(old, new);
    // The bytes 0.10 writes: indent 1, keys sorted, a final newline.
    assert_eq!(
        fs::read_to_string(record_path(&f, "stream-a")).unwrap(),
        format!("{{\n \"example-game\": {new},\n \"sample-quest\": 5678\n}}\n")
    );
}

#[test]
fn test_unfinished_prefix_change_keeps_the_old_appid() {
    covers!("R-GAM-21", "R-PFX-02");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    put(
        &f.game_dir("example-game").join("switch.json"),
        "{\"op\": \"to_shared\", \"game\": \"example-game\", \"step\": \"move\"}",
    );
    let report = run(&f, "stream-a", &["example-game"]).unwrap();
    assert!(exists(&at(&f, "stream-a", old)));
    assert_eq!(record(&f, "stream-a")["example-game"], json!(old));
    assert!(
        report
            .lines()
            .iter()
            .any(|l| l.contains("moves at the next start")),
        "{:?}",
        report.lines()
    );
}

#[test]
fn test_a_failed_carry_keeps_the_record_of_the_moves_done() {
    covers!("T-GAM-18", "R-GAM-21");
    let before = format!("{EXAMPLE}{QUEST_PARALLEL}");
    let after = format!("{RENAMED}{QUEST_RENAMED}");
    let mut found = false;
    for n in 1.. {
        let f = fix(&before);
        make_prefix(&f.p("stream-a", "example-game"), "own");
        make_prefix(&f.p("stream-a", "sample-quest"), "quest");
        let (old_e, old_q) = (
            f.game("example-game").appid(),
            f.game("sample-quest").appid(),
        );
        run(&f, "stream-a", &["example-game", "sample-quest"]).unwrap();
        f.write_config(&after);
        failpoint::arm(n);
        let got = run(&f, "stream-a", &["example-game", "sample-quest"]);
        let fired = !failpoint::pending();
        failpoint::disarm();
        if !fired {
            got.unwrap();
            break;
        }
        let (new_e, new_q) = (
            f.game("example-game").appid(),
            f.game("sample-quest").appid(),
        );
        // Every prefix is in one place.
        assert_eq!(
            exists(&at(&f, "stream-a", old_e)),
            !exists(&at(&f, "stream-a", new_e)),
            "step {n}"
        );
        assert_eq!(
            exists(&at(&f, "stream-a", old_q)),
            !exists(&at(&f, "stream-a", new_q)),
            "step {n}"
        );
        let rec = record(&f, "stream-a");
        if got.is_err()
            && marker(&at(&f, "stream-a", new_e)).as_deref() == Some("own")
            && exists(&at(&f, "stream-a", old_q))
            && rec.get("~moving").is_none()
        {
            // The quest's rename failed: the start stops, example-game's
            // move stays recorded, the quest keeps its old appid.
            assert_eq!(rec["example-game"], json!(new_e), "step {n}");
            assert_eq!(rec["sample-quest"], json!(old_q), "step {n}");
            found = true;
        }
        // The next start finishes both.
        run(&f, "stream-a", &["example-game", "sample-quest"]).unwrap();
        assert_eq!(marker(&at(&f, "stream-a", new_e)).as_deref(), Some("own"));
        assert_eq!(marker(&at(&f, "stream-a", new_q)).as_deref(), Some("quest"));
        assert_eq!(
            record(&f, "stream-a"),
            json!({"example-game": new_e, "sample-quest": new_q})
        );
    }
    assert!(found, "no step failed the second rename alone");
}

#[test]
fn test_interrupted_carry_resumes_from_the_journal() {
    covers!("R-PFX-05", "T-SAV-20", "F-SAV-11", "R-GAM-21");
    for n in 1.. {
        let (f, old) = renamed_world(EXAMPLE, RENAMED);
        plant_vault(&f, "stream-a", &root(old), &root(old));
        let new = f.game("example-game").appid();
        failpoint::arm(n);
        let got = run(&f, "stream-a", &["example-game"]);
        let fired = !failpoint::pending();
        failpoint::disarm();
        // Never a third place, never identities ahead of the folder.
        let moved = marker(&at(&f, "stream-a", new)).as_deref() == Some("own");
        assert_eq!(exists(&at(&f, "stream-a", old)), !moved, "step {n}");
        if !moved {
            assert_eq!(identities(&f, "stream-a").0, under(&root(old)), "step {n}");
        }
        if fired {
            run(&f, "stream-a", &["example-game"]).unwrap();
        } else {
            got.unwrap();
        }
        assert_eq!(
            marker(&at(&f, "stream-a", new)).as_deref(),
            Some("own"),
            "step {n}"
        );
        assert_eq!(
            record(&f, "stream-a"),
            json!({"example-game": new}),
            "step {n}"
        );
        assert_eq!(
            identities(&f, "stream-a"),
            (under(&root(new)), under(&root(new))),
            "step {n}"
        );
        if !fired {
            break;
        }
    }
}

/// What a kill right before the rename leaves: the move under way on
/// disk, the record still on the old appid.
#[test]
fn test_the_move_under_way_is_on_disk_before_the_rename() {
    covers!("R-PFX-05");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    let path = record_path(&f, "stream-a");
    let seen = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let probe = seen.clone();
    failpoint::set_hook(move |name, _| {
        if name == "carry rename" {
            *probe.borrow_mut() = fs::read_to_string(&path).unwrap();
        }
    });
    let got = run(&f, "stream-a", &["example-game"]);
    failpoint::disarm();
    got.unwrap();
    let rec: Value = serde_json::from_str(&seen.borrow()).unwrap();
    let entry = &rec["~moving"]["example-game"];
    assert_eq!(entry[0], json!(old), "{rec}");
    assert_eq!(entry[1], json!(new), "{rec}");
    assert_eq!(entry[2], json!(ino(&at(&f, "stream-a", new))), "{rec}");
    assert_eq!(rec["example-game"], json!(old), "{rec}");
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
}

#[test]
fn test_a_record_that_does_not_read_holds_the_carry() {
    covers!("R-GAM-21", "F-GAM-10");
    for as_folder in [false, true] {
        let (f, old) = renamed_world(EXAMPLE, RENAMED);
        let record = record_path(&f, "stream-a");
        fs::remove_file(&record).unwrap();
        if as_folder {
            fs::create_dir(&record).unwrap();
        } else {
            fs::write(&record, "{ not json").unwrap();
        }
        let report = run(&f, "stream-a", &["example-game"]).unwrap();
        assert!(report.moved.is_empty());
        assert!(
            report.lines().iter().any(|l| l.contains("does not read")),
            "{:?}",
            report.lines()
        );
        assert_eq!(marker(&at(&f, "stream-a", old)).as_deref(), Some("own"));
        assert!(!exists(&f.p("stream-a", "example-game")));
        if !as_folder {
            assert_eq!(fs::read_to_string(&record).unwrap(), "{ not json");
        }
    }
}

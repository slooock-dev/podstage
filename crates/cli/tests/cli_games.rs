//! `podstage game` as a process: the built binary against a scratch
//! install.

use std::fs;
use std::path::Path;

use podstage_proto::api::GameList;
use podstage_testkit::covers;
use serde_json::json;

#[path = "cli_games/actions.rs"]
mod actions;
#[path = "cli_games/edits.rs"]
mod edits;
#[path = "cli_games/from.rs"]
mod from;
#[path = "cli_games/scratch.rs"]
mod scratch;

use scratch::Scratch;

#[test]
fn test_add_by_hand_prints_and_writes() {
    covers!("F-GCL-02", "F-CLI-25");
    let s = Scratch::new(&["stream-a"]);
    let out = s.add("Example Game", "example");
    assert_eq!(
        out,
        "Added 'example-game' to stream-a.\nApplied at the next session start.\n"
    );
    let target = s.text("games/demo/run.sh");
    let out = s.ok(&[
        "game",
        "add",
        "stream-a",
        "--name",
        "Demo Racer",
        "--kind",
        "native",
        "--target",
        &target,
        "--args",
        "-novid",
        "--env",
        "A=1",
        "--autostart",
    ]);
    assert!(out.contains("Added 'demo-racer' to stream-a."), "{out}");
    let games = s.list();
    assert_eq!(games[1]["args"], "-novid");
    assert_eq!(games[1]["env"]["A"], "1");
    assert_eq!(games[1]["appears_in"][0]["autostart"], true);
}

#[test]
fn test_list_table_and_json_contract() {
    covers!("F-GCL-01");
    let s = Scratch::new(&["stream-a"]);
    assert_eq!(s.ok(&["game", "list"]), "No non-Steam games.\n");
    s.add("Example Game", "example");
    let out = s.ok(&["game", "list"]);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("ID"), "{out}");
    assert!(!lines[0].contains("APPEARS IN"), "{out}");
    assert!(lines[1].starts_with("example-game"), "{out}");
    assert!(lines[1].contains(" - "), "no prefix: {out}");
    let _: GameList = serde_json::from_str(&s.ok(&["game", "list", "--json"])).unwrap();
}

/// A game whose start file is gone is left out of a session for that
/// reason alone: the list says it once, with one sandbox and with two.
#[test]
fn test_list_says_a_missing_start_file_once() {
    covers!("F-GCL-01");
    for (names, line) in [
        (&["stream-a"][..], "path missing"),
        (
            &["stream-a", "stream-b"][..],
            "stream-a (path missing), stream-b (path missing)",
        ),
    ] {
        let s = Scratch::new(names);
        s.add("Example Game", "example");
        std::fs::remove_file(s.path("games/example/run.sh")).unwrap();
        let out = s.ok(&["game", "list"]);
        assert!(out.contains(line), "{out}");
        assert!(!out.contains("left out"), "{out}");
    }
}

#[test]
fn test_list_two_sandboxes_marks_and_filter() {
    covers!("F-GCL-01", "F-GCL-06");
    let s = Scratch::new(&["stream-a", "stream-b"]);
    s.add("Example Game", "example");
    s.add("Demo Racer", "demo");
    let out = s.ok(&["game", "hide", "stream-b", "demo-racer"]);
    assert_eq!(
        out,
        "Hidden in 'stream-b'; applied at the next session start.\n"
    );
    let out = s.ok(&["game", "list"]);
    assert!(out.lines().next().unwrap().contains("APPEARS IN"), "{out}");
    assert!(out.contains("stream-a, stream-b"), "{out}");
    let filtered = s.ok(&["game", "list", "stream-b"]);
    assert!(!filtered.contains("demo-racer"), "{filtered}");
    let out = s.ok(&["game", "show", "stream-b", "demo-racer"]);
    assert_eq!(
        out,
        "Shown in 'stream-b'; applied at the next session start.\n"
    );
    assert_eq!(
        s.fails(&["game", "list", "stream-c"], 1),
        "podstage: not_found: no sandbox stream-c\n"
    );
}

#[test]
fn test_refusal_prints_code_and_detail_and_exits_1() {
    covers!("F-GCL-10", "F-GCL-06");
    let s = Scratch::new(&["stream-a"]);
    s.add("Example Game", "example");
    let err = s.fails(&["game", "hide", "stream-a", "example-game"], 1);
    assert_eq!(
        err,
        "podstage: last_sandbox: Example Game appears only in stream-a; remove it instead\n"
    );
    assert_eq!(
        s.fails(&["game", "edit", "nothing", "--name", "x"], 1),
        "podstage: not_found: no game nothing\n"
    );
    assert!(
        s.fails(&["game", "detach", "example-game"], 1)
            .starts_with("podstage: not_in_place: ")
    );
    assert!(
        s.fails(&["game", "update-from-source", "example-game"], 1)
            .starts_with("podstage: no_source: ")
    );
}

#[test]
fn test_usage_errors_exit_2() {
    covers!("F-GCL-10", "F-GCL-03", "F-GCL-05");
    let s = Scratch::new(&["stream-a"]);
    s.add("Example Game", "example");
    let before = s.config();
    for args in [
        &["game"][..],
        &["game", "copy", "x"],
        &["game", "scan"],
        &["game", "takeover", "stream-a"],
        &["game", "add", "--name", "x"],
        &[
            "game", "add", "--pick", "1", "--name", "x", "--target", "/x",
        ],
        &["game", "add", "--from", "scan", "--target", "/x"],
        &["game", "add", "--from", "scan", "--dry-run"],
        &["game", "add", "--from", "nothing"],
        &["game", "edit", "example-game", "--from", "stream-a"],
        &["game", "edit", "example-game", "--keep-sync"],
        &["game", "edit", "example-game", "--prefix", "/srv/x"],
        &[
            "game",
            "edit",
            "example-game",
            "--prefix",
            "shared",
            "--name",
            "y",
        ],
        &["game", "edit", "example-game", "--env", "novalue"],
        &["game", "backups", "example-game", "drop", "1"],
        &["game", "backups", "example-game", "--yes"],
        &["game", "saves", "example-game", "resolve"],
        &["game", "saves", "example-game", "status", "--keep", "host"],
        &["game", "own", "example-game", "path"],
    ] {
        s.fails(args, 2);
    }
    assert_eq!(s.config(), before, "a usage error writes nothing");
}

#[test]
fn test_edit_sends_only_changes() {
    covers!("F-GCL-04");
    let s = Scratch::new(&["stream-a"]);
    s.add("Example Game", "example");
    // Nothing changes: no write, no line.
    assert_eq!(
        s.ok(&["game", "edit", "example-game", "--name", "Example Game"]),
        ""
    );
    let extra = s.text("games/demo");
    let out = s.ok(&[
        "game",
        "edit",
        "stream-a",
        "example-game",
        "--name",
        "Sample Quest",
        "--mount",
        &extra,
        "--env",
        "A=1",
        "--env",
        "B=2",
        "--host-lock",
        "quest",
    ]);
    assert!(
        out.ends_with("Applied at the next session start.\n"),
        "{out}"
    );
    assert!(out.contains("The shortcut id changes"), "{out}");
    let game = &s.list()[0];
    assert_eq!(game["name"], "Sample Quest");
    assert_eq!(game["mounts"], json!([extra]));
    assert_eq!(game["host_lock"], "quest");
    s.ok(&[
        "game",
        "edit",
        "example-game",
        "--unset-env",
        "A",
        "--unmount",
        &extra,
    ]);
    let game = &s.list()[0];
    assert_eq!(game["env"], json!({"B": "2"}));
    assert_eq!(game["mounts"], json!([]));
    let out = s.ok(&["game", "edit", "example-game", "--autostart"]);
    assert_eq!(out, "Applied at the next session start.\n");
    assert_eq!(s.list()[0]["appears_in"][0]["autostart"], true);
}

#[test]
fn test_autostart_needs_a_sandbox_and_names_the_moved_game() {
    covers!("F-GCL-04");
    let s = Scratch::new(&["stream-a", "stream-b"]);
    s.add("Example Game", "example");
    s.add("Demo Racer", "demo");
    let err = s.fails(&["game", "edit", "example-game", "--autostart"], 2);
    assert!(err.contains("--autostart needs the sandbox"), "{err}");
    s.ok(&["game", "edit", "stream-a", "example-game", "--autostart"]);
    let out = s.ok(&["game", "edit", "stream-a", "demo-racer", "--autostart"]);
    assert!(
        out.contains("'Example Game' no longer starts with the session."),
        "{out}"
    );
    s.ok(&["game", "hide", "stream-b", "demo-racer"]);
    let err = s.fails(
        &["game", "edit", "stream-b", "demo-racer", "--autostart"],
        1,
    );
    assert_eq!(
        err,
        "podstage: not saved: 'Demo Racer' is not shown in stream-b\n"
    );
}

#[test]
fn test_keep_sync_is_a_question() {
    covers!("F-GCL-05", "F-GCL-10");
    let s = Scratch::new(&["stream-a"]);
    let target = s.text("games/example/run.sh");
    let host = s.text("games/example/saves");
    s.ok(&[
        "game",
        "add",
        "--name",
        "Example Game",
        "--target",
        &target,
        "--save",
        &host,
    ]);
    let err = s.fails(&["game", "edit", "example-game", "--prefix", "parallel"], 2);
    assert!(err.contains("not switched: "), "{err}");
    s.ok(&[
        "game",
        "edit",
        "example-game",
        "--prefix",
        "parallel",
        "--keep-sync",
    ]);
    assert_eq!(s.list()[0]["prefix_mode"], "parallel");
}

#[test]
fn test_remove_needs_yes_for_two_sandboxes() {
    covers!("F-GCL-06");
    let s = Scratch::new(&["stream-a", "stream-b"]);
    s.add("Example Game", "example");
    let err = s.fails(&["game", "remove", "example-game"], 2);
    assert_eq!(
        err,
        "podstage: Example Game appears in 2 sandboxes; add --yes\n"
    );
    let out = s.ok(&["game", "remove", "example-game", "--yes"]);
    assert_eq!(out, "Applied at the next session start.\n");
    assert!(s.list().is_empty());
}

#[test]
fn test_leftover_and_adopt_data() {
    covers!("F-GCL-02", "F-CLI-25");
    let s = Scratch::new(&["stream-a"]);
    assert_eq!(s.ok(&["game", "leftover"]), "No leftover data.\n");
    s.put("data/podstage/saves/stream-a/sample-quest/log.txt", "x\n");
    let out = s.ok(&["game", "leftover"]);
    assert!(out.contains("sample-quest"), "{out}");
    let target = s.text("games/example/run.sh");
    let args = [
        "game",
        "add",
        "--name",
        "Sample Quest",
        "--kind",
        "native",
        "--target",
        &target,
        "--id",
        "sample-quest",
    ];
    assert!(s.fails(&args, 1).starts_with("podstage: id_has_data: "));
    let mut adopt = args.to_vec();
    adopt.push("--adopt-data");
    assert!(s.ok(&adopt).contains("Added 'sample-quest'"));
}

#[test]
fn test_backups_list_and_delete_refusals() {
    covers!("F-GCL-07");
    let s = Scratch::new(&["stream-a"]);
    s.add("Example Game", "example");
    assert_eq!(
        s.ok(&["game", "backups", "example-game"]),
        "No backups of 'example-game'.\n"
    );
    let folder = s.text("data/podstage/games/example-game/old-prefix");
    s.put("data/podstage/games/example-game/old-prefix/a", "x");
    s.put(
        "data/podstage/games/example-game/backups.json",
        &json!([{"path": folder, "sandbox": "stream-a", "why": "switch"}]).to_string(),
    );
    let out = s.ok(&["game", "backups", "example-game"]);
    assert!(out.contains(&format!("0: {folder}")), "{out}");
    assert!(out.contains("[stream-a]"), "{out}");
    assert_eq!(
        s.fails(&["game", "backups", "example-game", "delete", "4"], 1),
        "podstage: no backup 4 of 'example-game'\n"
    );
    let err = s.fails(&["game", "backups", "example-game", "delete", "0"], 2);
    assert_eq!(
        err,
        "podstage: deleting a backup needs --yes (no terminal to ask on)\n"
    );
    assert!(Path::new(&folder).exists());
}

#[test]
fn test_own_copies() {
    covers!("F-GCL-08");
    let s = Scratch::new(&["stream-a", "stream-b"]);
    s.add("Example Game", "example");
    let folder = s.text("games/shared");
    s.put("games/shared/settings.ini", "a=1\n");
    let file = s.text("games/shared/settings.ini");
    s.ok(&[
        "game",
        "edit",
        "example-game",
        "--mount",
        &format!("{folder}:rw"),
        "--own",
        &file,
    ]);
    let err = s.fails(&["game", "own", "example-game"], 2);
    assert!(err.contains("own copies are per sandbox"), "{err}");
    let out = s.ok(&["game", "own", "stream-a", "example-game"]);
    assert!(out.contains("settings.ini"), "{out}");
    assert!(out.contains("[not copied yet]"), "{out}");
    let copy = s.ok(&["game", "own", "stream-a", "example-game", "path", "1"]);
    assert_eq!(fs::read_to_string(copy.trim_end()).unwrap(), "a=1\n");
    s.put("games/shared/settings.ini", "a=2\n");
    s.ok(&["game", "own", "stream-a", "example-game", "path", "1"]);
    assert_eq!(fs::read_to_string(copy.trim_end()).unwrap(), "a=1\n");
    let out = s.ok(&["game", "own", "stream-a", "example-game", "reset", "1"]);
    assert!(out.starts_with("Copied "), "{out}");
    assert_eq!(fs::read_to_string(copy.trim_end()).unwrap(), "a=2\n");
    assert_eq!(
        s.fails(
            &["game", "own", "stream-a", "example-game", "reset", "5"],
            1
        ),
        "podstage: no own file 5 in 'example-game'\n"
    );
    let err = s.fails(&["game", "own", "example-game", "nope"], 2);
    assert!(err.contains("'nope' is no action"), "{err}");
    s.ok(&["game", "hide", "stream-b", "example-game"]);
    let out = s.ok(&["game", "own", "stream-b", "example-game"]);
    assert!(out.contains("settings.ini"), "{out}");
    for action in ["path", "reset"] {
        let args = ["game", "own", "stream-b", "example-game", action, "1"];
        let err = s.fails(&args, 1);
        assert!(err.starts_with("podstage: not_found: "), "{err}");
    }
    assert!(!s.path("data/podstage/own/stream-b").exists());
    let out = s.ok(&["game", "edit", "example-game", "--unown", &file]);
    assert!(out.contains("Removed the own copy of "), "{out}");
}

#[test]
fn test_saves_status_and_commands() {
    covers!("F-GCL-08", "F-GCL-10", "F-SAV-13");
    let s = Scratch::new(&["stream-a", "stream-b"]);
    s.add("Example Game", "example");
    assert_eq!(s.ok(&["game", "saves"]).trim(), "No game syncs saves.");
    let host = s.text("games/example/saves");
    s.put("games/example/saves/a.sav", "1");
    s.ok(&[
        "game",
        "edit",
        "example-game",
        "--save",
        &format!("{host}=${{SANDBOX_HOME}}/saves"),
    ]);
    let out = s.ok(&["game", "saves"]);
    assert_eq!(
        out.lines().collect::<Vec<_>>(),
        [
            "Example Game (example-game) in 'stream-a': waiting, last sync never, snapshots: 0",
            "Example Game (example-game) in 'stream-b': waiting, last sync never, snapshots: 0",
        ]
    );
    let err = s.fails(&["game", "saves", "--keep", "host"], 2);
    assert!(err.contains("--keep does not apply to the list"), "{err}");
    let err = s.fails(&["game", "saves", "example-game"], 2);
    assert!(err.contains("keeps its saves per sandbox"), "{err}");
    let out = s.ok(&["game", "saves", "stream-a", "example-game"]);
    assert!(
        out.starts_with("Example Game (example-game) in 'stream-a': new, last sync never"),
        "{out}"
    );
    assert!(out.contains(&format!("1: {host} -> ")), "{out}");
    assert!(
        s.fails(&["game", "saves", "stream-a", "example-game", "sync"], 1)
            .starts_with("podstage: save_refused: ")
    );
    assert!(
        s.fails(
            &[
                "game",
                "saves",
                "stream-a",
                "example-game",
                "resolve",
                "--keep",
                "host"
            ],
            1
        )
        .starts_with("podstage: save_refused: ")
    );
    s.ok(&["game", "edit", "example-game", "--unsave", &host]);
    let out = s.ok(&["game", "saves", "stream-a", "example-game", "status"]);
    assert!(out.contains("no save folders configured"), "{out}");
}

#[test]
fn test_saves_scan_of_a_host_prefix_adds_a_pair() {
    covers!("F-GCL-08");
    let s = Scratch::new(&["stream-a"]);
    s.add("Example Game", "example");
    s.put(
        "home/pfx/drive_c/users/steamuser/Saved Games/Example/slot.sav",
        "1",
    );
    let prefix = s.text("home/pfx");
    let args = ["game", "saves", "example-game", "scan", "--prefix", &prefix];
    let out = s.ok(&args);
    assert!(out.contains("1: "), "{out}");
    assert!(out.contains("1 files"), "{out}");
    let mut pick = args.to_vec();
    pick.extend(["--pick", "1"]);
    let out = s.ok(&pick);
    assert!(out.starts_with("Added "), "{out}");
    assert_eq!(s.list()[0]["saves"].as_array().unwrap().len(), 1);
}

#[test]
fn test_cli_works_without_the_service() {
    covers!("F-CLI-25");
    let s = Scratch::new(&["stream-a"]);
    s.add("Example Game", "example");
    assert!(s.ok(&["game", "list"]).contains("example-game"));
    assert!(!s.path("runtime/podstage-api-dev").exists());
}

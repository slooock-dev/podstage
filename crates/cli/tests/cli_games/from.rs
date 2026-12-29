//! `game add --from` as a process: the scan and the Heroic rows.

use podstage_testkit::covers;
use serde_json::json;

use crate::scratch::Scratch;

#[test]
fn test_scan_folders_and_add_from_scan() {
    covers!("F-GCL-03", "F-GCL-08");
    let s = Scratch::new(&["stream-a"]);
    let err = s.fails(&["game", "add", "--from", "scan"], 1);
    assert!(err.contains("No folders to scan"), "{err}");
    s.put("home/Games/Example Game/Example Game.exe", "MZ");
    s.ok(&["game", "dirs", "add", "~/Games"]);
    assert_eq!(s.ok(&["game", "dirs", "list"]), "  ~/Games\n");
    let out = s.ok(&["game", "add", "--from", "scan"]);
    assert!(out.contains("1  Example Game"), "{out}");
    assert!(
        out.ends_with("Add with: podstage game add --from scan --pick <nr>...\n"),
        "{out}"
    );
    assert_eq!(
        s.fails(&["game", "add", "--from", "scan", "--pick", "9"], 1),
        "podstage: no candidate 9\n"
    );
    let out = s.ok(&["game", "add", "--from", "scan", "--pick", "1"]);
    assert!(
        out.starts_with("added 1: Example Game as 'example-game'"),
        "{out}"
    );
    assert!(
        out.ends_with("Applied at the next session start.\n"),
        "{out}"
    );
    let again = s.run(&["game", "add", "--from", "scan", "--pick", "1"]);
    assert_eq!(again.status.code(), Some(1), "{again:?}");
    let err = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(err.contains("skipped 1 (Example Game): "), "{err}");
    let removed = s.ok(&["game", "dirs", "remove", "~/Games"]);
    assert_eq!(removed, "Removed ~/Games from the scanned folders.\n");
    assert_eq!(s.ok(&["game", "dirs", "list"]), "");
    assert_eq!(
        s.fails(&["game", "dirs", "remove", "~/Games"], 1),
        "podstage: not_found: ~/Games is not in the list\n"
    );
}

/// A Heroic sideload of Sample Quest, never run on the desktop.
pub(crate) fn heroic(s: &Scratch) {
    s.put("home/games/quest/Quest.exe", "MZ");
    let exe = s.text("home/games/quest/Quest.exe");
    s.put("home/games/prefix-quest/drive_c/x", "");
    let prefix = s.text("home/games/prefix-quest");
    s.put(
        "home/.config/heroic/sideload_apps/library.json",
        &json!({"games": [{"app_name": "side1", "title": "Sample Quest",
                           "install": {"executable": exe, "platform": "Windows"}}]})
        .to_string(),
    );
    s.put(
        "home/.config/heroic/GamesConfig/side1.json",
        &json!({"side1": {"winePrefix": prefix,
                          "wineVersion": {"bin": "/opt/wine/bin/wine", "type": "wine"}}})
        .to_string(),
    );
}

#[test]
fn test_source_list_and_dry_run() {
    covers!("F-GCL-03");
    let s = Scratch::new(&["stream-a"]);
    heroic(&s);
    let out = s.ok(&["game", "add", "--from", "heroic"]);
    assert!(out.contains("1  Sample Quest"), "{out}");
    assert!(
        out.contains("Add with: podstage game add --from heroic --pick <nr>..."),
        "{out}"
    );
    let before = s.config();
    let out = s.ok(&[
        "game",
        "add",
        "--from",
        "heroic",
        "sample quest",
        "--dry-run",
    ]);
    assert!(out.contains("[[game]]"), "{out}");
    assert!(out.contains("id = \"sample-quest\""), "{out}");
    assert_eq!(s.config(), before, "a dry run writes nothing");
    let err = s.fails(&["game", "add", "--from", "heroic", "nothing"], 1);
    assert!(err.contains("no heroic game \"nothing\""), "{err}");
    let out = s.ok(&["game", "add", "--from", "heroic", "1"]);
    assert!(
        out.contains("Added 'Sample Quest' as 'sample-quest'."),
        "{out}"
    );
    assert!(out.contains("copying the desktop's prefix"), "{out}");
}

#[test]
fn test_save_pair_picks_save_folders_of_a_wine_runner_row() {
    covers!("F-GCL-03", "F-SAV-08");
    let s = Scratch::new(&["stream-a"]);
    heroic(&s);
    let user = "home/games/prefix-quest/drive_c/users/player";
    s.put(
        &format!("{user}/Documents/My Games/Sample Quest/s.sav"),
        "x",
    );
    s.put(&format!("{user}/AppData/Roaming/Sample Quest/c.cfg"), "x");
    let docs = "Documents/My Games/Sample Quest";
    let out = s.ok(&["game", "add", "--from", "heroic"]);
    assert!(
        out.contains("save folders: ") && out.contains(docs),
        "{out}"
    );
    let add = ["game", "add", "--from", "heroic", "1"];
    let with = |more: &[&'static str]| [&add[..], more].concat();
    let before = s.config();
    let out = s.ok(&with(&["--dry-run"]));
    assert!(out.contains("--save-pair") && out.contains(docs), "{out}");
    let err = s.fails(&with(&["--save-pair", "Documents/Other"]), 1);
    assert!(
        err.contains("no save folder") && err.contains(docs),
        "{err}"
    );
    let err = s.fails(&with(&["--save-pair", "x", "--save-found"]), 2);
    assert!(err.contains("--save-pair or --save-found"), "{err}");
    let err = s.fails(&with(&["--save-pair", "x", "--prefix", "desktop"]), 2);
    assert!(err.contains("--save-pair goes with"), "{err}");
    let err = s.fails(&["game", "add", "--from", "scan", "--save-pair", "x"], 2);
    assert!(err.contains("heroic or lutris"), "{err}");
    let err = s.fails(
        &[
            "game",
            "add",
            "--name",
            "A",
            "--target",
            "b",
            "--save-pair",
            "x",
        ],
        2,
    );
    assert!(err.contains("--save-pair goes with --from"), "{err}");
    // Without a candidate the flag would be ignored and the rows listed.
    let err = s.fails(&["game", "add", "--from", "heroic", "--save-pair", "x"], 2);
    assert!(err.contains("--save-pair goes with one candidate"), "{err}");
    assert_eq!(s.config(), before);
    // The host folder by its absolute path, as the listing shows it with ~.
    let absolute = s.text(&format!("{user}/{docs}"));
    let dry = [&add[..], &["--dry-run", "--save-pair", absolute.as_str()]].concat();
    let out = s.ok(&dry);
    assert!(out.contains(docs), "{out}");

    s.ok(&with(&["--save-pair", "Documents/My Games/Sample Quest"]));
    let saves = s.list()[0]["saves"].clone();
    assert_eq!(saves.as_array().map(Vec::len), Some(1), "{saves}");
    assert_eq!(
        saves[0]["sandbox"],
        "${PREFIX}/drive_c/users/steamuser/Documents/My Games/Sample Quest"
    );
    let host = saves[0]["host"].as_str().unwrap_or_default();
    assert!(host.ends_with(docs), "{saves}");
}

//! `game edit` flags and `game add --from` refusals.

use std::fs;

use podstage_testkit::covers;
use serde_json::json;

use crate::from::heroic;
use crate::scratch::Scratch;

/// A Windows game added by hand, and a folder that serves as its prefix.
fn windows_game(s: &Scratch) -> String {
    s.put("games/example/Example.exe", "MZ");
    s.put("prefix/pfx/system.reg", "x");
    let target = s.text("games/example/Example.exe");
    s.ok(&[
        "game",
        "add",
        "--name",
        "Example Game",
        "--kind",
        "proton",
        "--compat-tool",
        "proton_experimental",
        "--target",
        &target,
    ]);
    s.text("prefix")
}

/// Writes `mode` as the prefix mode of the one stored game, without the
/// prefix change a running edit would ask for.
fn stored_as(s: &Scratch, mode: &str) {
    let config = s.config();
    let line = "prefix_mode = \"parallel\"";
    assert!(config.contains(line), "{config}");
    s.put(
        "config/podstage/podstage.toml",
        &config.replace(line, &format!("prefix_mode = \"{mode}\"")),
    );
}

#[test]
fn test_no_shared_prefix_returns_to_the_stored_base() {
    covers!("F-GCL-04");
    for mode in ["parallel", "shared"] {
        let s = Scratch::new(&["stream-a"]);
        let prefix = windows_game(&s);
        stored_as(&s, mode);
        s.ok(&[
            "game",
            "edit",
            "example-game",
            "--shared-prefix",
            &prefix,
            "--library-rw",
        ]);
        assert_eq!(s.list()[0]["prefix_mode"], "desktop");
        let out = s.ok(&["game", "edit", "example-game", "--no-shared-prefix"]);
        assert!(
            out.contains(&format!(
                "Left the desktop's prefix; the game uses the {mode} prefix now."
            )),
            "{out}"
        );
        assert_eq!(s.list()[0]["prefix_mode"], mode);
    }
}

#[test]
fn test_save_found_goes_with_a_shared_prefix_only() {
    covers!("F-GCL-03");
    let s = Scratch::new(&["stream-a"]);
    heroic(&s);
    // A row whose default is the desktop's prefix: Proton, with a `pfx`.
    s.put(
        "home/.local/share/Steam/compatibilitytools.d/GE-Proton9-20/proton",
        "#!/bin/sh\n",
    );
    s.put("home/games/prefix-quest/pfx/system.reg", "x");
    s.put(
        "home/.config/heroic/GamesConfig/side1.json",
        &json!({"side1": {
            "winePrefix": s.text("home/games/prefix-quest"),
            "wineVersion": {"type": "proton", "bin": s.text(
                "home/.local/share/Steam/compatibilitytools.d/GE-Proton9-20/proton")},
        }})
        .to_string(),
    );
    let before = s.config();
    for more in [&["--prefix", "desktop"][..], &[]] {
        let mut args = vec!["game", "add", "--from", "heroic", "1", "--save-found"];
        args.extend(more);
        let err = s.fails(&args, 2);
        assert!(err.contains("--save-found goes with"), "{err}");
    }
    assert_eq!(s.config(), before);
}

#[test]
fn test_a_name_two_rows_share_asks_for_the_number() {
    covers!("F-GCL-03");
    let s = Scratch::new(&["stream-a"]);
    heroic(&s);
    let exe = s.text("home/games/quest/Quest.exe");
    let settings = fs::read_to_string(s.path("home/.config/heroic/GamesConfig/side1.json"))
        .unwrap()
        .replace("side1", "side2");
    s.put("home/.config/heroic/GamesConfig/side2.json", &settings);
    s.put(
        "home/.config/heroic/sideload_apps/library.json",
        &json!({"games": [
            {"app_name": "side1", "title": "Sample Quest",
             "install": {"executable": exe, "platform": "Windows"}},
            {"app_name": "side2", "title": "Sample Quest",
             "install": {"executable": exe, "platform": "Windows"}},
        ]})
        .to_string(),
    );
    let err = s.fails(
        &[
            "game",
            "add",
            "--from",
            "heroic",
            "Sample Quest",
            "--dry-run",
        ],
        1,
    );
    assert!(
        err.contains("2 heroic games are named \"Sample Quest\": pick one by number"),
        "{err}"
    );
    let out = s.ok(&[
        "game",
        "add",
        "--from",
        "heroic",
        "heroic:sideload:side2",
        "--dry-run",
    ]);
    assert!(
        out.contains("source_ref = \"heroic:sideload:side2\""),
        "{out}"
    );
}

#[test]
fn test_appears_in_and_clear_proton_change() {
    covers!("F-GCL-04");
    let s = Scratch::new(&["stream-a", "stream-b"]);
    windows_game(&s);
    stored_as(&s, "shared");
    s.ok(&["game", "edit", "example-game", "--appears-in", "stream-a"]);
    let sandboxes: Vec<_> = s.list()[0]["appears_in"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["sandbox"].clone())
        .collect();
    assert_eq!(sandboxes, [json!("stream-a")]);

    let mark = "data/podstage/games/example-game/proton-change";
    s.put(
        mark,
        &json!({"from": "a", "to": "b", "sandbox": "stream-a", "older": false,
                "at": "2001-02-03T04:05:06+00:00", "dismissed": false})
        .to_string(),
    );
    assert!(s.ok(&["game", "list"]).contains("Proton changed"));
    s.ok(&["game", "edit", "example-game", "--clear-proton-change"]);
    assert!(!s.ok(&["game", "list"]).contains("Proton changed"));
}

#[test]
fn test_removing_what_the_game_does_not_have_is_refused() {
    covers!("F-GCL-04");
    let s = Scratch::new(&["stream-a"]);
    s.add("Example Game", "example");
    let before = s.config();
    for args in [["--unset-env", "NOPE"], ["--unmount", "/srv/nope"]] {
        s.fails(&["game", "edit", "example-game", args[0], args[1]], 1);
    }
    assert_eq!(s.config(), before);
}

//! The verbs that move or delete prefixes and saves, each through to its
//! effect.

use std::fs;
use std::path::Path;

use podstage_core::games::model::shortcut_appid;
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::from::heroic;
use super::scratch::Scratch;

const APPLIED: &str = "Applied at the next session start.\n";

/// A proton game `Sample Quest` with prefix mode `mode`.
fn add_quest(s: &Scratch, mode: &[&str]) {
    s.put("home/games/quest/Quest.exe", "MZ");
    let target = s.text("home/games/quest/Quest.exe");
    let mut args = vec![
        "game",
        "add",
        "--name",
        "Sample Quest",
        "--kind",
        "proton",
        "--target",
        &target,
        "--compat-tool",
        "GE-Proton9-20",
    ];
    args.extend(mode);
    s.ok(&args);
}

fn game(s: &Scratch) -> Value {
    s.list()[0].clone()
}

/// A Wine prefix in `dir` whose `system.reg` holds `marker`.
fn make_prefix(dir: &Path, marker: &str) {
    fs::create_dir_all(dir.join("pfx/drive_c")).unwrap();
    fs::write(dir.join("pfx/system.reg"), marker).unwrap();
    fs::write(dir.join("version"), "1700000000 proton-9.0-1\n").unwrap();
}

fn marker(dir: &Path) -> String {
    fs::read_to_string(dir.join("pfx/system.reg")).unwrap()
}

/// Sample Quest in `parallel` mode with a prefix in each of the three
/// sandboxes.
fn three_prefixes(s: &Scratch) {
    add_quest(s, &[]);
    let exe = format!("\"{}\"", s.text("home/games/quest/Quest.exe"));
    let appid = shortcut_appid(&exe, "Sample Quest");
    let at = |sid: &str| {
        s.path(&format!(
            "data/podstage/homes/{sid}/.local/share/Steam/steamapps/compatdata/{appid}"
        ))
    };
    for sid in ["stream-a", "stream-b", "stream-c"] {
        make_prefix(&at(sid), &format!("from {sid}"));
    }
}

#[test]
fn test_switch_to_shared_then_backups_delete() {
    covers!("F-GCL-05", "F-GCL-07");
    let s = Scratch::new(&["stream-a", "stream-b", "stream-c"]);
    three_prefixes(&s);
    s.ok(&["game", "edit", "sample-quest", "--prefix", "shared"]);
    assert_eq!(game(&s)["prefix_mode"], "shared");
    let shared = s.path("data/podstage/games/sample-quest/prefix");
    assert!(marker(&shared).starts_with("from stream-"));
    let backups = || -> Vec<String> {
        let text = fs::read_to_string(s.path("data/podstage/games/sample-quest/backups.json"));
        let list: Vec<Value> = serde_json::from_str(&text.unwrap()).unwrap();
        list.iter()
            .map(|b| b["path"].as_str().unwrap().to_owned())
            .collect()
    };
    let before = backups();
    assert_eq!(before.len(), 2, "{before:?}");
    let out = s.ok(&["game", "backups", "sample-quest", "delete", "1", "--yes"]);
    assert!(out.contains(&before[1]), "{out}");
    assert!(!Path::new(&before[1]).exists(), "the named one is gone");
    assert!(Path::new(&before[0]).exists(), "the other one stays");
    assert_eq!(backups(), before[..1]);
}

#[test]
fn test_remove_delete_prefix() {
    covers!("F-GCL-06");
    let s = Scratch::new(&["stream-a"]);
    add_quest(&s, &[]);
    s.put(
        "data/podstage/games/sample-quest/prefix/pfx/system.reg",
        "x",
    );
    s.put("data/podstage/saves/_shared/sample-quest/log.txt", "x\n");
    s.session("stream-a");
    let args = ["game", "remove", "sample-quest", "--delete-prefix"];
    let err = s.fails(&args, 1);
    assert!(err.starts_with("podstage: session_running: "), "{err}");
    assert_eq!(s.list().len(), 1, "refused: the entry stays");
    let prefix = s.path("data/podstage/games/sample-quest/prefix");
    assert!(prefix.exists());
    fs::remove_file(s.path("ps.json")).unwrap();
    let out = s.ok(&args);
    assert!(out.contains(APPLIED), "{out}");
    assert!(out.contains("Deleted its shared prefix"), "{out}");
    assert!(s.list().is_empty());
    assert!(!prefix.exists());
    assert!(!s.path("data/podstage/saves/_shared/sample-quest").exists());
}

#[test]
fn test_detach_copies_the_desktop_prefix() {
    covers!("F-GCL-05");
    let s = Scratch::new(&["stream-a"]);
    add_quest(&s, &[]);
    let desktop = s.path("home/desktop/compatdata/4242");
    make_prefix(&desktop, "the desktop's");
    let stored = format!(
        "prefix_mode = \"desktop\"\nprefix_path = \"{}\"",
        s.text("home/desktop/compatdata/4242")
    );
    let config = s.config().replace("prefix_mode = \"parallel\"", &stored);
    s.put("config/podstage/podstage.toml", &config);
    assert_eq!(game(&s)["prefix_mode"], "desktop");
    s.ok(&["game", "detach", "sample-quest"]);
    assert_eq!(game(&s)["prefix_mode"], "shared");
    let shared = s.path("data/podstage/games/sample-quest/prefix");
    assert_eq!(marker(&shared), "the desktop's");
    assert_eq!(marker(&desktop), "the desktop's");
}

#[test]
fn test_update_from_source_apply() {
    covers!("F-GCL-04");
    let s = Scratch::new(&["stream-a"]);
    heroic(&s);
    s.ok(&["game", "add", "--from", "heroic", "1"]);
    let old = s.text("home/games/quest/Quest.exe");
    let new = s.text("home/games/quest/Quest2.exe");
    s.put("home/games/quest/Quest2.exe", "MZ");
    let library = "home/.config/heroic/sideload_apps/library.json";
    s.put(
        library,
        &json!({"games": [{"app_name": "side1", "title": "Sample Quest",
                           "install": {"executable": new, "platform": "Windows"}}]})
        .to_string(),
    );
    let out = s.ok(&["game", "update-from-source", "sample-quest"]);
    assert!(out.contains("Quest2.exe"), "{out}");
    assert_eq!(game(&s)["target"], old.as_str(), "only --apply writes");
    s.ok(&["game", "update-from-source", "sample-quest", "--apply"]);
    assert_eq!(game(&s)["target"], new.as_str());
}

/// A save pair and one snapshot of the host side in the vault of
/// `stream-a`; returns the snapshot's name.
fn with_snapshot(s: &Scratch) -> &'static str {
    const SNAPSHOT: &str = "20270115T080000Z-host-pre";
    s.add("Example Game", "example");
    let host = s.text("games/example/saves");
    s.put("games/example/saves/a.sav", "1");
    s.ok(&[
        "game",
        "edit",
        "example-game",
        "--save",
        &format!("{host}=${{SANDBOX_HOME}}/saves"),
    ]);
    s.put(
        &format!("data/podstage/saves/stream-a/example-game/snapshots/{SNAPSHOT}/x"),
        "x",
    );
    SNAPSHOT
}

#[test]
fn test_saves_restore_and_commands_in_a_running_session() {
    covers!("F-GCL-08", "F-GCL-10");
    let s = Scratch::new(&["stream-a"]);
    let snapshot = with_snapshot(&s);
    let restore = ["game", "saves", "example-game", "restore", snapshot];
    assert_eq!(
        s.fails(&restore, 1),
        "podstage: save_refused: the session is not running; start the session first\n"
    );
    s.session("stream-a");
    let gone = ["game", "saves", "example-game", "restore", "nothing"];
    assert!(s.fails(&gone, 1).starts_with("podstage: not_found: "));
    assert!(s.execs().is_empty(), "{:?}", s.execs());
    let out = s.ok(&restore);
    assert!(out.contains("engine ran"), "{out}");
    let vault = s.text("data/podstage/saves/stream-a/example-game");
    let last = s.execs().pop().unwrap();
    assert!(
        last.ends_with(&format!("saves restore {vault} {snapshot}")),
        "{last}"
    );
    assert!(last.contains(" podstage-dev-stream-a "), "{last}");
    let before = s.execs().len();
    s.ok(&["game", "saves", "example-game", "sync"]);
    let execs = s.execs();
    assert!(execs.len() > before, "{execs:?}");
    assert!(
        execs.last().unwrap().contains("saves reconcile"),
        "{execs:?}"
    );
}

//! A game whose start file is not on the host any more: the start leaves it
//! out and starts everything else, keeps all it holds of the game, and has
//! it again as it was once the file is back.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::sandbox::compat;
use podstage_core::session::lifecycle;
use podstage_testkit::{Chmod, covers};

use super::scene::*;
use super::start::native;

const SENTENCE: &str =
    "not installed on the host; a drive mounted later counts from the next session start";
const SHORTCUTS: &str = ".local/share/Steam/userdata";

/// The launcher record of `id` in stream-a's games list.
fn listed(s: &Scene, id: &str) -> serde_json::Value {
    let list = s.games_json("stream-a");
    let games = list["games"].as_array().unwrap();
    games.iter().find(|g| g["id"] == id).unwrap().clone()
}

/// The bytes of the one `shortcuts.vdf` of stream-a.
fn shortcuts(s: &Scene) -> Vec<u8> {
    let users = s.home("stream-a").join(SHORTCUTS);
    let files: Vec<PathBuf> = fs::read_dir(users)
        .unwrap()
        .map(|e| e.unwrap().path().join("config/shortcuts.vdf"))
        .filter(|p| p.is_file())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    fs::read(&files[0]).unwrap()
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

/// Starts stream-a, and stops it after `look`.
fn session<T>(s: &Scene, look: impl FnOnce(&Scene) -> T) -> T {
    let started = s.start("stream-a").unwrap();
    let seen = look(s);
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    s.w.advance(std::time::Duration::from_secs(60));
    seen
}

/// The words of the last run that name `path`.
fn naming(s: &Scene, path: &Path) -> Vec<String> {
    let path = path.to_str().unwrap();
    let args = s.last_run();
    args.into_iter().filter(|a| a.contains(path)).collect()
}

/// A Windows game on a drive, with saves, an own copy, a prefix with a
/// backup list and the autostart, beside a game that stays.
#[test]
fn test_a_game_gone_from_the_host_is_left_out_and_comes_back_as_it_was() {
    covers!("R-RUN-02", "R-GAM-03", "R-GAM-20", "F-GAM-15");
    let s = bare(12000);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    let root = s.root();
    let drive = root.join("games/racer");
    let exe = drive.join("racer.exe");
    put(&exe, b"MZ");
    let conf = root.join("conf/racer");
    put(conf.join("settings.ini"), b"desktop");
    let saves = root.join("host-saves/racer");
    put(saves.join("slot.sav"), b"host");
    let games = format!(
        "{}\n[[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"proton\"\n\
         target = \"{}\"\nprefix_mode = \"shared\"\nproton_drift_ok = true\n\
         mounts = [\"{}:rw\"]\nown_files = [\"{}\"]\n\
         [[game.saves]]\nhost = \"{}\"\nsandbox = \"${{PREFIX}}/drive_c/saves\"\n",
        native(&root, "example-game", "Example Game", "example"),
        exe.display(),
        conf.display(),
        conf.join("settings.ini").display(),
        saves.display()
    );
    s.config_with("steam = true\nautostart_game = \"demo-racer\"", "", &games);
    let data = s.ctx.paths.games_dir().join("demo-racer");
    put(data.join("prefix/pfx/user.reg"), b"prefix");
    put(data.join("backups.json"), b"[]\n");
    s.runs();
    // The final save reconcile of a stop.
    s.w.run().on("podman", ["exec"]).ok("");

    // There: listed, mounted, started by the session.
    let vault = session(&s, |s| {
        assert_eq!(s.games_json("stream-a")["autostart"], "demo-racer");
        assert_eq!(listed(s, "demo-racer")["reason"], "");
        assert!(!naming(s, &drive).is_empty());
        listed(s, "demo-racer")["vault"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    assert!(!vault.is_empty());
    let before = shortcuts(&s);
    assert!(holds(&before, "Demo Racer"));
    // A Proton picked in the sandbox Steam, as its menu writes it.
    let appid = before
        .windows(7)
        .rposition(|w| w == b"\x02appid\0")
        .map(|at| u32::from_le_bytes(before[at + 7..at + 11].try_into().unwrap()))
        .unwrap();
    let home = s.home("stream-a");
    put(
        home.join(".local/share/Steam/compatibilitytools.d/GE-Proton9-20/proton"),
        b"",
    );
    let picked = BTreeMap::from([(appid, "GE-Proton9-20".to_owned())]);
    compat::set_mappings(&home, &picked, &BTreeSet::new()).unwrap();
    let kept = [
        data.clone(),
        PathBuf::from(&vault),
        s.ctx.paths.own_dir(),
        saves.clone(),
        conf.clone(),
    ];
    let state = || kept.iter().map(|p| s.w.tree(p)).collect::<Vec<_>>();
    let held = state();

    // Gone: left out of everything, the other game starts, nothing podstage
    // holds of it changes.
    fs::rename(&drive, root.join("unmounted")).unwrap();
    session(&s, |s| {
        assert_eq!(s.record("stream-a").unwrap().kept, ["example-game"]);
        let gone = listed(s, "demo-racer");
        assert_eq!(gone["reason"], SENTENCE);
        assert_eq!(gone["startable"], false);
        assert_eq!(gone["startable_nosteam"], false);
        // A code an older image does not know would cost it the whole list.
        assert_eq!(gone["reason_code"], "");
        assert_eq!(gone["vault"], "");
        assert_eq!(s.games_json("stream-a")["autostart"], "");
        assert_eq!(listed(s, "example-game")["reason"], "");
        assert!(!naming(s, &root.join("games/example")).is_empty());
        for path in [&drive, &conf, &data, Path::new(&vault), &saves] {
            assert_eq!(naming(s, path), Vec::<String>::new());
        }
        let stub = home.join(".local/share/podstage/launchers/demo-racer.sh");
        assert!(!stub.exists());
    });
    assert!(!holds(&shortcuts(&s), "Demo Racer"));
    assert_eq!(state(), held);

    // Back: the same shortcut with the same id and the Proton picked for
    // it, and the autostart.
    fs::rename(root.join("unmounted"), &drive).unwrap();
    session(&s, |s| {
        assert_eq!(s.games_json("stream-a")["autostart"], "demo-racer");
        assert_eq!(listed(s, "demo-racer")["reason"], "");
        assert_eq!(listed(s, "demo-racer")["vault"], vault);
        assert!(!naming(s, &drive).is_empty());
    });
    assert_eq!(shortcuts(&s), before);
    assert_eq!(
        compat::mapped_tools(&home).unwrap().get(&appid).unwrap(),
        "GE-Proton9-20"
    );
}

/// A folder that cannot be looked at says nothing about the file in it.
#[test]
fn test_an_unreadable_folder_leaves_no_game_out() {
    covers!("R-RUN-02", "R-GAM-03");
    let s = scene(12600);
    let root = s.root();
    let games = format!(
        "{}{}",
        native(&root, "example-game", "Example Game", "example"),
        native(&root, "demo-racer", "Demo Racer", "locked/racer")
    );
    s.config_with("autostart_game = \"demo-racer\"", "", &games);
    s.runs();
    let shut = Chmod::set(&root.join("games/locked"), 0o000);
    s.start("stream-a").unwrap();
    drop(shut);
    let kept = s.record("stream-a").unwrap().kept;
    assert_eq!(kept, ["example-game", "demo-racer"]);
    assert_eq!(listed(&s, "demo-racer")["reason"], "");
    assert_eq!(s.games_json("stream-a")["autostart"], "demo-racer");
}

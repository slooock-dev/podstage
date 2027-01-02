//! The start file of a scan row and the links its start needs (F-SRC-05,
//! F-GAC-15): without the folder such a link leads to, the start ends in a
//! session with "No such file or directory". An add shares it, or the row
//! says why not.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::ops::games;
use podstage_core::run::Caller;
use podstage_proto::api::SourceScan;
use podstage_testkit::{covers, script};
use serde_json::{Value, json};

use super::common::*;

const SHARED: &str =
    "Sessions get {folder} as well, read-only: the start needs it through the link {link}.";
const NEEDS: &str = "The start needs the link {link} to {target}, which is missing in the session. \
                     After adding, enter {folder} under 'Folders in the session' in the editor, or \
                     replace the link with a copy.";
const NEEDS_COPY: &str = "The start needs the link {link} to {target}, which is missing in the \
                          session. Replace the link with a copy.";
const NEEDS_DEVICE: &str = "The start needs the link {link}, which leads to a place missing in the \
                            session. Add the game on the PC itself, which shares that place as \
                            well, or replace the link with a copy.";

struct Folders {
    f: Fix,
    home: PathBuf,
    game: PathBuf,
}

/// `~/Games/Example_Game` as the one scanned game folder, with two
/// sandboxes and `config` after them.
fn folders(config: &str) -> Folders {
    let f = fix(&format!("{GAME_DIRS}{config}"));
    let home = f.ctx().paths.home.clone().unwrap();
    let game = home.join("Games/Example_Game");
    fs::create_dir_all(&game).unwrap();
    Folders { f, home, game }
}

impl Folders {
    /// The one row of the scan as `caller` reads it.
    fn row(&self, caller: Caller) -> Value {
        let rows = games::source_rows(&self.f.ctx(), caller, "scan", SourceScan::default())
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 1, "{rows:?}");
        serde_json::to_value(&rows[0]).unwrap()
    }

    /// Its warnings, `[]` when the answer leaves them out.
    fn warnings(&self) -> Value {
        let row = self.row(local());
        row.get("warnings").cloned().unwrap_or(json!([]))
    }

    /// The folders the row shares along, by its entry and by its notes.
    fn shared(&self) -> Vec<String> {
        let row = self.row(local());
        let notes: Vec<&str> = row["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["key"] == SHARED)
            .map(|n| n["params"]["folder"].as_str().unwrap())
            .collect();
        let mounts = row["entry"]["mounts"].as_array();
        let mounts: Vec<&str> = mounts
            .into_iter()
            .flatten()
            .map(|m| m.as_str().unwrap())
            // The game's own, for a start file deeper in it.
            .filter(|m| *m != "~/Games/Example_Game")
            .collect();
        assert_eq!(notes, mounts, "{row}");
        notes.into_iter().map(str::to_owned).collect()
    }

    /// Adds the row as `caller`: the stored entry.
    fn add(&self, caller: Caller) -> podstage_core::config::RawGame {
        let r#ref = self.row(local())["ref"].clone();
        let items = json!({"items": [{"source": "scan", "ref": r#ref}]});
        let items = serde_json::from_value(items).unwrap();
        let out = games::batch_add(&self.f.ctx(), caller, items, &Quiet).unwrap();
        assert_eq!(out.added_items.len(), 1, "{out:?}");
        raw(&self.f, out.added_items[0].id.as_str())
    }

    fn link(&self, to: impl AsRef<Path>, name: &str) {
        let at = self.game.join(name);
        let _ = fs::remove_file(&at);
        symlink(to, at).unwrap();
    }

    fn start(&self, text: &str) {
        script(&self.game.join("start.sh"), text);
    }
}

fn note(key: &str, params: Value) -> Value {
    json!({"key": key, "params": params, "nested": {}})
}

#[test]
fn test_the_folder_behind_a_link_the_start_needs_is_shared() {
    covers!("F-SRC-05", "F-GAC-15");
    let d = folders("");
    let build = d.home.join("Projects/demo/release");
    script(&build.join("game"), "#!/bin/sh\n");
    script(&d.game.join("bin/game"), "#!/bin/sh\n");
    d.start("#!/bin/sh\nexec \"$(dirname \"$0\")/build/game\" \"$@\"\n");
    d.link(&build, "build");
    let release = "~/Projects/demo/release";
    assert_eq!(
        (d.shared(), d.warnings()),
        (vec![release.into()], json!([]))
    );
    assert_eq!(
        d.row(local())["note"],
        format!(
            "Sessions get {release} as well, read-only: the start needs it through the link build."
        )
    );
    // The same link to a place inside the folder, absolute and relative.
    for inside in [d.game.join("bin"), "bin".into()] {
        d.link(inside, "build");
        assert_eq!((d.shared(), d.warnings()), (vec![], json!([])));
    }
    // A link to a file shares its folder.
    d.start("#!/bin/sh\ncd \"$(dirname \"$0\")\"\n./build\n");
    d.link(build.join("game"), "build");
    assert_eq!(
        (d.shared(), d.warnings()),
        (vec![release.into()], json!([]))
    );
    // Through a place outside and back in: the session needs that place.
    symlink(d.game.join("bin/game"), d.home.join("Projects/way")).unwrap();
    d.link(d.home.join("Projects/way"), "build");
    assert_eq!(d.shared(), ["~/Projects"]);
    // Through one place to the next.
    let way = d.home.join("Shelf/way");
    fs::create_dir_all(way.parent().unwrap()).unwrap();
    symlink(build.join("game"), &way).unwrap();
    d.link(&way, "build");
    assert_eq!(
        (d.shared(), d.warnings()),
        (vec!["~/Shelf".into(), release.into()], json!([]))
    );
    assert_eq!(d.add(local()).mounts, ["~/Shelf", release]);
    // The script names another file, or the link in a comment only.
    d.start("#!/bin/sh\n# not ./build\nexec ./bin/game\n");
    assert_eq!((d.shared(), d.warnings()), (vec![], json!([])));
}

/// Keys and sign-ins lie in hidden folders, and a session may have set the
/// link.
#[test]
fn test_a_folder_that_is_not_shared_by_itself_is_named() {
    covers!("F-SRC-05", "F-GAC-15");
    let d = folders("");
    d.start("#!/bin/sh\n./build\n");
    let sandbox = d.f.ctx().paths.default_sandbox_root().join("stream-a");
    // A plain name for a hidden place.
    fs::create_dir_all(d.home.join(".keys")).unwrap();
    fs::create_dir_all(d.home.join("Shelf")).unwrap();
    symlink(d.home.join(".keys"), d.home.join("Shelf/keys")).unwrap();
    for (place, shown) in [
        (d.home.join(".keys"), "~/.keys"),
        (d.home.join("Projects/.git/demo"), "~/Projects/.git/demo"),
        (d.home.join("Projects/gone"), "~/Projects/gone"),
        (sandbox.join("demo"), ""),
        (d.home.join("Shelf/keys"), "~/Shelf/keys"),
    ] {
        if !place.ends_with("gone") {
            script(&place.join("game"), "#!/bin/sh\n");
        }
        let to = if place.ends_with("keys") {
            place.clone()
        } else {
            place.join("game")
        };
        d.link(to, "build");
        assert_eq!(d.shared(), [""; 0], "{shown}");
        let got = d.warnings();
        assert_eq!(got[0]["key"], NEEDS, "{got}");
        if !shown.is_empty() {
            assert_eq!(got[0]["params"]["folder"], shown, "{got}");
        }
        assert_eq!(got.as_array().unwrap().len(), 1, "{got}");
    }
}

#[test]
fn test_an_add_by_a_device_shares_no_folder() {
    covers!("F-GAC-15", "F-DEV-07");
    let d = folders("");
    let build = d.home.join("Projects/demo/release");
    script(&build.join("game"), "#!/bin/sh\n");
    d.start("#!/bin/sh\n./build/game\n");
    d.link(&build, "build");
    assert_eq!(d.add(device()).mounts, [""; 0]);
}

/// By hand too: a new game, and one whose start file changes.
#[test]
fn test_a_typed_start_file_shares_the_folders_behind_its_links() {
    covers!("F-GAC-02", "F-GAC-03", "F-DEV-07");
    let d = folders("");
    for name in ["one", "two"] {
        let place = d.home.join("Projects").join(name);
        script(&place.join("game"), "#!/bin/sh\n");
        script(
            &d.game.join(format!("{name}.sh")),
            format!("#!/bin/sh\n./{name}-build/game\n"),
        );
        d.link(&place, &format!("{name}-build"));
    }
    let entry = |name: &str, mounts: Value| {
        new(
            json!({"name": "Example Game", "kind": "native", "mounts": mounts,
            "target": format!("~/Games/Example_Game/{name}.sh")}),
        )
    };
    let ctx = d.f.ctx();
    let added = games::add(&ctx, local(), entry("one", json!(["~/Music"]))).unwrap();
    let id = added.game.id;
    assert_eq!(added.game.mounts, ["~/Music", "~/Projects/one"]);
    // Taken away again it stays away, until the start file changes.
    let save = |caller: Caller, mut v: Value| {
        v["confirm"] = json!(["new_shortcut_id"]);
        games::save(&ctx, caller, &id, patch(v))
            .unwrap()
            .game
            .mounts
    };
    assert_eq!(save(local(), json!({"mounts": ["~/Music"]})), ["~/Music"]);
    assert_eq!(save(local(), json!({"name": "Another"})), ["~/Music"]);
    let two = json!({"target": "~/Games/Example_Game/two.sh"});
    assert_eq!(save(device(), two.clone()), ["~/Music"]);
    save(
        local(),
        json!({"target": "~/Games/Example_Game/one.sh", "mounts": []}),
    );
    assert_eq!(save(local(), two), ["~/Projects/one", "~/Projects/two"]);
    // A folder that holds it is enough.
    let held = games::add(&ctx, local(), entry("one", json!(["~/Projects:rw"]))).unwrap();
    assert_eq!(held.game.mounts, ["~/Projects:rw"]);
}

#[test]
fn test_a_link_into_a_folder_every_session_mounts_is_no_warning() {
    covers!("F-SRC-05", "F-GAC-15");
    let one = |extra_a: &str, extra_b: &str| {
        let d = folders("");
        let sandbox = |name: &str, port: u16, extra: &str| {
            format!(
                "[[sandbox]]\nname = \"{name}\"\nport_base = {port}\nextra_mounts = [{extra}]\n"
            )
        };
        d.f.w.config(&format!(
            "schema = 1\n{GAME_DIRS}\n{}{}",
            sandbox("stream-a", 47989, extra_a),
            sandbox("stream-b", 48289, extra_b)
        ));
        script(&d.home.join("Projects/demo/game"), "#!/bin/sh\n");
        d.link(d.home.join("Projects/demo/game"), "game");
        d.start("#!/bin/sh\n./game\n");
        d
    };
    let both = one("\"~/Projects/demo\"", "\"~/Projects:rw\"");
    assert_eq!((both.shared(), both.warnings()), (vec![], json!([])));
    // A sandbox without the folder is enough: a new game shows in each.
    let first = one("\"~/Projects/demo\"", "");
    assert_eq!(first.shared(), ["~/Projects/demo"]);
    // The host's Steam libraries are in every session.
    let steam = one("", "");
    let library = steam.home.join(".local/share/Steam");
    fs::create_dir_all(library.join("steamapps/common/Demo Racer")).unwrap();
    steam.link(library.join("steamapps/common/Demo Racer"), "game");
    assert_eq!(steam.warnings(), json!([]));
    // The session has a system of its own.
    steam.link("/usr/bin/env", "game");
    assert_eq!(steam.warnings(), json!([]));
}

#[test]
fn test_no_folder_is_offered_that_must_not_be_mounted() {
    covers!("F-SRC-05", "F-GAC-15", "F-DEV-07");
    let d = folders("");
    put(d.home.join("game.bin"), "x");
    d.link(d.home.join("game.bin"), "game");
    d.start("#!/bin/sh\n./game\n");
    // Its folder is the home itself.
    let params = json!({"link": "game", "target": "~/game.bin"});
    assert_eq!(d.warnings(), json!([note(NEEDS_COPY, params)]));
    // A device is not told where a link leads outside the game folders.
    let row = d.row(device());
    assert_eq!(
        row["warnings"],
        json!([note(NEEDS_DEVICE, json!({"link": "game"}))])
    );
    assert!(!row.to_string().contains("game.bin"), "{row}");
}

#[test]
fn test_a_start_file_behind_a_link_out_and_back() {
    covers!("F-SRC-05", "F-GAC-15");
    let d = folders("");
    script(&d.game.join("bin/run"), "exit 0\n");
    put(
        d.game.join("go.desktop"),
        format!("[Desktop Entry]\nExec={}/current/run\n", d.game.display()),
    );
    d.link("bin", "current");
    let row = d.row(local());
    assert_eq!(row["start_file"], "current/run", "{row}");
    assert_eq!(row["start_kind"], "desktop-entry");
    assert_eq!(d.warnings(), json!([]));
    symlink(d.game.join("bin"), d.home.join("way")).unwrap();
    d.link(d.home.join("way"), "current");
    assert_eq!(
        (d.shared(), d.warnings()),
        (vec!["~/way".into()], json!([]))
    );
}

#[test]
fn test_the_row_names_its_start_file_and_kind() {
    covers!("F-SRC-05", "F-GAC-15");
    let elf = b"\x7fELF\x02\x01\x01\0".to_vec();
    let appimage = [&elf[..], b"AI\x02 fixture"].concat();
    for (file, data, kind) in [
        ("start.sh", b"#!/bin/sh\n".to_vec(), "script"),
        (
            "bin/game.x86_64",
            [&elf[..], b"fixture"].concat(),
            "program",
        ),
        ("game", appimage, "appimage"),
        ("game/Example.exe", b"MZ".to_vec(), "windows-exe"),
    ] {
        let d = folders("");
        script(&d.game.join(file), &data);
        let row = d.row(local());
        assert_eq!(row["start_file"], file, "{row}");
        assert_eq!(row["start_kind"], kind, "{row}");
        assert_eq!(row.get("warnings"), None, "{row}");
    }
    // A record source has no game folder to name the file from.
    let d = folders("");
    let run = d.home.join("quest/run.sh");
    script(&run, "#!/bin/sh\n");
    put(
        d.home.join(".config/heroic/sideload_apps/library.json"),
        json!({"games": [{"app_name": "side1", "title": "Sample Quest",
            "install": {"executable": run, "platform": "linux"}}]})
        .to_string(),
    );
    let rows = games::source_rows(&d.f.ctx(), local(), "heroic", SourceScan::default()).unwrap();
    let row = serde_json::to_value(&rows.rows[0]).unwrap();
    assert_eq!(row.get("start_file"), None, "{row}");
    assert_eq!(row.get("start_kind"), None, "{row}");
}

//! The start file and the links a scan row warns of (F-SRC-05, F-GAC-15):
//! a start that needs a link out of the folders a session mounts ends
//! there with "No such file or directory".

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::ops::games;
use podstage_core::run::Caller;
use podstage_proto::api::SourceScan;
use podstage_testkit::{covers, script};
use serde_json::{Value, json};

use super::common::*;

const NEEDS: &str = "The start needs the link {link} to {target}, which is missing in the session. \
                     After adding, enter {folder} under 'Folders in the session' in the editor, or \
                     replace the link with a copy.";
const NEEDS_COPY: &str = "The start needs the link {link} to {target}, which is missing in the \
                          session. Replace the link with a copy.";
const NEEDS_DEVICE: &str = "The start needs the link {link}, which leads to a place missing in the \
                            session. Replace the link with a copy, or enter its folder on the host \
                            in the game's editor.";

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
fn test_a_start_script_through_a_link_out_of_the_folder_warns() {
    covers!("F-SRC-05", "F-GAC-15");
    let d = folders("");
    let build = d.home.join("Projects/demo/release");
    script(&build.join("game"), "#!/bin/sh\n");
    script(&d.game.join("bin/game"), "#!/bin/sh\n");
    d.start("#!/bin/sh\nexec \"$(dirname \"$0\")/build/game\" \"$@\"\n");
    d.link(&build, "build");
    let want = |target: &str, folder: &str| {
        let params = json!({"link": "build", "target": target, "folder": folder});
        json!([note(NEEDS, params)])
    };
    let release = "~/Projects/demo/release";
    assert_eq!(d.warnings(), want(release, release));
    // The same link to a place inside the folder, absolute and relative.
    d.link(d.game.join("bin"), "build");
    assert_eq!(d.warnings(), json!([]));
    d.link("bin", "build");
    assert_eq!(d.warnings(), json!([]));
    // A link to a file names the file and its folder.
    d.start("#!/bin/sh\ncd \"$(dirname \"$0\")\"\n./build\n");
    d.link(build.join("game"), "build");
    assert_eq!(d.warnings(), want("~/Projects/demo/release/game", release));
    // A place that is gone from the host too.
    d.link(d.home.join("Projects/gone/game"), "build");
    assert_eq!(
        d.warnings(),
        want("~/Projects/gone/game", "~/Projects/gone")
    );
    // Through a place outside and back in: the session has no such place.
    symlink(d.game.join("bin/game"), d.home.join("Projects/way")).unwrap();
    d.link(d.home.join("Projects/way"), "build");
    assert_eq!(d.warnings(), want("~/Projects/way", "~/Projects"));
    // The script names another file, or the link in a comment only.
    d.start("#!/bin/sh\n# not ./build\nexec ./bin/game\n");
    assert_eq!(d.warnings(), json!([]));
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
    assert_eq!(both.warnings(), json!([]));
    // A sandbox without the folder is enough: a new game shows in each.
    let first = one("\"~/Projects/demo\"", "");
    assert_eq!(first.warnings().as_array().unwrap().len(), 1);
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
fn test_the_warning_offers_no_folder_that_must_not_be_mounted() {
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
fn test_a_start_file_behind_a_link_out_and_back_warns() {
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
    let got = d.warnings();
    assert_eq!(got[0]["params"]["link"], "current", "{got}");
    assert_eq!(got[0]["params"]["target"], "~/way", "{got}");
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

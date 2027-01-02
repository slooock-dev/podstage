//! The start files a scan row offers (F-SRC-05, F-GAC-15, F-GAC-16): the
//! host lists what it finds in the folder, a batch names one of them.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use podstage_core::ops::games;
use podstage_proto::api::{BatchAdd, BatchResult, SourceScan};
use podstage_testkit::{covers, script};
use serde_json::{Value, json};

use super::common::*;

struct Folder {
    f: Fix,
    home: PathBuf,
    game: PathBuf,
}

/// `~/Games/Example_Game` as the one scanned game folder.
fn folder() -> Folder {
    let f = fix(GAME_DIRS);
    let home = f.ctx().paths.home.clone().unwrap();
    let game = home.join("Games/Example_Game");
    fs::create_dir_all(&game).unwrap();
    Folder { f, home, game }
}

impl Folder {
    fn row(&self) -> Value {
        let rows = games::source_rows(&self.f.ctx(), local(), "scan", SourceScan::default())
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 1, "{rows:?}");
        serde_json::to_value(&rows[0]).unwrap()
    }

    fn add(&self, target: &str) -> BatchResult {
        let req: BatchAdd = serde_json::from_value(json!({"items": [{"source": "scan",
            "ref": {"folder": "~/Games/Example_Game",
                "target": format!("~/Games/Example_Game/{target}")}}]}))
        .unwrap();
        games::batch_add(&self.f.ctx(), local(), req, &podstage_testkit::Quiet).unwrap()
    }
}

/// Every choice of `row`, as its start file.
fn files_of(row: &Value) -> Vec<&str> {
    row["start_choices"]
        .as_array()
        .map(|c| {
            c.iter()
                .map(|c| c["start_file"].as_str().unwrap())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn test_a_row_offers_the_start_files_of_its_folder_as_ranked() {
    covers!("F-SRC-05", "F-GAC-15");
    let d = folder();
    put(d.game.join("Example.exe"), "MZ, the larger exe");
    put(d.game.join("tools/Editor.exe"), "MZ");
    put(d.game.join("unins000.exe"), "MZ");
    script(&d.game.join("start.sh"), "#!/bin/sh\n./gone\n");
    symlink(d.home.join("Projects/demo/game"), d.game.join("gone")).unwrap();
    let row = d.row();
    assert_eq!(
        files_of(&row),
        ["Example.exe", "start.sh", "tools/Editor.exe"],
        "{row}"
    );
    let exe = &row["start_choices"][0];
    assert_eq!(exe["target"], row["ref"]["target"]);
    assert_eq!(exe["start_kind"], "windows-exe");
    assert_eq!(exe["kind"], "proton");
    assert_eq!(exe["prefix"], "shared");
    assert_eq!(exe["runs_with"], row["runs_with"]);
    assert_eq!(exe.get("warnings"), None, "{exe}");
    // The script is a Linux start: no prefix, its own link warning.
    let sh = &row["start_choices"][1];
    assert_eq!(sh["target"], "~/Games/Example_Game/start.sh");
    assert_eq!(sh["kind"], "native");
    assert_eq!(sh["prefix"], json!(null));
    assert_eq!(sh["runs_with"], "Linux");
    assert_eq!(sh["warnings"][0]["params"]["link"], "gone", "{sh}");
    assert_eq!(row.get("warnings"), None, "{row}");
}

#[test]
fn test_one_start_file_is_no_choice_and_the_choices_end_at_twenty() {
    covers!("F-SRC-05", "F-GAC-15");
    let d = folder();
    put(d.game.join("Example.exe"), "MZ");
    assert_eq!(d.row().get("start_choices"), None);
    for n in 0..25 {
        put(d.game.join(format!("tool{n:02}.exe")), "M");
    }
    let row = d.row();
    assert_eq!(files_of(&row).len(), 20, "{row}");
    assert_eq!(files_of(&row)[0], "Example.exe", "the larger one leads");
}

#[test]
fn test_a_chosen_start_file_is_added_as_the_host_finds_it() {
    covers!("F-GAC-15", "F-GAC-16");
    let d = folder();
    put(d.game.join("Example.exe"), "MZ, the larger exe");
    script(&d.game.join("linux/run.sh"), "#!/bin/sh\n");
    let out = d.add("linux/run.sh");
    assert_eq!(out.skipped, [], "{out:?}");
    let game = raw(&d.f, out.added_items[0].id.as_str());
    assert_eq!(game.target, "~/Games/Example_Game/linux/run.sh");
    assert_eq!(game.mounts, ["~/Games/Example_Game"]);
    assert_eq!(game.kind, podstage_core::config::GameKind::Native);
}

#[test]
fn test_a_start_file_that_is_gone_or_was_never_offered_is_refused() {
    covers!("F-GAC-15", "F-GAC-16");
    let d = folder();
    put(d.game.join("Example.exe"), "MZ, the larger exe");
    put(d.game.join("unins000.exe"), "MZ");
    put(d.game.join("readme.txt"), "x");
    put(d.home.join("other.exe"), "MZ");
    for n in 0..25 {
        put(d.game.join(format!("tool{n:02}.exe")), "M");
    }
    put(d.game.join("zz-last.exe"), "");
    let refused = |target: &str| {
        let out = d.add(target);
        assert_eq!(out.added_items, [], "{target}");
        out.skipped[0].code.as_str().to_owned()
    };
    // Never offered: an uninstaller, a text file, a file outside the folder
    // and one past the twenty.
    for target in [
        "unins000.exe",
        "readme.txt",
        "../../other.exe",
        "zz-last.exe",
    ] {
        assert_eq!(refused(target), "source_gone", "{target}");
    }
    // Offered, then gone.
    let row = d.row();
    assert!(files_of(&row).contains(&"tool00.exe"), "{row}");
    fs::remove_file(d.game.join("tool00.exe")).unwrap();
    assert_eq!(refused("tool00.exe"), "source_gone");
}

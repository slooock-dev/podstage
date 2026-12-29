//! The carry's world: the prefix tests' two sandboxes (`pfx::fix`), a
//! parallel proton game renamed between two starts, its vault and the
//! appid record.

#![allow(dead_code)] // each test module uses a part of it

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::error::Result;
use podstage_core::games::carry::{self, CarryReport};
use serde_json::{Value, json};

pub use crate::pfx::*;

/// Example Game after a rename: another shortcut appid, the same id.
pub const RENAMED: &str = r#"
[[game]]
id = "example-game"
name = "Example Game Deluxe"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "parallel"
"#;

pub const SAVE_DIR: &str = "drive_c/users/steamuser/Saved Games/Example";

/// The world with `before`, carried once in stream-a (the record takes
/// the appids), the own prefix of example-game made at its appid; then
/// the config is `after`. Returns the world and the old appid.
pub fn renamed_world(before: &str, after: &str) -> (Fix, u32) {
    let f = fix(before);
    let old = f.game("example-game").appid();
    make_prefix(&f.p("stream-a", "example-game"), "own");
    run(&f, "stream-a", &["example-game"]).unwrap();
    f.write_config(after);
    (f, old)
}

/// carry::run of the games `ids` in `sid`.
pub fn run(f: &Fix, sid_: &str, ids: &[&str]) -> Result<CarryReport> {
    let games: Vec<_> = ids.iter().map(|id| f.game(id)).collect();
    let refs: Vec<_> = games.iter().collect();
    carry::run(&f.ctx(), &sid(sid_), &refs)
}

pub fn compat(f: &Fix, sid_: &str) -> PathBuf {
    f.home(sid_).join(".local/share/Steam/steamapps/compatdata")
}

pub fn at(f: &Fix, sid_: &str, appid: u32) -> PathBuf {
    compat(f, sid_).join(appid.to_string())
}

pub fn record_path(f: &Fix, sid_: &str) -> PathBuf {
    f.home(sid_).join(".local/share/podstage/game-appids.json")
}

/// The appid record of `sid`, `{}` without one.
pub fn record(f: &Fix, sid_: &str) -> Value {
    fs::read_to_string(record_path(f, sid_))
        .map(|t| serde_json::from_str(&t).unwrap())
        .unwrap_or_else(|_| json!({}))
}

pub fn write_record(f: &Fix, sid_: &str, value: &Value) {
    put(&record_path(f, sid_), &format!("{value:#}\n"));
}

/// The session root identities name for the own prefix at `appid`.
pub fn root(appid: u32) -> String {
    format!("/home/player/.local/share/Steam/steamapps/compatdata/{appid}/pfx")
}

pub fn vault(f: &Fix, sid_: &str) -> PathBuf {
    f.data().join("saves").join(sid_).join("example-game")
}

/// A vault of example-game in `sid` whose agreed state names `state_root`
/// and whose one snapshot names `snap_root`.
pub fn plant_vault(f: &Fix, sid_: &str, state_root: &str, snap_root: &str) {
    let v = vault(f, sid_);
    let state = json!({
        "last_sync": 981173106.0,
        "pairs": {"0": {
            "identity": ["/srv/saves/example", format!("{state_root}/{SAVE_DIR}")],
            "manifest": {"save.dat": [1, 981086706000000000u64, "a"]},
            "status": "synced",
            "synced_at": 981173106.0
        }},
        "running": null
    });
    put(&v.join("state.json"), &format!("{state:#}"));
    let snap = v.join("snapshots/20000101T000000Z-host-sync");
    put(&snap.join("0/save.dat"), "a");
    put(
        &snap.join("0.json"),
        &json!({"identity": ["/srv/saves/example", format!("{snap_root}/{SAVE_DIR}")]}).to_string(),
    );
}

/// The session path of the agreed state's pair and of the snapshot's.
pub fn identities(f: &Fix, sid_: &str) -> (String, String) {
    let v = vault(f, sid_);
    let read =
        |p: &Path| -> Value { serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap() };
    let state = read(&v.join("state.json"));
    let snap = read(&v.join("snapshots/20000101T000000Z-host-sync/0.json"));
    (
        state["pairs"]["0"]["identity"][1]
            .as_str()
            .unwrap()
            .to_owned(),
        snap["identity"][1].as_str().unwrap().to_owned(),
    )
}

/// The identity path below `root`.
pub fn under(root_: &str) -> String {
    format!("{root_}/{SAVE_DIR}")
}

/// Every file of the compat folder `dir` and its `pfx` gets mtime `secs`.
pub fn set_times(dir: &Path, secs: u64) {
    for sub in [dir.to_path_buf(), dir.join("pfx")] {
        for e in fs::read_dir(&sub).unwrap().flatten() {
            if e.file_type().unwrap().is_file() {
                fs::File::options()
                    .write(true)
                    .open(e.path())
                    .unwrap()
                    .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
                    .unwrap();
            }
        }
    }
}

pub fn ino(path: &Path) -> u64 {
    std::os::unix::fs::MetadataExt::ino(&fs::symlink_metadata(path).unwrap())
}

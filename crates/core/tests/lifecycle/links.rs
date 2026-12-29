//! Links below a game folder at the start: a session may replace a
//! folder there with a link, so one that leads out of every game folder
//! leaves its game out, whoever added the entry; one between two game
//! folders is followed.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::ops::games;
use podstage_core::run::Caller;
use podstage_proto::api::{GameDelete, GameNew};
use podstage_proto::{DeviceId, GameId};
use podstage_testkit::covers;
use serde_json::json;

use crate::scene::*;

const SENTENCE: &str = "a link in a game folder leads out of the game folders: add its target as a game folder on the host";

fn device() -> Caller {
    Caller::Device(DeviceId::parse("0a1b2c3d").unwrap())
}

fn new(v: serde_json::Value) -> GameNew {
    serde_json::from_value(v).unwrap()
}

/// `app.game_dirs` set to `dirs`, below the sandboxes and before `games`.
fn game_dirs(dirs: &[&Path], games: &str) -> String {
    let list: Vec<String> = dirs
        .iter()
        .map(|d| format!("{:?}", d.to_str().unwrap()))
        .collect();
    format!("\n[app]\ngame_dirs = [{}]\n{games}", list.join(", "))
}

/// The sources of the last `podman run`'s `-v` options.
fn volumes(s: &Scene) -> Vec<PathBuf> {
    let args = s.last_run();
    args.windows(2)
        .filter(|w| w[0] == "-v")
        .map(|w| PathBuf::from(w[1].split(':').next().unwrap()))
        .collect()
}

/// The reason the games list of stream-a gives for `id`.
fn reason(s: &Scene, id: &str) -> String {
    let list = s.games_json("stream-a");
    let games = list["games"].as_array().unwrap();
    let game = games.iter().find(|g| g["id"] == id).unwrap();
    game["reason"].as_str().unwrap().to_owned()
}

fn native(id: &str, target: &Path, mount: &str) -> String {
    format!(
        "\n[[game]]\nid = \"{id}\"\nname = \"{id}\"\nkind = \"native\"\n\
         target = \"{}\"\nprefix_mode = \"none\"\nmounts = [\"{mount}\"]\n",
        target.display()
    )
}

#[test]
fn test_a_device_chain_through_a_planted_link_mounts_nothing_outside() {
    covers!("R-RUN-02", "F-DEV-07");
    let s = scene(24800);
    let home = s.ctx.paths.home.clone().unwrap();
    let games_dir = home.join("Games");
    let evil = games_dir.join("evil");
    fs::create_dir_all(&evil).unwrap();
    put(&home.join(".ssh/id_ed25519"), b"key");
    let target = games_dir.join("racer/run.sh");
    put(&target, b"#!/bin/sh\n");
    s.config_with("", "", &game_dirs(&[&games_dir], ""));
    // A device mounts a folder inside the game folders writable, and an
    // entry on a system target writes the whole game folder.
    let racer = json!({"name": "Demo Racer", "kind": "native", "target": target,
                       "mounts": [format!("{}:rw", evil.display())]});
    games::add(&s.ctx, device(), new(racer)).unwrap();
    let writer = json!({"name": "Sample Quest", "kind": "native", "target": "/usr/bin/sh",
                        "mounts": [format!("{}:rw", games_dir.display())]});
    games::add(&s.ctx, device(), new(writer)).unwrap();
    // A session of the writer replaces the folder with a link; the device
    // removes the writer, so no entry writes the game folder any more.
    fs::remove_dir(&evil).unwrap();
    symlink(home.join(".ssh"), &evil).unwrap();
    let quest = GameId::parse("sample-quest").unwrap();
    games::delete(&s.ctx, device(), &quest, GameDelete::default()).unwrap();
    s.runs();
    s.start("stream-a").unwrap();
    assert!(s.record("stream-a").unwrap().kept.is_empty());
    assert_eq!(reason(&s, "demo-racer"), SENTENCE);
    let mounted = volumes(&s);
    let ssh = home.join(".ssh");
    assert!(
        mounted
            .iter()
            .all(|v| !v.starts_with(&ssh) && !v.starts_with(&evil)),
        "{mounted:#?}"
    );
}

#[test]
fn test_an_outward_link_leaves_a_local_entry_out_too() {
    covers!("R-RUN-02");
    let s = scene(25400);
    let root = s.root();
    let games_dir = root.join("games");
    fs::create_dir_all(root.join("elsewhere/data")).unwrap();
    fs::create_dir_all(&games_dir).unwrap();
    symlink(root.join("elsewhere/data"), games_dir.join("data")).unwrap();
    let target = games_dir.join("example/run.sh");
    put(&target, b"#!/bin/sh\n");
    let data = games_dir.join("data");
    let entry = native("example-game", &target, data.to_str().unwrap());
    s.config_with("", "", &game_dirs(&[&games_dir], &entry));
    s.runs();
    s.start("stream-a").unwrap();
    assert!(s.record("stream-a").unwrap().kept.is_empty());
    assert_eq!(reason(&s, "example-game"), SENTENCE);
    let mounted = volumes(&s);
    let elsewhere = root.join("elsewhere");
    assert!(
        mounted
            .iter()
            .all(|v| !v.starts_with(&elsewhere) && !v.starts_with(&data)),
        "{mounted:#?}"
    );
}

#[test]
fn test_a_link_between_two_game_folders_is_followed() {
    covers!("R-RUN-02");
    let s = scene(26000);
    let root = s.root();
    let games_dir = root.join("games");
    let more = root.join("more");
    fs::create_dir_all(more.join("shared")).unwrap();
    fs::create_dir_all(&games_dir).unwrap();
    symlink(more.join("shared"), games_dir.join("shared")).unwrap();
    let target = games_dir.join("example/run.sh");
    put(&target, b"#!/bin/sh\n");
    let shared = format!("{}:rw", games_dir.join("shared").display());
    let entry = native("example-game", &target, &shared);
    s.config_with("", "", &game_dirs(&[&games_dir, &more], &entry));
    s.runs();
    s.start("stream-a").unwrap();
    assert_eq!(s.record("stream-a").unwrap().kept, ["example-game"]);
    assert_eq!(reason(&s, "example-game"), "");
}

//! The save routes: status, commands and the save folder candidates.

use std::fs;

use podstage_core::locks;
use podstage_core::saves::engine;
use podstage_core::saves::vault::Vault;
use podstage_proto::session_files::VaultPair;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::common;
use crate::common::jobs::{held, spec};
use crate::routes_support::*;

const BASE: &str = "/api/v1/sandboxes/stream-a/games/example-game";

fn command(f: &Fix, action: &str, arg: Option<&str>) -> common::Answer {
    let mut body = json!({"action": action});
    if let Some(arg) = arg {
        body["arg"] = json!(arg);
    }
    f.post(&format!("{BASE}/saves"), body)
}

#[test]
fn test_status_and_commands_answer_the_contract() {
    covers!("F-SAV-07");
    crate::calls!("saves.status");
    let f = fix(SHARED);
    let status = f.ok(f.get(&format!("{BASE}/saves")), 200, "SaveStatus");
    assert_eq!(status["scope"], "shared");
    f.get("/api/v1/sandboxes/_runtime/games/example-game/saves")
        .refused(400, "invalid");
    f.get(&format!("{BASE}/saves?x=1")).refused(400, "invalid");
    f.get("/api/v1/sandboxes/stream-c/games/example-game/saves")
        .refused(404, "not_found");

    command(&f, "sync", None).refused(409, "save_refused");
    command(&f, "resolve", Some("elsewhere")).refused(400, "invalid");
    command(&f, "bogus", None).refused(400, "bad_json");
    command(&f, "restore", Some("x")).refused(404, "not_found");
    f.svc.stop().unwrap();
}

#[test]
fn test_list_shows_every_game_that_syncs() {
    covers!("F-SAV-13");
    crate::calls!("saves.list");
    let f = fix(EXAMPLE);
    let none = f.ok(f.get("/api/v1/saves"), 200, "SaveList");
    assert_eq!(none, json!({"saves": []}));
    f.config(SHARED);
    let list = f.ok(f.get("/api/v1/saves"), 200, "SaveList");
    let saves = list["saves"].as_array().unwrap();
    assert_eq!(saves.len(), 1, "{list}");
    assert_eq!(saves[0]["game"], "example-game");
    assert_eq!(saves[0]["sandbox"], Value::Null);
    assert_eq!(saves[0]["last_sync"], Value::Null);
    assert_eq!(saves[0]["snapshots"], 0);
    f.get("/api/v1/saves?x=1").refused(400, "invalid");
    f.svc.stop().unwrap();
}

#[test]
fn test_commands_refuse_with_their_codes() {
    covers!("F-SAV-07", "F-SAV-09");
    let f = fix(EXAMPLE);
    command(&f, "sync", None).refused(409, "no_saves");
    f.config(&SHARED.replace(
        "prefix_mode = \"shared\"",
        "prefix_mode = \"shared\"\nsave_sync = false",
    ));
    command(&f, "sync", None).refused(409, "save_sync_off");
    f.config(SHARED);
    let hidden = f
        .config_text()
        .replace(
            "port_base = 52000",
            "port_base = 52000\nhidden_games = [\"example-game\"]",
        )
        .replace(
            "port_base = 52400",
            "port_base = 52400\nhidden_games = [\"example-game\"]",
        );
    f.world.config(&hidden);
    command(&f, "sync", None).refused(409, "not_shown");
    f.config(SHARED);

    let state = f.data().join("saves/_shared/example-game/state.json");
    put(&state, "{broken");
    command(&f, "resolve", Some("host")).refused(500, "store_invalid");
    fs::remove_file(&state).unwrap();

    let held = lock_file(&f.game_dir("example-game").join("prefix"), &f);
    command(&f, "sync", None).refused(409, "lock_busy");
    drop(held);

    f.svc.stop().unwrap();

    let f = fix(SHARED);
    f.world.run().on("podman", ["ps", "-a"]).no_answer();
    command(&f, "sync", None).refused(409, "no_answer");
    f.svc.stop().unwrap();
}

fn lock_file(prefix: &std::path::Path, f: &Fix) -> impl Drop + use<> {
    fs::create_dir_all(prefix).unwrap();
    podstage_core::prefix::lock::take(&f.world.ctx(), prefix).unwrap()
}

#[test]
fn test_candidates_run_as_a_job() {
    covers!("F-SAV-08");
    crate::calls!("saves.candidates");
    // A device names a prefix inside the game folders only.
    let f = fix(&format!("{SHARED}\n[app]\ngame_dirs = [\"~/prefixes\"]\n"));
    let pfx = f.host_home().join("prefixes/example");
    fs::create_dir_all(pfx.join("drive_c/users/steamuser/Saved Games/Example")).unwrap();
    fs::write(
        pfx.join("drive_c/users/steamuser/Saved Games/Example/slot1.sav"),
        "1",
    )
    .unwrap();
    let path = format!("{BASE}/save-candidates");
    let found = f.done(
        f.post(&path, json!({"prefix": pfx.display().to_string()})),
        "SaveCandidates",
    );
    assert!(
        !found["candidates"].as_array().unwrap().is_empty(),
        "{found}"
    );
    f.done(f.post(&path, json!({})), "SaveCandidates");

    let not_a_prefix = f.host_home().join("prefixes");
    f.post(&path, json!({"prefix": not_a_prefix.display().to_string()}))
        .refused(400, "invalid");
    f.post(
        &path,
        json!({"prefix": f.host_home().display().to_string()}),
    )
    .refused(403, "forbidden");
    f.post(&path, json!({"prefix": "/etc"}))
        .refused(403, "forbidden");
    f.post(
        "/api/v1/sandboxes/stream-c/games/example-game/save-candidates",
        json!({}),
    )
    .refused(404, "not_found");
    let (_, release) = held(f.svc.jobs(), spec("saves.candidates", Some("stream-a")));
    f.post(&path, json!({})).refused(409, "busy");
    drop(release);
    let _ = locks::jobs_busy(&f.world.ctx());
    f.svc.stop().unwrap();
}

#[test]
fn test_a_resolve_is_recorded_for_a_stopped_session() {
    covers!("F-SAV-07", "R-SAV-19");
    crate::calls!("saves.command");
    let f = fix(SHARED);
    let vault = f.data().join("saves/_shared/example-game");
    let (host, sandbox) = (
        f.world.root().join("bound/host"),
        f.world.root().join("bound/sandbox"),
    );
    put(vault.join("lock"), "");
    let pair = VaultPair {
        host: host.display().to_string(),
        sandbox: sandbox.display().to_string(),
        host_real: Some(host.display().to_string()),
        lock: None,
    };
    put(
        vault.join("pairs.json"),
        serde_json::to_string(&[pair]).unwrap(),
    );
    put(host.join("a.sav"), "host");
    put(sandbox.join("a.sav"), "sandbox");
    engine::pre(
        &f.world.ctx(),
        &Vault::open(&vault).unwrap(),
        "example-game",
        4242,
    )
    .unwrap();
    let said = f.ok(command(&f, "resolve", Some("sandbox")), 200, "SaveMessage");
    assert!(
        said["message"]
            .as_str()
            .unwrap()
            .contains("keeping sandbox"),
        "{said}"
    );
    f.svc.stop().unwrap();
}

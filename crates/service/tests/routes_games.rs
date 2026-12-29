//! The game routes: the list and the writes, their codes, the callers.

mod common;
mod routes_support;

use std::fs;

use podstage_core::prefix::lock;
use podstage_proto::api::{Caller as RouteCaller, ROUTES};
use podstage_testkit::covers;
use routes_support::*;
use serde_json::{Value, json};

use common::{Request, send};

fn games_routes() -> Vec<&'static str> {
    ROUTES
        .iter()
        .map(|r| r.id)
        .filter(|id| id.starts_with("games.") || id.starts_with("saves."))
        .collect()
}

#[test]
fn test_every_route_is_a_device_route_and_refuses_a_call_without_a_token() {
    covers!("T-AUT-02");
    let f = fix(EXAMPLE);
    let ids = games_routes();
    for route in ROUTES.iter().filter(|r| ids.contains(&r.id)) {
        assert!(route.caller == RouteCaller::Device, "{}", route.id);
    }
    let routes = routes_of(&ids);
    assert_eq!(routes.len(), 28);
    for (id, method, path) in routes {
        let body = (method != "GET").then(|| json!({}));
        let answer = send(&f.svc, &request(method, &path, body.as_ref()));
        assert_eq!(answer.status, 401, "{id}: {answer:?}");
    }
    // Over the socket every route has a handler.
    for (id, method, path) in routes_of(&ids) {
        let body = (method != "GET").then(|| json!({}));
        let answer = f.local(method, &path, body.as_ref());
        if answer.status >= 400 {
            let text = String::from_utf8_lossy(&answer.body);
            assert!(!text.contains("not served by this version"), "{id}: {text}");
        }
    }
}

#[test]
fn test_the_game_writes_answer_the_contract() {
    covers!("F-GAC-01", "F-GAC-02", "F-GAC-03", "F-GAC-05");
    crate::calls!(
        "games.list",
        "games.add",
        "games.leftover",
        "games.save",
        "games.delete",
        "games.status",
        "games.proton_change_clear",
        "games.membership"
    );
    let f = fix("");
    let list = f.ok(f.get("/api/v1/games"), 200, "GameList");
    assert_eq!(list["games"], json!([]));

    let new = json!({"name": "Demo Racer", "target": "/srv/games/racer/Racer.exe",
                     "compat_tool": "GE-Proton9-20"});
    // Over the socket: the start file lies outside a device's roots.
    let saved = f.ok(
        f.local("POST", "/api/v1/games", Some(&new)),
        201,
        "GameSaved",
    );
    assert_eq!(saved["game"]["id"], "demo-racer");

    let patch = json!({"args": "-windowed"});
    let saved = f.ok(f.patch("/api/v1/games/demo-racer", patch), 200, "GameSaved");
    assert_eq!(saved["game"]["args"], "-windowed");

    let member = json!({"shown": false});
    let path = "/api/v1/sandboxes/stream-b/games/demo-racer";
    f.ok(f.patch(path, member), 200, "MembershipSaved");

    let status = f.ok(f.get("/api/v1/games/demo-racer/status"), 200, "GameStatus");
    assert_eq!(status["game"], "demo-racer");

    let path = "/api/v1/games/demo-racer/proton-change";
    f.ok(f.delete(path, json!({})), 200, "Empty");

    let gone = f.ok(
        f.delete("/api/v1/games/demo-racer", json!({})),
        200,
        "GameDeleted",
    );
    assert_eq!(gone["id"], "demo-racer");
    f.ok(f.get("/api/v1/games/leftover"), 200, "LeftoverList");
    f.svc.stop().unwrap();
}

#[test]
fn test_the_game_writes_refuse_with_their_codes() {
    covers!("F-GAC-02", "F-GAC-03", "F-GAC-05");
    let f = fix(EXAMPLE);
    put(&f.data().join("saves/stream-a/demo-racer/marker"), "kept");
    let new = |extra: Value| {
        let mut v = json!({"name": "Demo Racer", "target": "/srv/games/racer/Racer.exe",
                           "compat_tool": "GE-Proton9-20"});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    f.post("/api/v1/games", new(json!({"id": "demo-racer"})))
        .refused(409, "id_has_data");
    f.post("/api/v1/games", new(json!({"name": ""})))
        .refused(400, "invalid");
    f.post("/api/v1/games", new(json!({"appears_in": ["_runtime"]})))
        .refused(400, "invalid");
    f.post("/api/v1/games", new(json!({"confirm": ["nothing"]})))
        .refused(400, "invalid");
    let takeover = new(
        json!({"compat_tool": "proton_experimental", "prefix_mode": "desktop",
        "prefix_path": "/srv/steam/steamapps/compatdata/4000", "appears_in": ["stream-a"],
        "id": "sample-quest"}),
    );
    f.local("POST", "/api/v1/games", Some(&takeover))
        .refused(409, "confirm_needed");

    f.patch("/api/v1/games/example-game", json!({"name": ""}))
        .refused(400, "invalid");
    f.patch(
        "/api/v1/games/example-game",
        json!({"appears_in": ["_runtime"]}),
    )
    .refused(400, "invalid");
    f.patch("/api/v1/games/sample-quest", json!({}))
        .refused(404, "not_found");
    f.patch("/api/v1/games/_x", json!({}))
        .refused(400, "invalid");

    f.delete("/api/v1/games/example-game", json!({"other": 1}))
        .refused(400, "bad_json");
    f.delete("/api/v1/games/_x", json!({}))
        .refused(400, "invalid");
    f.get("/api/v1/games/_x/status").refused(400, "invalid");
    f.get("/api/v1/games?x=1").refused(400, "invalid");
    f.get("/api/v1/games/leftover?x=1").refused(400, "invalid");
    f.delete("/api/v1/games/_x/proton-change", json!({}))
        .refused(400, "invalid");

    let member = "/api/v1/sandboxes/stream-a/games/example-game";
    f.patch("/api/v1/sandboxes/_runtime/games/example-game", json!({}))
        .refused(400, "invalid");
    f.ok(
        f.patch(member, json!({"shown": false})),
        200,
        "MembershipSaved",
    );
    f.patch(
        "/api/v1/sandboxes/stream-b/games/example-game",
        json!({"shown": false}),
    )
    .refused(409, "last_sandbox");

    // A switch that stopped half way holds every change of the prefix.
    put(
        &f.game_dir("example-game").join("switch.json"),
        "{\"op\": \"to_shared\", \"game\": \"example-game\"}\n",
    );
    f.patch(
        "/api/v1/games/example-game",
        json!({"name": "Example Game Deluxe", "confirm": ["new_shortcut_id"]}),
    )
    .refused(409, "move_unfinished");
    f.svc.stop().unwrap();
}

#[test]
fn test_autostart_and_the_takeover_ask_first() {
    covers!("R-GAM-26");
    let f = fix(&format!("{EXAMPLE}{TAKEOVER}"));
    let member =
        |id: &str, body: Value| f.patch(&format!("/api/v1/sandboxes/stream-a/games/{id}"), body);
    f.ok(
        member("example-game", json!({"autostart": true})),
        200,
        "MembershipSaved",
    );
    member("demo-racer", json!({"autostart": true})).refused(409, "confirm_needed");
    // A rename of a take-over game asks library_rw: the host is asked, a
    // device is refused before the question.
    let rename = json!({"name": "Demo Racer Deluxe"});
    f.local("PATCH", "/api/v1/games/demo-racer", Some(&rename))
        .refused(409, "confirm_needed");
    f.patch("/api/v1/games/demo-racer", rename)
        .refused(403, "local_only");
    f.svc.stop().unwrap();
}

#[test]
fn test_broken_state_files_answer_store_invalid() {
    covers!("F-GAC-01");
    let f = fix(SHARED);
    put(&f.game_dir("example-game").join("backups.json"), "{broken");
    put(&f.game_dir("example-game").join("proton-change"), "{broken");
    // Leftover lists removed games only.
    put(&f.game_dir("demo-racer").join("backups.json"), "{broken");
    make_prefix(&f.game_dir("demo-racer").join("prefix"));
    f.get("/api/v1/games/example-game/status")
        .refused(500, "store_invalid");
    f.get("/api/v1/games/leftover")
        .refused(500, "store_invalid");
    f.delete("/api/v1/games/example-game/proton-change", json!({}))
        .refused(500, "store_invalid");
    f.svc.stop().unwrap();
}

#[test]
fn test_delete_with_the_prefix_refuses_with_its_codes() {
    covers!("F-GAC-05", "R-GAM-22");
    let delete = |f: &Fix| f.delete("/api/v1/games/example-game", json!({"delete_prefix": true}));
    let f = fix(SHARED);
    make_prefix(&f.game_dir("example-game").join("prefix"));
    let held = lock::take(&f.world.ctx(), &f.game_dir("example-game").join("prefix")).unwrap();
    delete(&f).refused(409, "lock_busy");
    drop(held);
    put(
        &f.game_dir("example-game").join("switch.json"),
        "{\"op\": \"to_shared\", \"game\": \"example-game\"}\n",
    );
    delete(&f).refused(409, "move_unfinished");
    fs::remove_file(f.game_dir("example-game").join("switch.json")).unwrap();
    f.session_runs("stream-a");
    delete(&f).refused(409, "session_running");
    f.svc.stop().unwrap();

    let f = fix(SHARED);
    f.old_session_runs();
    delete(&f).refused(409, "other_session");
    f.svc.stop().unwrap();

    let f = fix(SHARED);
    f.world.run().on("podman", ["ps", "-a"]).no_answer();
    delete(&f).refused(409, "no_answer");
    f.svc.stop().unwrap();
}

#[test]
fn test_a_held_config_lock_answers_busy() {
    covers!("F-GAC-02", "F-GAC-03", "F-GAC-05");
    let f = fix(EXAMPLE);
    let lock_path = f.world.paths().config_file().with_extension("toml.lock");
    let held = fs::File::create(lock_path).unwrap();
    held.lock().unwrap();
    let calls: [(&str, &str, Value); 4] = [
        (
            "POST",
            "/api/v1/games",
            json!({"name": "Demo Racer", "target": "/srv/games/racer/Racer.exe",
                   "compat_tool": "GE-Proton9-20"}),
        ),
        (
            "PATCH",
            "/api/v1/games/example-game",
            json!({"args": "-windowed"}),
        ),
        ("DELETE", "/api/v1/games/example-game", json!({})),
        (
            "PATCH",
            "/api/v1/sandboxes/stream-a/games/example-game",
            json!({"shown": false}),
        ),
    ];
    std::thread::scope(|s| {
        for (method, path, body) in &calls {
            let f = &f;
            s.spawn(move || {
                f.local(method, path, Some(body)).refused(409, "busy");
            });
        }
    });
    drop(held);
    f.svc.stop().unwrap();
}

#[test]
fn test_only_the_art_upload_relaxes_the_body_rules() {
    covers!("T-API-19");
    let f = fix(EXAMPLE);
    let art = "/api/v1/games/example-game/art/grid";
    // Larger than a JSON body may be, and of an image type.
    let mut png = PNG.to_vec();
    png.resize(2_000_000, 0);
    let upload = |body: &[u8], kind: &str, path: &str| {
        send(
            &f.svc,
            &Request::new("POST", path)
                .header("Content-Type", kind)
                .body(body)
                .bearer(&f.token),
        )
    };
    f.ok(upload(&png, "image/png", art), 200, "ArtStored");
    upload(&png, "image/png", "/api/v1/games").refused(413, "too_large");
    upload(PNG, "image/png", "/api/v1/games").refused(415, "unsupported_type");
    upload(b"{}", "application/json", art).refused(415, "unsupported_type");
    // The announced length is checked before the body is read.
    let big = send(
        &f.svc,
        &Request::new("POST", art)
            .header("Content-Type", "image/png")
            .header("Content-Length", "999999999")
            .bearer(&f.token),
    );
    big.refused(413, "too_large");
    f.svc.stop().unwrap();
}

#[test]
fn test_the_game_view_carries_prefix_base_read_only() {
    covers!("F-GAC-01", "F-GAC-03", "R-GAM-05");
    let f = fix(&format!("{EXAMPLE}{TAKEOVER}prefix_base = \"parallel\"\n"));
    let list = f.ok(f.get("/api/v1/games"), 200, "GameList");
    assert_eq!(list["games"][0]["prefix_base"], "shared");
    assert_eq!(list["games"][1]["prefix_base"], "parallel");
    // Read-only: a save that names it is no save.
    f.patch("/api/v1/games/demo-racer", json!({"prefix_base": "shared"}))
        .refused(400, "bad_json");
    f.svc.stop().unwrap();
}

/// A device mounts no host folder outside the game folders, which
/// only a local caller sets; the local caller mounts any.
#[test]
fn test_a_device_mounts_only_inside_the_game_folders() {
    covers!("F-GAC-02", "F-GAC-03", "F-DEV-07");
    let f = fix("\n[app]\ngame_dirs = [\"~/Games\"]\n");
    let new = |name: &str, mount: &str| {
        json!({"name": name, "kind": "umu", "target": "~/Games/racer/Racer.exe",
               "compat_tool": "GE-Proton9-20", "prefix_mode": "desktop",
               "prefix_path": "~/Games/racer/prefix", "mounts": [mount]})
    };
    let before = f.config_text();
    f.post("/api/v1/games", new("Demo Racer", "~/Documents:rw"))
        .refused(403, "local_only");
    assert_eq!(f.config_text(), before);
    let saved = f.ok(
        f.post("/api/v1/games", new("Demo Racer", "~/Games/racer/data:rw")),
        201,
        "GameSaved",
    );
    assert_eq!(saved["game"]["id"], "demo-racer");
    let local = new("Sample Quest", "~/Documents:rw");
    f.ok(
        f.local("POST", "/api/v1/games", Some(&local)),
        201,
        "GameSaved",
    );
    // A device's edit that moves a mounted folder out of the game folders.
    let before = f.config_text();
    for patch in [
        json!({"prefix_path": "~/Documents/prefix"}),
        json!({"saves": [{"host": "~/Documents/saves", "sandbox": ""}]}),
    ] {
        f.patch("/api/v1/games/demo-racer", patch)
            .refused(403, "local_only");
    }
    assert_eq!(f.config_text(), before);
    f.svc.stop().unwrap();
}

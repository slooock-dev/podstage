//! The game routes of files and jobs: sources, batch, prefixes, backups,
//! artwork, MO2, own copies and the folder browser.

use std::fs;

use podstage_proto::api::limits::BODY_JSON_BYTES;
use podstage_testkit::covers;
use serde_json::json;

use crate::common;
use crate::common::jobs::{held, spec};
use crate::common::{Request, send};
use crate::routes_support::*;

fn upload(f: &Fix, path: &str, body: &[u8]) -> common::Answer {
    send(
        &f.svc,
        &Request::new("POST", path)
            .header("Content-Type", "image/png")
            .body(body)
            .bearer(&f.token),
    )
}

/// A game in a folder shared live, with own file `settings.ini`; the
/// folder above it is the one game folder, where a device may browse.
fn folder_game(f: &Fix) -> String {
    let games = f.host_home().join("games");
    let dir = games.join("example");
    fs::create_dir_all(&dir).unwrap();
    put(dir.join("settings.ini"), "a=1\n");
    put(dir.join("run.sh"), "#!/bin/sh\n");
    let dir = dir.display().to_string();
    f.config(&format!(
        "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"native\"\n\
         target = \"{dir}/run.sh\"\nprefix_mode = \"none\"\nmounts = [\"{dir}:rw\"]\n\
         own_files = [\"{dir}/settings.ini\", \"{dir}/blob.bin\", \"{dir}/big.ini\", \
         \"{dir}/sub\"]\n\n[app]\ngame_dirs = [\"{}\"]\n",
        games.display()
    ));
    dir
}

#[test]
fn test_art_is_served_from_the_entry_only() {
    covers!("F-API-05");
    crate::calls!("games.art", "games.art_store", "games.art_discard");
    let f = fix(EXAMPLE);
    let art = "/api/v1/games/example-game/art/grid";
    f.get(art).refused(404, "not_found");
    // Above the JSON body cap: the art route reads up to its own.
    let mut png = PNG.to_vec();
    png.resize(BODY_JSON_BYTES as usize + 1, 0);
    let stored = f.ok(upload(&f, art, &png), 200, "ArtStored");
    let path = stored["path"].as_str().unwrap().to_owned();
    let saved = f.ok(
        f.patch("/api/v1/games/example-game", json!({"art": {"grid": path}})),
        200,
        "GameSaved",
    );
    let answer = f.get(&format!("{art}?v=1"));
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.header("Content-Type"), Some("image/png"));
    assert_eq!(answer.header("Cache-Control"), Some("private, no-cache"));
    assert_eq!(answer.header("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(answer.body, png);
    let etag = answer.header("ETag").unwrap().to_owned();
    let again = send(
        &f.svc,
        &Request::get(art)
            .header("If-None-Match", &etag)
            .bearer(&f.token),
    );
    assert_eq!(again.status, 304);
    assert!(again.body.is_empty());

    f.get("/api/v1/games/example-game/art/nope")
        .refused(400, "invalid");
    f.get(&format!("{art}?x=1")).refused(400, "invalid");
    upload(&f, art, b"no picture").refused(415, "unsupported_type");
    upload(&f, "/api/v1/games/example-game/art/nope", PNG).refused(400, "invalid");
    upload(&f, "/api/v1/games/sample-quest/art/grid", PNG).refused(404, "not_found");

    // A stored picture that became a link is not served.
    let file = std::path::PathBuf::from(saved["game"]["art"]["grid"].as_str().unwrap());
    let outside = f.world.root().join("elsewhere.png");
    fs::write(&outside, PNG).unwrap();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&outside, &file).unwrap();
    f.get(art).refused(404, "not_found");

    f.ok(
        f.delete("/api/v1/games/example-game/art", json!({})),
        200,
        "Empty",
    );
    f.delete("/api/v1/games/_x/art", json!({}))
        .refused(400, "invalid");
    f.svc.stop().unwrap();
}

#[test]
fn test_folder_listing_and_mo2() {
    covers!("F-GAC-08", "F-GAC-10");
    crate::calls!("games.mo2", "games.fs");
    let f = fix("");
    let dir = folder_game(&f);
    let roots = f.ok(f.get("/api/v1/fs"), 200, "FsListing");
    assert!(!roots["entries"].as_array().unwrap().is_empty());
    let list = f.ok(
        f.get(&format!("/api/v1/fs?path={dir}&kind=file")),
        200,
        "FsListing",
    );
    assert!(
        list["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "run.sh")
    );
    f.get("/api/v1/fs?kind=bogus").refused(400, "invalid");
    f.get("/api/v1/fs?x=1").refused(400, "invalid");
    f.get("/api/v1/fs?path=/etc").refused(403, "forbidden");

    let mo2 = format!("/api/v1/sandboxes/stream-a/mo2?target={dir}/run.sh&args=");
    f.ok(f.get(&mo2), 200, "Mo2Starts");
    f.get("/api/v1/sandboxes/stream-a/mo2")
        .refused(400, "invalid");
    f.get("/api/v1/sandboxes/stream-a/mo2?target=%01")
        .refused(400, "invalid");
    f.get("/api/v1/sandboxes/stream-a/mo2?target=/etc/ModOrganizer.exe")
        .refused(403, "forbidden");
    f.svc.stop().unwrap();
}

#[test]
fn test_own_files_are_added_read_written_and_reset() {
    covers!("F-GAC-09");
    crate::calls!(
        "games.own_add",
        "games.own_reset",
        "games.own_read",
        "games.own_write"
    );
    let f = fix("");
    let dir = folder_game(&f);
    let base = "/api/v1/sandboxes/stream-a/games/example-game";
    let file = format!("{dir}/settings.ini");
    let added = format!("{dir}/extra.ini");
    put(std::path::Path::new(&added), "b=1\n");
    let line = f.ok(
        f.post(
            "/api/v1/sandboxes/stream-a/games/own-add",
            json!({"original_id": "example-game", "game": {}, "path": added}),
        ),
        200,
        "OwnLine",
    );
    assert!(line["line"].as_str().unwrap().ends_with("extra.ini"));
    f.post(
        "/api/v1/sandboxes/stream-a/games/own-add",
        json!({"game": {"appears_in": ["_runtime"]}, "path": file}),
    )
    .refused(400, "invalid");

    let read = |path: &str| f.get(&format!("{base}/own-file?path={path}"));
    let text = f.ok(read(&file), 200, "OwnText");
    assert_eq!(text["text"], "a=1\n");
    let written = f.ok(
        f.post(
            &format!("{base}/own-file"),
            json!({"path": file, "text": "a=2\n"}),
        ),
        200,
        "OwnFile",
    );
    assert_eq!(written["copied"], true);
    f.ok(
        f.post(&format!("{base}/own-reset"), json!({"path": file})),
        200,
        "OwnFile",
    );
    assert_eq!(f.ok(read(&file), 200, "OwnText")["text"], "a=1\n");

    fs::write(format!("{dir}/blob.bin"), [0u8, 1, 2]).unwrap();
    read(&format!("{dir}/blob.bin")).refused(409, "not_text");
    fs::write(format!("{dir}/big.ini"), "x".repeat(1_100_000)).unwrap();
    read(&format!("{dir}/big.ini")).refused(413, "too_large");
    fs::create_dir(format!("{dir}/sub")).unwrap();
    read(&format!("{dir}/sub")).refused(409, "own_refused");
    let sub = format!("{dir}/sub");
    f.post(
        &format!("{base}/own-file"),
        json!({"path": sub, "text": "a"}),
    )
    .refused(409, "own_refused");
    f.post(&format!("{base}/own-reset"), json!({"path": sub}))
        .refused(409, "own_refused");
    f.get(&format!("{base}/own-file")).refused(400, "invalid");
    f.get(&format!("{base}/own-file?path=x&y=1"))
        .refused(400, "invalid");
    f.svc.stop().unwrap();
}

#[test]
fn test_sources_and_batch_run_as_jobs() {
    covers!("F-GAC-15", "F-GAC-16");
    let f = fix("\n[app]\ngame_dirs = [\"~/Games\"]\n");
    let games = f.host_home().join("Games");
    put(games.join("Demo Racer/Racer.exe"), "MZ");
    let scan = json!({"dirs": [games.display().to_string()]});
    let rows = f.done(f.post("/api/v1/game-sources/scan", scan), "SourceRows");
    let row = rows["rows"][0].clone();
    assert_eq!(row["source"], "scan");
    let batch = json!({"items": [{"source": "scan", "ref": row["ref"]}]});
    let result = f.done(f.post("/api/v1/games/batch", batch), "BatchResult");
    assert_eq!(
        result["added_items"].as_array().unwrap().len(),
        1,
        "{result}"
    );

    f.post("/api/v1/game-sources/scan", json!({"dirs": ["/etc"]}))
        .refused(403, "forbidden");
    f.post("/api/v1/game-sources/manual", json!({}))
        .refused(404, "not_found");
    f.post("/api/v1/game-sources/heroic", json!({"dirs": []}))
        .refused(400, "invalid");
    f.post("/api/v1/games/batch", json!({"items": []}))
        .refused(400, "invalid");

    let (_, release) = held(f.svc.jobs(), spec("games.sources", None));
    f.post("/api/v1/game-sources/scan", json!({}))
        .refused(409, "busy");
    drop(release);
    let (_, release) = held(f.svc.jobs(), spec("games.batch", None));
    f.post(
        "/api/v1/games/batch",
        json!({"items": [{"source": "scan", "ref": row["ref"]}]}),
    )
    .refused(409, "busy");
    drop(release);
    f.svc.stop().unwrap();
}

#[test]
fn test_an_unreadable_source_fails_its_job() {
    covers!("F-GAC-15");
    let f = fix("");
    put(
        f.host_home()
            .join(".config/heroic/sideload_apps/library.json"),
        "{broken",
    );
    let code = f.failed(f.post("/api/v1/game-sources/heroic", json!({})));
    assert_eq!(code, "source_unreadable");
    f.config(&(EXAMPLE.to_owned() + "source = \"heroic\"\nsource_ref = \"sideload:gone\"\n"));
    let check = "/api/v1/games/example-game/update-from-source";
    assert_eq!(f.failed(f.post(check, json!({}))), "source_unreadable");
    f.svc.stop().unwrap();
}

#[test]
fn test_prefix_switch_backups_and_their_delete() {
    covers!("F-GAC-11");
    let f = fix(EXAMPLE);
    let appid = f.ok(f.get("/api/v1/games"), 200, "GameList")["games"][0]["id"].clone();
    assert_eq!(appid, "example-game");
    let prefix = "/api/v1/games/example-game/prefix";
    f.post(prefix, json!({"mode": "none"}))
        .refused(400, "invalid");
    f.post(
        prefix,
        json!({"mode": "shared", "from_sandbox": "_runtime"}),
    )
    .refused(400, "invalid");
    f.session_runs("stream-a");
    assert_eq!(
        f.failed(f.post(prefix, json!({"mode": "shared"}))),
        "session_running"
    );
    f.world
        .run()
        .podman()
        .remove_container("podstage-session-stream-a");
    let report = f.done(f.post(prefix, json!({"mode": "shared"})), "PrefixReport");
    assert_eq!(report["game"]["prefix_mode"], "shared");

    let (_, release) = held(f.svc.jobs(), spec("games.prefix", None));
    f.post(prefix, json!({"mode": "parallel"}))
        .refused(409, "busy");
    drop(release);
    f.svc.stop().unwrap();
}

#[test]
fn test_backups_are_listed_measured_and_deleted() {
    covers!("F-GAC-14");
    crate::calls!("games.prefix", "games.backups", "games.backup_delete");
    let f = fix(EXAMPLE);
    let appid = {
        let ctx = f.world.ctx();
        let cfg = podstage_core::config::load(&ctx).unwrap();
        let roots = podstage_core::games::model::Roots::resolve(&ctx.paths);
        podstage_core::games::model::all(&cfg, &roots).unwrap()[0].appid()
    };
    for sid in ["stream-a", "stream-b"] {
        make_prefix(
            &f.home(sid)
                .join(".local/share/Steam/steamapps/compatdata")
                .join(appid.to_string()),
        );
    }
    let prefix = "/api/v1/games/example-game/prefix";
    f.done(f.post(prefix, json!({"mode": "shared"})), "PrefixReport");
    let list = "/api/v1/games/example-game/backups";
    let backups = f.ok(f.get(list), 200, "BackupList");
    let first = backups["backups"][0].clone();
    assert!(first["index"].is_u64(), "{backups}");
    let measured = f.ok(f.get(&format!("{list}?measure=1")), 200, "BackupList");
    assert_eq!(measured["backups"][0]["measured"], true);
    f.get(&format!("{list}?measure=maybe"))
        .refused(400, "invalid");
    f.get(&format!("{list}?x=1")).refused(400, "invalid");
    f.get("/api/v1/games/sample-quest/backups")
        .refused(404, "not_found");

    let index = first["index"].as_u64().unwrap();
    let one = format!("{list}/{index}");
    f.delete(&format!("{list}/x"), json!({}))
        .refused(400, "invalid");
    // An old client's body without the path: refused before any job.
    f.delete(&one, json!({})).refused(400, "bad_json");
    let wrong = json!({"path": "/srv/other"});
    assert_eq!(f.failed(f.delete(&one, wrong)), "backup_changed");
    let gone = f.done(f.delete(&one, json!({"path": first["path"]})), "Backup");
    assert_eq!(gone["path"], first["path"]);
    assert_eq!(
        f.failed(f.delete(&format!("{list}/99"), json!({"path": "/srv/other"}))),
        "not_found"
    );

    let (_, release) = held(f.svc.jobs(), spec("games.backup_delete", None));
    f.delete(&one, json!({"path": first["path"]}))
        .refused(409, "busy");
    drop(release);
    f.svc.stop().unwrap();
}

#[test]
fn test_prefix_switch_back_asks_for_keep_sync() {
    covers!("F-GAC-11");
    let f = fix(SHARED);
    let prefix = "/api/v1/games/example-game/prefix";
    f.post(prefix, json!({"mode": "parallel"}))
        .refused(409, "keep_sync_needed");
    f.svc.stop().unwrap();
}

#[test]
fn test_detach_copies_the_desktop_prefix() {
    covers!("F-GAC-11");
    crate::calls!("games.detach");
    let f = fix("");
    let desk = f.host_home().join("desk/compatdata/4000");
    make_prefix(&desk);
    let takeover = TAKEOVER.replace(
        "/srv/steam/steamapps/compatdata/4000",
        desk.to_str().unwrap(),
    );
    f.config(&format!("{takeover}{EXAMPLE}"));
    f.post("/api/v1/games/example-game/detach", json!({}))
        .refused(409, "not_in_place");
    f.post("/api/v1/games/_x/detach", json!({}))
        .refused(400, "invalid");
    let report = f.done(
        f.post("/api/v1/games/demo-racer/detach", json!({})),
        "PrefixReport",
    );
    assert_eq!(report["game"]["prefix_mode"], "shared");
    let (_, release) = held(f.svc.jobs(), spec("games.detach", None));
    f.post("/api/v1/games/demo-racer/detach", json!({}))
        .refused(409, "busy");
    drop(release);
    f.svc.stop().unwrap();
}

#[test]
fn test_update_from_source_checks_before_its_job() {
    covers!("R-GAM-26");
    let heroic = EXAMPLE.to_owned() + "source = \"heroic\"\nsource_ref = \"sideload:gone\"\n";
    let f = fix(&heroic);
    let check = "/api/v1/games/example-game/update-from-source";
    let apply = format!("{check}/apply");
    assert_eq!(f.failed(f.post(check, json!({}))), "source_gone");
    assert_eq!(f.failed(f.post(&apply, json!({}))), "source_gone");
    f.post(&apply, json!({"confirm": ["nothing"]}))
        .refused(400, "invalid");
    f.post("/api/v1/games/_x/update-from-source", json!({}))
        .refused(400, "invalid");
    for job in ["games.source_check", "games.source_apply"] {
        let (_, release) = held(f.svc.jobs(), spec(job, None));
        let path = if job.ends_with("apply") {
            apply.as_str()
        } else {
            check
        };
        f.post(path, json!({})).refused(409, "busy");
        drop(release);
    }
    f.config(EXAMPLE);
    f.post(check, json!({})).refused(409, "no_source");
    f.post(&apply, json!({})).refused(409, "no_source");
    f.svc.stop().unwrap();
}

#[test]
fn test_batch_asks_for_library_rw_before_its_job() {
    covers!("F-GAC-16", "R-GAM-10", "R-GAM-26");
    let f = fix("");
    desktop_takeover(&f);
    let item = json!({"source": "desktop-steam", "ref": {"key": RACER_ID.to_string()},
                      "prefix": "desktop"});
    let batch = json!({"items": [item]});
    // The page asks on the answer of the POST, not on a failed job; a
    // device is refused before the question.
    f.post("/api/v1/games/batch", batch.clone())
        .refused(403, "local_only");
    let answer = f.local("POST", "/api/v1/games/batch", Some(&batch));
    answer.refused(409, "confirm_needed");
    let error = answer.json()["error"].clone();
    assert_eq!(error["confirm"], json!(["library_rw"]), "{error}");
    assert_eq!(error["sandboxes"], json!(["stream-a", "stream-b"]));
    assert_eq!(
        f.ok(f.get("/api/v1/games"), 200, "GameList")["games"],
        json!([])
    );

    let confirmed = json!({"items": batch["items"], "confirm": ["library_rw"]});
    f.post("/api/v1/games/batch", confirmed.clone())
        .refused(403, "local_only");
    let started = f.local("POST", "/api/v1/games/batch", Some(&confirmed));
    let result = f.done(started, "BatchResult");
    assert_eq!(
        result["library_rw"],
        json!(["stream-a", "stream-b"]),
        "{result}"
    );
    f.svc.stop().unwrap();
}

#[test]
fn test_update_from_source_checks_and_applies() {
    covers!("F-GAC-13", "R-GAM-23");
    crate::calls!(
        "jobs.get",
        "games.sources",
        "games.batch",
        "games.source_check",
        "games.source_apply"
    );
    let f = fix("");
    heroic_sideload(&f);
    let rows = f.done(
        f.post("/api/v1/game-sources/heroic", json!({})),
        "SourceRows",
    );
    let batch = json!({"items": [{"source": "heroic", "ref": rows["rows"][0]["ref"],
                                  "prefix": "shared"}]});
    let added = f.done(f.post("/api/v1/games/batch", batch), "BatchResult");
    let id = added["added_items"][0]["id"].as_str().unwrap().to_owned();
    let (bin, prefix) = heroic_paths(&f);
    heroic_args(&f, "-windowed", &bin, &prefix);

    let check = format!("/api/v1/games/{id}/update-from-source");
    let found = f.done(f.post(&check, json!({})), "SourceUpdate");
    assert_eq!(found["applied"], false);
    assert_eq!(found["changes"][0]["field"], "args", "{found}");
    let done = f.done(f.post(&format!("{check}/apply"), json!({})), "SourceUpdate");
    assert_eq!(done["applied"], true, "{done}");
    f.svc.stop().unwrap();
}

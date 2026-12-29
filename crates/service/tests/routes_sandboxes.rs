//! The sandbox routes over the API: each success shape against the
//! contract, each listed code, the caller class and the job lane. podman is
//! the testkit's preset and `/proc` holds only the processes a test adds.

mod common;
#[path = "routes_sandboxes/scene.rs"]
mod scene;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::jobs::{held, sid, spec, wait_done};
use common::{Request, send, start_with};
use podstage_core::locks;
use podstage_core::sandbox::overlay;
use podstage_proto::api::{Method, ROUTES};
use podstage_testkit::{Chmod, covers};
use scene::{A, CONFIG, Podman, new_root, ok, post, request, scene};
use serde_json::{Value, json};

/// Every `sandboxes.*` route of the contract: its method, path and a body
/// that decodes.
fn every_route() -> Vec<(&'static str, &'static str, String, Value)> {
    ROUTES
        .iter()
        .filter(|r| r.id.starts_with("sandboxes."))
        .map(|r| {
            let path = r.path.replace("{sid}", "stream-a");
            let body = match r.id {
                "sandboxes.add" => json!({"name": "stream-c"}),
                "sandboxes.adopt_check" => json!({"path": "/nowhere"}),
                "sandboxes.rename" => json!({"name": "stream-c"}),
                "sandboxes.host_login_finish" => json!({"lease": "0"}),
                "sandboxes.move_root" => json!({"path": "/nowhere"}),
                _ => json!({}),
            };
            (r.id, r.method.as_str(), path, body)
        })
        .collect()
}

#[test]
fn test_every_sandbox_route_has_a_handler_and_refuses_without_a_token() {
    let s = scene(Podman::Idle);
    let served: Vec<&str> = podstage_service::routes::sandboxes::HANDLERS
        .iter()
        .map(|(id, _)| *id)
        .collect();
    let routes = every_route();
    assert_eq!(routes.len(), served.len());
    for (id, method, path, body) in routes {
        assert!(served.contains(&id), "{id} has no handler");
        let req = if method == Method::Get.as_str() {
            Request::get(&path)
        } else {
            request(method, &path, body)
        };
        send(&s.svc, &req).refused(401, "unauthorized");
    }
}

#[test]
fn test_the_host_login_answers_a_local_caller_only() {
    covers!("F-SBX-09", "F-SET-06");
    let s = scene(Podman::Idle);
    for (path, body) in [
        ("host-login/prepare", json!({})),
        ("host-login/finish", json!({"lease": "0"})),
        ("host-login/run", json!({})),
    ] {
        s.device(post(&format!("{A}/{path}"), body))
            .refused(403, "local_only");
    }
}

#[test]
fn test_list_and_add() {
    covers!("F-SBX-01", "F-SBX-07");
    let s = scene(Podman::Idle);
    let list = ok(
        &s.device(Request::get("/api/v1/sandboxes")),
        200,
        "SandboxList",
    );
    assert_eq!(list["sandboxes"][0]["name"], "stream-a");
    let row = ok(
        &s.device(post("/api/v1/sandboxes", json!({"name": "stream-c"}))),
        201,
        "Sandbox",
    );
    assert_eq!(row["name"], "stream-c");
    s.device(post("/api/v1/sandboxes", json!({"name": "stream-c"})))
        .refused(400, "invalid");
    let outside = s.world.root().join("elsewhere");
    fs::create_dir_all(&outside).unwrap();
    let body = json!({"name": "stream-d", "home": outside.to_str().unwrap()});
    s.device(post("/api/v1/sandboxes", body.clone()))
        .refused(403, "forbidden");
    ok(&s.socket(post("/api/v1/sandboxes", body)), 201, "Sandbox");
}

#[test]
fn test_adoptable_and_adopt_check() {
    crate::calls!("sandboxes.adoptable", "sandboxes.adopt_check");
    let s = scene(Podman::Idle);
    let folder = s.home("kept");
    let listed = ok(
        &s.device(Request::get("/api/v1/sandboxes/adoptable")),
        200,
        "AdoptableList",
    );
    let path = folder.to_str().unwrap();
    assert_eq!(listed["folders"][0]["path"], path);
    let check = |path: &str| post("/api/v1/sandboxes/adopt-check", json!({"path": path}));
    ok(&s.device(check(path)), 200, "Adoptable");
    s.device(check(&format!("{path}/")))
        .refused(403, "forbidden");
    s.socket(check("relative")).refused(400, "invalid");
}

#[test]
fn test_patch() {
    covers!("F-SBX-02");
    crate::calls!("sandboxes.patch");
    let s = scene(Podman::Idle);
    let row = ok(
        &s.device(request("PATCH", A, json!({"steam": false}))),
        200,
        "Sandbox",
    );
    assert_eq!(row["steam"], false);
    s.device(request("PATCH", A, json!({"resolution": "nope"})))
        .refused(400, "invalid");
    s.device(request(
        "PATCH",
        "/api/v1/sandboxes/_runtime",
        json!({"steam": true}),
    ))
    .refused(400, "invalid");
}

/// The guarded settings (`steam`) and a rename meet the same refusals.
#[test]
fn test_patch_and_rename_refuse_while_a_session_may_use_the_sandbox() {
    for (podman, status, code) in [
        (Podman::Running, 409, "session_running"),
        (Podman::Foreign, 409, "other_session"),
        (Podman::Silent, 409, "no_answer"),
    ] {
        let s = scene(podman);
        s.home("stream-a");
        s.device(request("PATCH", A, json!({"steam": false})))
            .refused(status, code);
        s.device(post(&format!("{A}/rename"), json!({"name": "stream-c"})))
            .refused(status, code);
    }
}

#[test]
fn test_patch_and_rename_answer_busy_while_the_sandbox_is_locked() {
    let s = scene(Podman::Idle);
    let ctx = s.world.ctx();
    let _lock = locks::sandbox(&ctx, &sid("stream-a"), Duration::ZERO).unwrap();
    s.device(request("PATCH", A, json!({"steam": false})))
        .refused(409, "busy");
    s.device(post(&format!("{A}/rename"), json!({"name": "stream-c"})))
        .refused(409, "busy");
}

#[test]
fn test_rename() {
    covers!("F-SBX-01");
    let s = scene(Podman::Idle);
    s.home("stream-a");
    s.device(post(&format!("{A}/rename"), json!({"name": "stream-b"})))
        .refused(400, "invalid");
    s.steam_in("stream-a");
    s.device(post(&format!("{A}/rename"), json!({"name": "stream-c"})))
        .refused(409, "sandbox_steam_open");
    s.world.procs().remove(40);
    let row = ok(
        &s.device(post(&format!("{A}/rename"), json!({"name": "stream-c"}))),
        200,
        "Sandbox",
    );
    assert_eq!(row["name"], "stream-c");
    assert!(s.homes().join("stream-c").is_dir());
}

#[test]
fn test_a_rename_that_cannot_move_the_folder_is_move_failed() {
    let s = scene(Podman::Idle);
    s.home("stream-a");
    let homes = s.homes();
    let closed = Chmod::set(&homes, 0o500);
    s.device(post(&format!("{A}/rename"), json!({"name": "stream-c"})))
        .refused(500, "move_failed");
    drop(closed);
}

/// A delete, a clear and a root move answer at once for each refusal that
/// changes nothing.
#[test]
fn test_job_routes_refuse_before_the_job() {
    for (podman, status, code) in [
        (Podman::Running, 409, "session_running"),
        (Podman::Foreign, 409, "other_session"),
        (Podman::Silent, 409, "no_answer"),
    ] {
        let s = scene(podman);
        s.home("stream-a");
        s.device(request("DELETE", A, json!({})))
            .refused(status, code);
        s.device(post(&format!("{A}/clear-overlay"), json!({})))
            .refused(status, code);
        let (_dir, to) = new_root();
        s.socket(post("/api/v1/settings/home-root", json!({"path": to})))
            .refused(status, code);
        s.socket(post(&format!("{A}/host-login/prepare"), json!({})))
            .refused(status, code);
        assert!(s.svc.jobs().running().is_empty());
    }
}

#[test]
fn test_job_routes_refuse_while_the_sandbox_steam_is_open() {
    let s = scene(Podman::Idle);
    s.steam_in("stream-a");
    s.device(request("DELETE", A, json!({})))
        .refused(409, "sandbox_steam_open");
    s.device(post(&format!("{A}/clear-overlay"), json!({})))
        .refused(409, "sandbox_steam_open");
    let (_dir, to) = new_root();
    s.socket(post("/api/v1/settings/home-root", json!({"path": to})))
        .refused(409, "sandbox_steam_open");
    let answer = s.socket(post(&format!("{A}/host-login/prepare"), json!({})));
    answer.refused(409, "blocked");
    assert_eq!(
        answer.json()["error"]["blockers"][0]["code"],
        "sandbox_steam_open"
    );
}

#[test]
fn test_delete_runs_in_the_maintenance_lane() {
    covers!("F-SBX-04");
    let s = scene(Podman::Idle);
    s.home("stream-a");
    let (id, release) = held(
        s.svc.jobs(),
        spec("sandboxes.clear_overlay", Some("stream-b")),
    );
    let busy = s.device(request("DELETE", A, json!({})));
    busy.refused(409, "busy");
    assert_eq!(busy.json()["error"]["job"], json!(id));
    drop(release);
    wait_done(s.svc.jobs(), &id);
    s.device(request("DELETE", A, json!({"delete_data": 1})))
        .refused(400, "bad_json");
    let done = s.result(
        s.device(request("DELETE", A, json!({"delete_data": true}))),
        "SandboxDeleted",
    );
    assert_eq!(done["data_deleted"], true);
    assert!(!s.homes().join("stream-a").exists());
    s.device(request("DELETE", A, json!({})))
        .refused(404, "not_found");
}

#[test]
fn test_delete_of_a_linked_folder_is_invalid() {
    let s = scene(Podman::Idle);
    let elsewhere = s.world.root().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(s.homes()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, s.homes().join("stream-a")).unwrap();
    s.device(request("DELETE", A, json!({"delete_data": true})))
        .refused(400, "invalid");
}

#[test]
fn test_a_delete_that_leaves_files_fails_the_job() {
    crate::calls!("sandboxes.delete");
    let s = scene(Podman::Idle);
    let kept = s.home("stream-a").join("kept");
    fs::create_dir_all(kept.join("inner")).unwrap();
    let closed = Chmod::set(&kept, 0o500);
    s.world.run().on("podman", ["unshare"]).ran(1, "", "");
    let job = s.job(s.device(request("DELETE", A, json!({"delete_data": true}))));
    assert_eq!(job["code"], "delete_failed", "{job}");
    drop(closed);
}

#[test]
fn test_clear_overlay() {
    covers!("F-SBX-05");
    crate::calls!("sandboxes.clear_overlay");
    let s = scene(Podman::Idle);
    s.home("stream-a");
    s.result(
        s.device(post(&format!("{A}/clear-overlay"), json!({}))),
        "Empty",
    );
}

/// Two entries of one HOME share the overlay storage.
#[test]
fn test_clear_overlay_of_a_shared_home_is_invalid() {
    let s = scene(Podman::Idle);
    let home = s.home("stream-a");
    s.world.config(&format!(
        "{CONFIG}\n[[sandbox]]\nname = \"stream-c\"\nport_base = 54000\nhome = {:?}\n",
        home.to_str().unwrap()
    ));
    s.device(post(&format!("{A}/clear-overlay"), json!({})))
        .refused(400, "invalid");
}

#[test]
fn test_sizes() {
    covers!("F-SBX-06");
    crate::calls!(
        "sandboxes.add",
        "sandboxes.rename",
        "sandboxes.sizes_run",
        "sandboxes.sizes"
    );
    let s = scene(Podman::Idle);
    s.home("stream-a");
    s.world.run().on("du", Vec::<&str>::new()).ok("4096\t/x\n");
    let sizes = format!("{A}/sizes");
    s.device(Request::get(&sizes)).refused(404, "not_found");
    s.device(Request::get("/api/v1/sandboxes/stream-c/sizes"))
        .refused(404, "not_found");
    s.device(post("/api/v1/sandboxes/stream-c/sizes", json!({})))
        .refused(404, "not_found");
    let (id, release) = held(
        s.svc.jobs(),
        spec("sandboxes.clear_overlay", Some("stream-b")),
    );
    s.device(post(&sizes, json!({}))).refused(409, "busy");
    drop(release);
    wait_done(s.svc.jobs(), &id);
    let measured = s.result(s.device(post(&sizes, json!({}))), "Sizes");
    assert_eq!(measured["home"], 4096);
    assert_eq!(ok(&s.device(Request::get(&sizes)), 200, "Sizes"), measured);
    // A rename forgets the measurement, also for a later sandbox of the
    // old name.
    ok(
        &s.device(post(&format!("{A}/rename"), json!({"name": "stream-c"}))),
        200,
        "Sandbox",
    );
    ok(
        &s.device(post("/api/v1/sandboxes", json!({"name": "stream-a"}))),
        201,
        "Sandbox",
    );
    s.device(Request::get(&sizes)).refused(404, "not_found");
}

/// No HOME exists yet, so nothing is copied: the config alone moves. The
/// root is a host path: a device is refused before any check (F-DEV-07).
#[test]
fn test_move_root() {
    covers!("F-DEV-07");
    crate::calls!("sandboxes.list", "sandboxes.move_root");
    let s = scene(Podman::Idle);
    let (_dir, to) = new_root();
    let move_to = |path: &str| post("/api/v1/settings/home-root", json!({"path": path}));
    for path in ["relative", "/", to.as_str()] {
        s.device(move_to(path)).refused(403, "local_only");
    }
    s.socket(move_to("relative")).refused(400, "invalid");
    s.socket(move_to("/")).refused(400, "invalid");
    let (id, release) = held(
        s.svc.jobs(),
        spec("sandboxes.clear_overlay", Some("stream-b")),
    );
    s.socket(move_to(&to)).refused(409, "busy");
    drop(release);
    wait_done(s.svc.jobs(), &id);
    let done = s.result(s.socket(move_to(&to)), "HomeRoot");
    assert_eq!(done["path"], to);
    let list = s.device(Request::get("/api/v1/sandboxes")).json();
    assert_eq!(list["sandboxes"][0]["home_dir"], format!("{to}/stream-a"));
}

#[test]
fn test_a_root_move_that_cannot_create_the_target_is_move_failed() {
    let s = scene(Podman::Idle);
    s.home("stream-a");
    let parent = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let closed = parent.path().canonicalize().unwrap().join("closed");
    fs::create_dir_all(&closed).unwrap();
    let shut = Chmod::set(&closed, 0o500);
    let path = closed.join("homes");
    let job = s.job(s.socket(post(
        "/api/v1/settings/home-root",
        json!({"path": path.to_str().unwrap()}),
    )));
    assert_eq!(job["code"], "move_failed", "{job}");
    drop(shut);
}

#[test]
fn test_the_host_login_holds_the_sandbox_until_its_finish() {
    covers!("T-API-23", "F-SBX-09");
    let s = scene(Podman::Idle);
    let prepare = format!("{A}/host-login/prepare");
    let finish = format!("{A}/host-login/finish");
    let launch = s.result(s.socket(post(&prepare, json!({}))), "HostLoginLaunch");
    let lease = launch["lease"].as_str().unwrap().to_owned();
    assert_eq!(launch["lease_wait_s"], 120);
    let again = s.socket(post(&prepare, json!({})));
    again.refused(409, "blocked");
    assert_eq!(
        again.json()["error"]["blockers"][0]["code"],
        "sandbox_steam_open"
    );
    s.device(post(&format!("{A}/rename"), json!({"name": "stream-c"})))
        .refused(409, "sandbox_steam_open");
    s.socket(post(&finish, json!({"lease": "other"})))
        .refused(409, "lease_ended");
    let (id, release) = held(s.svc.jobs(), spec("play.start", Some("stream-a")));
    s.socket(post(&finish, json!({"lease": lease})))
        .refused(409, "busy");
    drop(release);
    wait_done(s.svc.jobs(), &id);
    s.result(
        s.socket(post(&finish, json!({"lease": lease}))),
        "HostLoginDone",
    );
    s.socket(post(&finish, json!({"lease": lease})))
        .refused(409, "lease_ended");
}

/// A lease that ran out before the service starts is gone with the start.
#[test]
fn test_the_service_start_sweeps_ended_leases() {
    let s = scene(Podman::Idle);
    s.result(
        s.socket(post(&format!("{A}/host-login/prepare"), json!({}))),
        "HostLoginLaunch",
    );
    let lease = s.world.paths().state_dir().join("leases/stream-a.json");
    assert!(lease.is_file());
    s.svc.stop().unwrap();
    s.world.advance(Duration::from_secs(121));
    let svc = start_with(&s.world, common::opts());
    assert!(!lease.exists());
    svc.stop().unwrap();
}

#[test]
fn test_steam_library() {
    covers!("F-SBX-08");
    crate::calls!("sandboxes.steam_library");
    let s = scene(Podman::Idle);
    let _steam = s.world.host_steam().app(1000, "Example Game");
    let library = ok(
        &s.device(Request::get("/api/v1/steam/library")),
        200,
        "SteamLibrary",
    );
    assert_eq!(
        library["apps"],
        json!([{"appid": 1000, "name": "Example Game"}])
    );
}

/// The reads take no query; the routes of one sandbox refuse a name no
/// sandbox can have.
#[test]
fn test_bad_queries_and_names_are_invalid() {
    let s = scene(Podman::Idle);
    for path in [
        "/api/v1/sandboxes?x=1",
        "/api/v1/sandboxes/adoptable?x=1",
        "/api/v1/steam/library?x=1",
        "/api/v1/sandboxes/stream-a/sizes?x=1",
    ] {
        s.device(Request::get(path)).refused(400, "invalid");
    }
    const BAD: &str = "/api/v1/sandboxes/_runtime";
    for answer in [
        s.device(request("DELETE", BAD, json!({}))),
        s.device(post(&format!("{BAD}/clear-overlay"), json!({}))),
        s.device(post(&format!("{BAD}/sizes"), json!({}))),
        s.socket(post(&format!("{BAD}/host-login/prepare"), json!({}))),
        s.socket(post(
            &format!("{BAD}/host-login/finish"),
            json!({"lease": "0"}),
        )),
    ] {
        answer.refused(400, "invalid");
    }
}

#[test]
fn test_a_held_session_lane_answers_busy() {
    let s = scene(Podman::Idle);
    let (id, release) = held(s.svc.jobs(), spec("play.start", Some("stream-a")));
    s.socket(post(&format!("{A}/host-login/prepare"), json!({})))
        .refused(409, "busy");
    drop(release);
    wait_done(s.svc.jobs(), &id);
    let (id, release) = held(s.svc.jobs(), spec("sandboxes.sizes_run", Some("stream-b")));
    s.device(post(&format!("{A}/clear-overlay"), json!({})))
        .refused(409, "busy");
    drop(release);
    wait_done(s.svc.jobs(), &id);
}

/// The finish's job refuses while the Steam of the login still runs: the
/// route's own check judges the lease only.
#[test]
fn test_a_finish_beside_the_open_sandbox_steam_fails_its_job() {
    covers!("F-SBX-09");
    crate::calls!("sandboxes.host_login_finish");
    let s = scene(Podman::Idle);
    let launch = s.result(
        s.socket(post(&format!("{A}/host-login/prepare"), json!({}))),
        "HostLoginLaunch",
    );
    s.steam_in("stream-a");
    let finish = post(
        &format!("{A}/host-login/finish"),
        json!({"lease": launch["lease"]}),
    );
    let job = s.job(s.socket(finish));
    assert_eq!(job["code"], "sandbox_steam_open", "{job}");
}

/// A session that appears between the prepare and the finish fails the
/// finish's job.
#[test]
fn test_a_finish_beside_a_session_fails_its_job() {
    for (podman, code) in [
        (Podman::Running, "session_running"),
        (Podman::Foreign, "other_session"),
        (Podman::Silent, "no_answer"),
    ] {
        let s = scene(Podman::Idle);
        let launch = s.result(
            s.socket(post(&format!("{A}/host-login/prepare"), json!({}))),
            "HostLoginLaunch",
        );
        s.podman_says(podman);
        let finish = post(
            &format!("{A}/host-login/finish"),
            json!({"lease": launch["lease"]}),
        );
        let job = s.job(s.socket(finish));
        assert_eq!(job["code"], code, "{job}");
    }
}

/// The desktop Steam runs with the account of a sandbox that shows a
/// taken-over game, and does not close.
#[test]
fn test_a_desktop_steam_that_stays_fails_the_prepare_job() {
    covers!("R-SBX-11");
    let s = scene(Podman::Idle);
    s.world.config(&format!(
        "{CONFIG}\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\n\
         kind = \"proton\"\ntarget = \"/srv/games/example/Example.exe\"\n\
         prefix_mode = \"desktop\"\nprefix_path = \"~/desktop/compatdata/4242\"\n"
    ));
    let _desktop = s.world.host_steam().logged_in("player_one");
    let _sandbox = s.world.sandbox("stream-a").logged_in("player_one");
    let home = s.world.paths().home.clone().unwrap();
    s.world
        .procs()
        .add_complete(30, "steamwebhelper")
        .cmdline(["/opt/steam/steamwebhelper"])
        .environ([("HOME", home.to_str().unwrap())]);
    s.world.run().on("steam", ["-shutdown"]).ran(0, "", "");
    let job = s.job(s.socket(post(&format!("{A}/host-login/prepare"), json!({}))));
    assert_eq!(job["code"], "desktop_steam_close_failed", "{job}");
}

#[test]
fn test_a_clear_that_leaves_files_fails_the_job() {
    let s = scene(Podman::Idle);
    let home = s.home("stream-a");
    let storage = overlay::dirs(&s.world.ctx(), &home, Path::new("/srv/library"));
    let kept = storage.upper.join("kept");
    fs::create_dir_all(kept.join("inner")).unwrap();
    let closed = Chmod::set(&kept, 0o500);
    s.world.run().on("podman", ["unshare"]).ran(1, "", "");
    let job = s.job(s.device(post(&format!("{A}/clear-overlay"), json!({}))));
    assert_eq!(job["code"], "delete_failed", "{job}");
    drop(closed);
}

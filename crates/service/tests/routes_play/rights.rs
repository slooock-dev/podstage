//! Device rights on the play routes: every route whose request names a
//! sandbox refuses one the device may not open, the state marks per reader
//! what it may open, and Manage ignores rights (design 6.6).

use podstage_core::config::Surface;
use podstage_proto::api::DeviceRight;
use podstage_proto::contract::{RouteSpec, check_sample};
use podstage_service::Running;
use podstage_testkit::{contract, covers};
use serde_json::{Value, json};

use super::scene::{put, scene};
use super::{post, running, sample, serve};
use crate::common::jobs::{held, session};
use crate::common::{Answer, Request, local, send, signed_in, token};

/// Sets, as the host, the sandboxes the device holding `token` may open.
fn limit(svc: &Running, token: &str, sandboxes: Value) {
    let list = send(svc, &Request::get("/api/v1/auth/devices").bearer(token)).json();
    let id = list["current"].as_str().unwrap();
    let req = Request::new("PATCH", &format!("/api/v1/auth/devices/{id}"))
        .header("Content-Type", "application/json")
        .body(json!({ "sandboxes": sandboxes }).to_string().as_bytes());
    let answer = local(svc, &req);
    assert_eq!(answer.status, 200, "{answer:?}");
}

/// Every play route of the contract whose request names a sandbox: a
/// route added later is walked without a change here.
fn sandbox_routes() -> Vec<RouteSpec> {
    let c = contract::client();
    c.routes
        .iter()
        .filter(|r| r.id.starts_with("play."))
        .filter(|r| {
            r.request
                .as_ref()
                .is_some_and(|o| c.objects[o].fields.contains_key("sandbox"))
        })
        .cloned()
        .collect()
}

/// The fields besides `sandbox` a route requires, as the walk sends them.
fn required(route: &str) -> Value {
    match route {
        "play.stream" => json!({
            "kind": "native",
            "mode": {"width": 1280, "height": 800, "fps": 60},
        }),
        _ => json!({}),
    }
}

/// The request of `route` that names `sandbox` and what else it requires.
fn ask(route: &RouteSpec, sandbox: &str) -> Request {
    let c = contract::client();
    let object = &c.objects[route.request.as_deref().unwrap()];
    let mut body = required(&route.id);
    let given = body.as_object_mut().unwrap();
    let others: Vec<&String> = object
        .required
        .iter()
        .filter(|f| *f != "sandbox" && !given.contains_key(*f))
        .collect();
    assert!(others.is_empty(), "{}: give the walk {others:?}", route.id);
    assert!(
        !route.path.contains('{'),
        "{}: give the walk its path",
        route.id
    );
    given.insert("sandbox".into(), json!(sandbox));
    match (route.method.as_str(), route.body.as_str()) {
        ("POST", "json") => post(&route.path, body),
        ("GET", "none") => Request::get(&format!("{}?sandbox={sandbox}", route.path)),
        (method, body) => panic!("{}: teach the walk {method} with {body}", route.id),
    }
}

#[test]
fn test_every_remote_play_route_refuses_a_forbidden_sandbox() {
    covers!("F-DEV-05");
    let s = scene(54700);
    s.w.run().on("journalctl", ["-o", "json"]).ok("");
    s.w.run()
        .on("ip", ["-4", "-o", "addr", "show", "scope", "global"])
        .ok("");
    let svc = serve(&s);
    let listed = token(&s.w);
    let all = token(&s.w);
    limit(&svc, &listed, json!(["stream-a"]));
    // A job holds stream-b's lane: a busy answer would name it.
    let (_, release) = held(svc.jobs(), session("stream-b"));
    let routes = sandbox_routes();
    let ids: Vec<&str> = routes.iter().map(|r| r.id.as_str()).collect();
    for id in [
        "play.check",
        "play.start",
        "play.stop",
        "play.preview",
        "play.logs",
        "play.stream",
        "play.connect",
        "play.login",
        "play.finish_login",
    ] {
        assert!(ids.contains(&id), "{id} names a sandbox: {ids:?}");
    }
    for route in &routes {
        // Not listed, no sandbox at all: refused, with no extra, before a
        // job or a lookup.
        for name in ["stream-b", "stream-c"] {
            let answer = send(&svc, &ask(route, name).bearer(&listed));
            answer.refused(403, "forbidden");
            let error = &answer.json()["error"];
            assert!(error.get("path").is_none(), "{}: {error}", route.id);
            assert!(error.get("job").is_none(), "{}: {error}", route.id);
        }
        // The runtime session, where the route's request takes its name.
        let answer = send(&svc, &ask(route, "_runtime").bearer(&listed));
        if answer.status == 400 {
            answer.refused(400, "invalid");
        } else {
            answer.refused(403, "forbidden");
        }
        // A device that opens every sandbox meets the route's own answer.
        let answer = send(&svc, &ask(route, "stream-c").bearer(&all));
        assert_ne!(answer.status, 403, "{}: {answer:?}", route.id);
        if route.lane.is_none() {
            let answer = send(&svc, &ask(route, "stream-a").bearer(&listed));
            assert_ne!(answer.status, 403, "{}: {answer:?}", route.id);
        }
    }
    assert_eq!(svc.jobs().running().len(), 1, "the held job alone");
    drop(release);
    // A stolen token of a removed device opens nothing.
    let id = send(&svc, &Request::get("/api/v1/auth/devices").bearer(&all)).json()["current"]
        .as_str()
        .unwrap()
        .to_owned();
    let gone = Request::new("DELETE", &format!("/api/v1/auth/devices/{id}"))
        .header("Content-Type", "application/json")
        .body(b"{}");
    assert_eq!(local(&svc, &gone).status, 200);
    for route in &routes {
        send(&svc, &ask(route, "stream-a").bearer(&all)).refused(401, "unauthorized");
    }
    svc.stop().unwrap();
}

#[test]
fn test_logs_without_a_sandbox_read_only_the_open_ones() {
    covers!("F-DEV-05");
    let s = scene(54750);
    let line = |name: &str, cursor: &str| {
        json!({
            "CONTAINER_NAME": s.ctx.paths.container_name(&super::sid(name)),
            "__REALTIME_TIMESTAMP": "1000000000000",
            "__CURSOR": cursor,
            "MESSAGE": format!("{name} says hello"),
        })
    };
    let out = format!("{}\n{}\n", line("stream-a", "c-1"), line("stream-b", "c-2"));
    s.w.run().on("journalctl", ["-o", "json"]).ok(&out);
    let svc = serve(&s);
    let listed = token(&s.w);
    limit(&svc, &listed, json!(["stream-b"]));
    let page = sample(
        &send(&svc, &Request::get("/api/v1/logs").bearer(&listed)),
        "LogPage",
    );
    let seen: Vec<&str> = page["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["sandbox"].as_str().unwrap())
        .collect();
    assert_eq!(seen, ["stream-b"]);
    let page = sample(&local(&svc, &Request::get("/api/v1/logs")), "LogPage");
    assert_eq!(page["lines"].as_array().unwrap().len(), 2);
    svc.stop().unwrap();
}

#[test]
fn test_manage_routes_ignore_rights() {
    covers!("F-DEV-03");
    let s = scene(54800);
    let svc = serve(&s);
    let device = token(&s.w);
    limit(&svc, &device, json!([]));
    let get = |path: &str| send(&svc, &Request::get(path).bearer(&device));
    let rows = sample(&get("/api/v1/sandboxes"), "SandboxList");
    assert_eq!(rows["sandboxes"].as_array().unwrap().len(), 2);
    for path in ["/api/v1/settings", "/api/v1/games", "/api/v1/auth/devices"] {
        assert_eq!(get(path).status, 200, "{path}");
    }
    let change = Request::new("PATCH", "/api/v1/sandboxes/stream-b")
        .header("Content-Type", "application/json")
        .body(br#"{"fec_percent": 5}"#)
        .bearer(&device);
    let row = sample(&send(&svc, &change), "Sandbox");
    assert_eq!(row["fec_percent"], 5);
    // Host paths stay the host's, whatever the rights (F-DEV-07).
    let mounts = Request::new("PATCH", "/api/v1/sandboxes/stream-b")
        .header("Content-Type", "application/json")
        .body(br#"{"extra_mounts": ["~:rw"]}"#)
        .bearer(&device);
    send(&svc, &mounts).refused(403, "local_only");
    // The state lists every sandbox; play refuses.
    let state = sample(&get("/api/v1/state"), "State");
    assert_eq!(state["sandboxes"].as_array().unwrap().len(), 2);
    let check = post("/api/v1/session/check", json!({"sandbox": "stream-a"}));
    send(&svc, &check.bearer(&device)).refused(403, "forbidden");
    svc.stop().unwrap();
}

#[test]
fn test_state_marks_allowed_per_caller() {
    covers!("F-DEV-06");
    let s = scene(54900);
    running(&s, "stream-a", Surface::Podstage);
    let svc = serve(&s);
    let listed = token(&s.w);
    let all = token(&s.w);
    let none = token(&s.w);
    limit(&svc, &listed, json!(["stream-b"]));
    limit(&svc, &none, json!([]));
    let allowed = |answer: Answer| -> Vec<bool> {
        sample(&answer, "State")["sandboxes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["allowed"].as_bool().unwrap())
            .collect()
    };
    let state = |token: &str| send(&svc, &Request::get("/api/v1/state").bearer(token));
    // Twice: one snapshot serves every reader, each marked on its own.
    for _ in 0..2 {
        assert_eq!(allowed(state(&listed)), [false, true]);
        assert_eq!(allowed(state(&all)), [true, true]);
        assert_eq!(allowed(state(&none)), [false, false]);
        assert_eq!(
            allowed(local(&svc, &Request::get("/api/v1/state"))),
            [true, true]
        );
    }
    // Sessions are no play filter: a device sees each one that runs.
    let seen = sample(&state(&listed), "State");
    assert_eq!(seen["sessions"][0]["sandbox"], "stream-a");
    // New rights mark the next read.
    limit(&svc, &listed, Value::Null);
    assert_eq!(allowed(state(&listed)), [true, true]);
    svc.stop().unwrap();
}

/// The library of a device that only plays holds its sandboxes and their
/// games alone, and a start with a game judges the sandbox first.
#[test]
fn test_library_and_start_with_a_game_of_a_device_that_plays() {
    covers!("F-SES-11", "F-SES-12", "F-DEV-15");
    crate::calls!("play.library", "play.check", "play.start");
    let s = scene(61800);
    let root = s.root();
    let game = |id: &str| {
        let target = root.join("games").join(id).join("run.sh");
        put(&target, b"#!/bin/sh\n");
        format!(
            "\n[[game]]\nid = \"{id}\"\nname = \"{id}\"\nkind = \"native\"\n\
             target = \"{}\"\nprefix_mode = \"none\"\n",
            target.display()
        )
    };
    s.config_with(
        "hidden_games = [\"other-game\"]",
        "hidden_games = [\"own-game\"]",
        &format!("{}{}", game("own-game"), game("other-game")),
    );
    let svc = serve(&s);
    let manager = token(&s.w);
    let all = send(&svc, &Request::get("/api/v1/library").bearer(&manager));
    assert_eq!(all.status, 200, "{all:?}");
    check_sample(contract::client(), "GameLibrary", &all.json()).unwrap();
    assert_eq!(all.json()["games"].as_array().unwrap().len(), 2);

    let player = signed_in(&s.w, "tablet", DeviceRight::Play);
    let list = send(&svc, &Request::get("/api/v1/auth/devices").bearer(&manager)).json();
    let tablet = list["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "tablet")
        .unwrap();
    let path = format!("/api/v1/auth/devices/{}", tablet["id"].as_str().unwrap());
    let lower = Request::new("PATCH", &path)
        .header("Content-Type", "application/json")
        .body(json!({"sandboxes": ["stream-a"]}).to_string().as_bytes());
    assert_eq!(local(&svc, &lower).status, 200);
    let cut = send(&svc, &Request::get("/api/v1/library").bearer(&player));
    assert_eq!(cut.status, 200, "{cut:?}");
    assert_eq!(
        cut.json(),
        json!({"games": [{
            "id": "own-game",
            "name": "own-game",
            "source": "own",
            "sandboxes": [{"name": "stream-a", "direct": true}],
        }]})
    );

    let ask = |path: &str, sandbox: &str, game: &str| {
        post(path, json!({"sandbox": sandbox, "game": game})).bearer(&player)
    };
    for path in ["/api/v1/session/check", "/api/v1/session/start"] {
        send(&svc, &ask(path, "stream-b", "other-game")).refused(403, "forbidden");
        for game in ["other-game", "no-such-game"] {
            let answer = send(&svc, &ask(path, "stream-a", game));
            answer.refused(400, "invalid");
            let error = &answer.json()["error"];
            assert!(error["fields"]["game"].is_string(), "{error}");
        }
    }
    let fine = send(&svc, &ask("/api/v1/session/check", "stream-a", "own-game"));
    assert_eq!(fine.status, 200, "{fine:?}");
    svc.stop().unwrap();
}

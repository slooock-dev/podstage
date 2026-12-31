//! What a device that only plays reaches: the routes the table names for
//! it, and every other one refused with one code before anything of it
//! runs. Each way around that a device could try has its test: a raise, a
//! slow body, another method, a job of another caller or of the time it
//! managed, and what an answer says about the rest of the host.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use podstage_core::auth::devices;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::error::Error;
use podstage_core::ops::devices as ops;
use podstage_core::run::Caller;
use podstage_proto::api::{Caller as RouteCaller, DeviceRight, JobState, ROUTES};
use podstage_proto::{Code, DeviceId};
use podstage_service::Running;
use podstage_service::jobs::Jobs;
use podstage_testkit::{World, covers};
use serde_json::{Value, json};

use crate::auth::{concrete, request_for};
use crate::common::jobs::{held, session, sid, spec, wait_done};
use crate::common::{Answer, Request, local, post, sample, send, signed_in, start, token};
use crate::routes_support::{Fix, fix};

fn id_of(world: &World, token: &str) -> DeviceId {
    devices::verify(&world.ctx(), token).unwrap().unwrap().id
}

fn web(world: &World, name: &str) -> PathBuf {
    world.paths().state_dir().join("web").join(name)
}

/// The files a manage route could have changed.
fn files(f: &Fix) -> [String; 2] {
    let devices = fs::read_to_string(web(&f.world, "devices.json")).unwrap();
    // The note of the last use is the one write a refused request makes.
    let mut devices: Value = serde_json::from_str(&devices).unwrap();
    for device in devices["devices"].as_array_mut().unwrap() {
        device.as_object_mut().unwrap().remove("last_seen");
    }
    [f.config_text(), devices.to_string()]
}

#[test]
fn test_every_route_not_named_for_play_refuses_a_device_that_plays() {
    covers!("F-DEV-14");
    let f = fix("");
    let player = signed_in(&f.world, "tablet", DeviceRight::Play);
    let before = files(&f);
    let (mut refused, mut reached) = (0, Vec::new());
    for route in ROUTES {
        let path = concrete(route.path);
        let req = request_for(route.method, &path).bearer(&player);
        match route.caller {
            RouteCaller::Manage => {
                send(&f.svc, &req).refused(403, "manage_only");
                // Neither a query nor a body it would refuse, nor a page's
                // redirect to the sign-in, comes before it.
                let odd = Request::new(route.method.as_str(), &format!("{path}?x=1"));
                send(&f.svc, &odd.bearer(&player)).refused(403, "manage_only");
                let cookie = request_for(route.method, &path)
                    .header("Cookie", &format!("podstage_token={player}"));
                send(&f.svc, &cookie).refused(403, "manage_only");
                refused += 1;
            }
            RouteCaller::Local | RouteCaller::Socket => {
                send(&f.svc, &req).refused(403, "local_only");
            }
            RouteCaller::Open => {}
            RouteCaller::Device => reached.push(route),
        }
    }
    assert!(refused > 60, "the table names the manage routes: {refused}");
    assert_eq!(files(&f), before);
    assert!(f.svc.jobs().running().is_empty());
    // The routes for it get past the right; the sign-out ends it, last.
    reached.sort_by_key(|r| r.id == "auth.logout");
    for route in reached {
        let req = request_for(route.method, &concrete(route.path)).bearer(&player);
        let answer = send(&f.svc, &req);
        assert_ne!(answer.status, 401, "{}: {answer:?}", route.id);
        if answer.status >= 400 {
            assert_ne!(answer.code(), "manage_only", "{}", route.id);
        }
    }
    // The device that manages is let through.
    for path in ["settings", "sandboxes", "games", "auth/devices"] {
        let req = Request::get(&format!("/api/v1/{path}")).bearer(&f.token);
        assert_eq!(send(&f.svc, &req).status, 200, "{path}");
    }
}

/// A method the path does not take reaches no handler, HEAD included.
#[test]
fn test_another_method_is_no_way_in() {
    covers!("F-DEV-14");
    let world = World::new();
    let svc = start(&world);
    let player = signed_in(&world, "tablet", DeviceRight::Play);
    for path in ["/api/v1/settings", "/api/v1/logs", "/api/v1/auth/devices"] {
        for method in ["HEAD", "OPTIONS", "get", "TRACE"] {
            let answer = send(&svc, &Request::new(method, path).bearer(&player));
            assert!(answer.status == 405 || answer.status == 400, "{answer:?}");
            assert!(answer.body.is_empty() || answer.code() != "", "{answer:?}");
        }
        for header in ["X-HTTP-Method-Override", "X-Original-URL"] {
            let req = Request::get(path)
                .header(header, "/api/v1/state")
                .bearer(&player);
            send(&svc, &req).refused(403, "manage_only");
        }
    }
    for path in [
        "/api/v1/settings/",
        "/api/v1//settings",
        "/api/v1/state/../settings",
    ] {
        send(&svc, &Request::get(path).bearer(&player)).refused(404, "not_found");
    }
    svc.stop().unwrap();
}

/// The manage routes of the devices in the hands of a device that manages:
/// each asks for `manage` in every place a body takes it.
#[test]
fn test_no_device_lets_one_manage_over_http() {
    covers!("F-DEV-15");
    let world = World::new();
    let svc = start(&world);
    let host = token(&world);
    let (me, tablet) = (
        id_of(&world, &host),
        id_of(&world, &signed_in(&world, "tablet", DeviceRight::Play)),
    );
    let as_me = |req: Request| send(&svc, &req.bearer(&host));
    let patch = |id: &DeviceId, body: Value| {
        let mut req = post(&format!("/api/v1/auth/devices/{id}"), body);
        req.method = "PATCH".to_owned();
        req
    };
    let ticket = send(
        &svc,
        &post("/api/v1/auth/request", json!({"device": "phone"})),
    )
    .json();
    let request = ticket["id"].as_str().unwrap();
    let allow = |body: Value| post(&format!("/api/v1/auth/requests/{request}/allow"), body);

    as_me(patch(&tablet, json!({"right": "manage"}))).refused(403, "local_only");
    as_me(patch(&me, json!({"right": "manage"}))).refused(403, "local_only");
    as_me(post("/api/v1/auth/invite", json!({"right": "manage"}))).refused(403, "local_only");
    as_me(post("/api/v1/auth/invite", json!({"link": true}))).refused(403, "local_only");
    as_me(allow(json!({"right": "manage"}))).refused(403, "local_only");
    // A right that is none is refused, never read as one of the two.
    as_me(patch(&tablet, json!({"right": "owner"}))).refused(400, "bad_json");
    as_me(allow(json!({"right": "owner"}))).refused(400, "bad_json");
    as_me(allow(json!({"rights": "manage"}))).refused(400, "bad_json");
    assert!(!web(&world, "invite.json").exists());

    // Its own allow lets the device play.
    sample(&as_me(allow(json!({}))), "Empty");
    let poll = json!({"id": request, "poll": ticket["poll"], "cookie": false});
    let phone = send(&svc, &post("/api/v1/auth/request/poll", poll)).json();
    let phone = phone["token"].as_str().unwrap().to_owned();
    let state = send(&svc, &Request::get("/api/v1/state").bearer(&phone));
    assert_eq!(sample(&state, "State")["right"], "play");
    let listed = as_me(Request::get("/api/v1/auth/devices"));
    let listed = sample(&listed, "DeviceList");
    let rights: Vec<&str> = listed["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["right"].as_str().unwrap())
        .collect();
    assert_eq!(rights, ["manage", "play", "play"]);

    // The host raises; a lowered device is refused from its next request.
    let raised = local(&svc, &patch(&tablet, json!({"right": "manage"})));
    assert_eq!(sample(&raised, "Device")["right"], "manage");
    let lowered = as_me(patch(&me, json!({"right": "play"})));
    assert_eq!(sample(&lowered, "Device")["right"], "play");
    as_me(Request::get("/api/v1/settings")).refused(403, "manage_only");
    as_me(patch(&me, json!({"right": "manage"}))).refused(403, "manage_only");
    svc.stop().unwrap();
}

/// The sandboxes of a new device over HTTP: a list, null for all, absent
/// for what the caller opens; refused, nobody gets in.
#[test]
fn test_a_new_device_reads_the_sandboxes_its_code_names() {
    covers!("F-DEV-18", "F-DEV-16");
    let f = fix("");
    let as_me = |body: Value| {
        let req = post("/api/v1/auth/invite", body).bearer(&f.token);
        send(&f.svc, &req)
    };
    let shown = |name: &str, body: Value| -> Vec<String> {
        let made = as_me(body);
        let code = sample(&made, "Invite")["code"].clone();
        let pair = json!({"code": code, "device": name});
        let token = send(&f.svc, &post("/api/v1/auth/pair", pair)).json()["token"].clone();
        let token = token.as_str().unwrap().to_owned();
        let state = send(&f.svc, &Request::get("/api/v1/state").bearer(&token));
        let names = |s: &Value| s["name"].as_str().unwrap().to_owned();
        let state = sample(&state, "State");
        state["sandboxes"]
            .as_array()
            .unwrap()
            .iter()
            .map(names)
            .collect()
    };
    // Two devices of one person: the same sandbox, and no other.
    for name in ["phone", "tablet"] {
        let body = json!({"right": "play", "sandboxes": ["stream-b"]});
        assert_eq!(shown(name, body), ["stream-b"]);
    }
    assert_eq!(shown("tv", json!({"sandboxes": []})), [""; 0]);
    assert_eq!(
        shown("a", json!({"sandboxes": null})),
        ["stream-a", "stream-b"]
    );
    assert_eq!(shown("b", json!({})), ["stream-a", "stream-b"]);
    as_me(json!({"sandboxes": ["stream-c"]})).refused(400, "invalid");
    as_me(json!({"sandboxes": "all"})).refused(400, "bad_json");
    let both = json!({"right": "manage", "sandboxes": ["stream-a"]});
    local(&f.svc, &post("/api/v1/auth/invite", both)).refused(400, "invalid");
}

/// A code it made is no way back in for a device removed since, and none
/// past its own list for one that only plays since.
#[test]
fn test_a_code_ends_with_the_right_of_the_device_that_made_it() {
    covers!("F-DEV-15");
    for lowered in [false, true] {
        let f = fix("");
        let deck = signed_in(&f.world, "deck", DeviceRight::Manage);
        let id = id_of(&f.world, &deck);
        let made = post("/api/v1/auth/invite", json!({})).bearer(&deck);
        let code = sample(&send(&f.svc, &made), "Invite")["code"].clone();
        let path = format!("/api/v1/auth/devices/{id}");
        let (method, body) = if lowered {
            let less = json!({"right": "play", "sandboxes": ["stream-a"]});
            ("PATCH", less)
        } else {
            ("DELETE", json!({}))
        };
        let less = Request::new(method, &path)
            .header("Content-Type", "application/json")
            .body(body.to_string().as_bytes());
        assert_eq!(local(&f.svc, &less).status, 200);
        let back = post("/api/v1/auth/pair", json!({"code": code, "device": "deck"}));
        assert_eq!(send(&f.svc, &back).code(), "no_invite", "{lowered}");
    }
}

/// Lowered or revoked while the body of its request is on the way: the
/// head passed, the handler does not run.
#[test]
fn test_a_slow_body_does_not_outlive_the_right() {
    covers!("F-DEV-14", "R-AUT-04");
    let world = World::new();
    let svc = start(&world);
    let host = token(&world);
    let id = id_of(&world, &host);
    let ctx = world.ctx();
    let slow = |change: &dyn Fn()| -> Answer {
        // A route with no look at the device of its own.
        let body = br#"{"app":{"language":"de"}}"#;
        let head = Request::new("PATCH", "/api/v1/settings")
            .header("Content-Type", "application/json")
            .header("Content-Length", &body.len().to_string())
            .bearer(&host)
            .head_bytes();
        let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(&head).unwrap();
        stream.write_all(&body[..4]).unwrap();
        // The head is judged once the last use of the device is noted.
        podstage_testkit::wait::until("the head to pass", || {
            devices::find(&ctx, &id)
                .unwrap()
                .is_some_and(|d| d.last_seen == Some(ctx.unix_secs()))
        });
        change();
        stream.write_all(&body[4..]).unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        Answer::parse(&raw)
    };
    slow(&|| drop(ops::set_right(&ctx, "steamdeck", DeviceRight::Play).unwrap()))
        .refused(403, "manage_only");
    ops::set_right(&ctx, "steamdeck", DeviceRight::Manage).unwrap();
    world.advance(Duration::from_secs(61));
    slow(&|| ops::revoke(&ctx, Caller::Local, "steamdeck").unwrap()).refused(401, "unauthorized");
    let language = podstage_core::config::load(&ctx).unwrap().app.language;
    assert_eq!(language, podstage_core::config::Language::Auto);
    svc.stop().unwrap();
}

#[test]
fn test_a_device_that_plays_reads_its_own_jobs_only() {
    covers!("F-DEV-16");
    let world = World::new();
    world.config("schema = 1\n");
    let jobs = Jobs::new(world.ctx());
    let ctx = world.ctx();
    let me = Caller::Device(id_of(
        &world,
        &signed_in(&world, "tablet", DeviceRight::Play),
    ));
    let other = Caller::Device(id_of(&world, &token(&world)));
    let reads = |id: &str, caller: &Caller| jobs.read(id, Some(caller)).unwrap();
    let listed = |caller: &Caller| {
        let access = podstage_core::auth::rights::access(&ctx, caller).unwrap();
        let listed = jobs.summaries_for(&jobs.running(), Some(caller), &access);
        listed.into_iter().map(|j| j.id).collect::<Vec<_>>()
    };

    let (own, own_tx) = held(&jobs, session("stream-a").by(&me));
    let (theirs, theirs_tx) = held(&jobs, session("stream-b").by(&other));
    let (hosts, hosts_tx) = held(&jobs, session("stream-c").by(&Caller::Local));
    // One it started on a manage route while it managed.
    let (managed, managed_tx) = held(&jobs, spec("setup.doctor_run", None).by(&me));
    assert_eq!(listed(&me), std::slice::from_ref(&own));
    for id in [&theirs, &hosts, &managed, &"0-0".to_owned()] {
        assert!(reads(id, &me).is_none(), "{id}");
    }
    assert!(reads(&own, &me).is_some());
    assert_eq!(listed(&other).len(), 4);
    // Its list of sandboxes no longer holds the one the job is about.
    let only = |names: &[&str]| Sandboxes::Only(names.iter().map(|n| sid(n)).collect());
    for names in [&["stream-a"][..], &["stream-b"]] {
        for name in ["stream-a", "stream-b", "stream-c"] {
            let config = fs::read_to_string(world.paths().config_file()).unwrap();
            if !config.contains(name) {
                let base = 50000 + 300 * config.matches("[[sandbox]]").count();
                world.config(&format!(
                    "{config}\n[[sandbox]]\nname = \"{name}\"\nport_base = {base}\n"
                ));
            }
        }
        ops::set_sandboxes(&ctx, "tablet", only(names)).unwrap();
        assert_eq!(reads(&own, &me).is_some(), names == ["stream-a"]);
    }
    ops::set_sandboxes(&ctx, "tablet", Sandboxes::All).unwrap();
    drop((own_tx, theirs_tx, hosts_tx, managed_tx));
    for id in [&own, &theirs, &hosts, &managed] {
        wait_done(&jobs, id);
    }

    // A failed one: the code, and a text that names nothing of the host.
    let secret = "/srv/homes/stream-b";
    let failed = jobs
        .start(
            session("stream-a").by(&me),
            || Ok(()),
            move |job| -> Result<Value, Error> {
                job.log_line(secret);
                Err(Error::new(
                    Code::TargetExists,
                    format!("{secret} is no folder"),
                ))
            },
        )
        .unwrap();
    assert_eq!(wait_done(&jobs, &failed).state, JobState::Failed);
    let read = reads(&failed, &me).unwrap();
    assert_eq!(
        (read.state, read.code),
        (JobState::Failed, Some(Code::TargetExists))
    );
    assert!(!serde_json::to_string(&read).unwrap().contains(secret));
    let host = reads(&failed, &Caller::Local).unwrap();
    assert!(serde_json::to_string(&host).unwrap().contains(secret));
    // Revoked it reads none.
    ops::revoke(&ctx, Caller::Local, "tablet").unwrap();
    assert!(reads(&failed, &me).is_none());
}

/// Over HTTP: the sandboxes a device may not open are no part of any
/// answer it gets, and a start that would change the host is refused.
#[test]
fn test_the_answers_of_play_name_no_other_sandbox() {
    covers!("F-DEV-16", "F-DEV-05");
    let f: Fix = fix("");
    let player = signed_in(&f.world, "tablet", DeviceRight::Play);
    ops::set_sandboxes(
        &f.world.ctx(),
        "tablet",
        Sandboxes::Only(vec![sid("stream-a")]),
    )
    .unwrap();
    f.session_runs("stream-b");
    let send = |svc: &Running, req: Request| send(svc, &req.bearer(&player));
    let state = send(&f.svc, Request::get("/api/v1/state"));
    let read = sample(&state, "State");
    assert_eq!(read["right"], "play");
    assert_eq!(read["sandboxes"].as_array().unwrap().len(), 1);
    assert!(!read.to_string().contains("stream-b"), "{read}");
    let bodies = [
        ("/api/v1/session/start", json!({"sandbox": "stream-b"})),
        ("/api/v1/session/check", json!({"sandbox": "stream-b"})),
        ("/api/v1/session/stop", json!({"sandbox": "stream-b"})),
        ("/api/v1/session/login", json!({"sandbox": "stream-b"})),
        (
            "/api/v1/session/finish-login",
            json!({"sandbox": "stream-b"}),
        ),
        ("/api/v1/session/connect", json!({"sandbox": "stream-b"})),
        ("/api/v1/session/stop", json!({"sandbox": "runtime"})),
    ];
    for (path, body) in bodies {
        let answer = send(&f.svc, post(path, body.clone()));
        assert_eq!(
            (answer.status, answer.code().as_str()),
            (403, "forbidden"),
            "{path} {body}"
        );
    }
    let preview = Request::get("/api/v1/session/preview.png?sandbox=stream-b");
    send(&f.svc, preview).refused(403, "forbidden");
    // An unknown sandbox reads the same: the refusal is no lookup.
    let unknown = post("/api/v1/session/start", json!({"sandbox": "stream-x"}));
    send(&f.svc, unknown).refused(403, "forbidden");
    for answer in ["confirm_desktop_steam", "always_close_desktop_steam"] {
        let mut body = json!({"sandbox": "stream-a"});
        body[answer] = json!(true);
        for path in [
            "/api/v1/session/start",
            "/api/v1/session/check",
            "/api/v1/session/login",
            "/api/v1/session/finish-login",
        ] {
            send(&f.svc, post(path, body.clone())).refused(403, "manage_only");
        }
    }
}

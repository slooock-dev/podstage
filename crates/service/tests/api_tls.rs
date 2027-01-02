//! The API over TLS on the web port: a device by its token answers as over
//! http, a cookie counts for nothing and none is set, and the guards, the
//! rights and the sign-in limits are the ones of the web port's http.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use podstage_proto::api::{Caller, DeviceRight, Method, ROUTES, limits};
use podstage_service::wake::WakeLookup;
use podstage_service::{Running, ServeOpts};
use podstage_testkit::{World, covers};
use serde_json::{Value, json};

use crate::common::invites::{invite_code, pair};
use crate::common::local_session::{LOCAL_ROUTES, host_of, loopback, session, start_local};
use crate::common::tls::tls;
use crate::common::{
    Answer, LAN_ON, Request, assert_frame_headers, local, opts, post, sample, send, signed_in,
    start, start_with, tcp, token,
};

const IP_ADDR: [&str; 6] = ["-4", "-o", "addr", "show", "scope", "global"];

fn addr(svc: &Running) -> SocketAddr {
    svc.tcp_addr().unwrap()
}

/// Status, headers and body; without the date.
fn plain(answer: Answer) -> (u16, Vec<(String, String)>, String) {
    let mut headers = answer.headers;
    headers.retain(|(name, _)| !name.eq_ignore_ascii_case("date"));
    let body = String::from_utf8_lossy(&answer.body).into_owned();
    (answer.status, headers, body)
}

/// The answer to `req` over TLS, which is the one over http.
fn same(svc: &Running, req: &Request) -> Answer {
    let what = format!("{} {}", req.method, req.target);
    let (http, tls) = (send(svc, req), tls(addr(svc), req));
    assert_eq!(tls.header("Set-Cookie"), None, "{what}");
    let answer = Answer {
        status: tls.status,
        headers: tls.headers.clone(),
        body: tls.body.clone(),
    };
    assert_eq!(plain(tls), plain(http), "{what}");
    answer
}

#[test]
fn test_a_token_is_answered_over_tls_as_over_http() {
    covers!("F-SVC-07");
    let world = World::new();
    world.run().on("ip", IP_ADDR).ok("");
    let svc = start(&world);
    let token = token(&world);
    let hello = same(&svc, &Request::get("/api/v1/hello"));
    assert_eq!(sample(&hello, "Hello")["api_tls"], json!(true));
    let state = same(&svc, &Request::get("/api/v1/state").bearer(&token));
    assert_eq!(sample(&state, "State")["caller"], "device");
    assert_frame_headers(&state);
    let sandboxes = same(&svc, &Request::get("/api/v1/sandboxes").bearer(&token));
    assert_eq!(sandboxes.status, 200);
    let invite = tls(
        addr(&svc),
        &post("/api/v1/auth/invite", json!({})).bearer(&token),
    );
    sample(&invite, "Invite");
    // The guards of the pipeline, each with its own refusal.
    let mut many = Request::get("/api/v1/hello");
    for i in 0..200 {
        many = many.header(&format!("X-{i}"), "1");
    }
    let big = post("/api/v1/auth/pair", json!({"code": "x".repeat(2 << 20)}));
    for (req, status) in [
        (Request::get("/api/v1/state"), 401),
        (Request::get("/api/v1/state").bearer("not-a-token"), 401),
        (many, 431),
        (
            Request::get("/api/v1/hello").set("Host", "evil.example"),
            421,
        ),
        (Request::get("/api/v1/hello").without("Host"), 421),
        (Request::get("/api/v1/nothing").bearer(&token), 404),
        (Request::new("PUT", "/api/v1/state").bearer(&token), 405),
        (Request::get("/api/v1/state?x=1").bearer(&token), 400),
        (big, 413),
        (
            post("/api/v1/auth/invite", json!({}))
                .header("Origin", "https://evil.example")
                .bearer(&token),
            403,
        ),
    ] {
        let answer = same(&svc, &req);
        assert_eq!(answer.status, status, "{} {}", req.method, req.target);
        assert_frame_headers(&answer);
    }
    svc.stop().unwrap();
}

/// Loopback, the user's own socket and a live session: the local caller over
/// http, nobody over TLS.
#[test]
fn test_a_local_session_is_nobody_over_tls() {
    covers!("F-SVC-07", "R-LOC-04");
    let world = World::new();
    let svc = start_local(&world, None);
    let cookie = session(&svc);
    let with = |req: Request| req.set("Host", &host_of(&svc)).header("Cookie", &cookie);
    let state = || with(Request::get("/api/v1/state"));
    assert_eq!(tcp(loopback(&svc), &state()).json()["caller"], "local");
    tls(loopback(&svc), &state()).refused(401, "unauthorized");
    let token = token(&world);
    let origin = format!("https://{}", host_of(&svc));
    for (id, path) in LOCAL_ROUTES {
        let req = || with(Request::post(path, "{}")).header("Origin", &origin);
        assert_eq!(tcp(loopback(&svc), &req()).status, 200, "{id}");
        tls(loopback(&svc), &req()).refused(401, "unauthorized");
        tls(loopback(&svc), &req().bearer(&token)).refused(403, "local_only");
    }
    // The token beside the cookie is a device, not the person at the desktop.
    let device = tls(loopback(&svc), &state().bearer(&token));
    assert_eq!(device.json()["caller"], "device");
    // Neither way to a local session answers.
    tls(
        loopback(&svc),
        &with(Request::post("/api/v1/auth/local-ticket", "{}")),
    )
    .refused(403, "local_only");
    assert_eq!(
        tls(loopback(&svc), &with(Request::get("/local"))).status,
        404
    );
    svc.stop().unwrap();
}

#[test]
fn test_the_cookie_of_a_browser_is_nobody_over_tls() {
    covers!("F-SVC-07");
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    let cookie = format!("podstage_token={token}");
    let signed = |path: &str| Request::get(path).header("Cookie", &cookie);
    assert_eq!(send(&svc, &signed("/api/v1/state")).status, 200);
    tls(addr(&svc), &signed("/api/v1/state")).refused(401, "unauthorized");
    let logout = post("/api/v1/auth/logout", json!({})).header("Cookie", &cookie);
    tls(addr(&svc), &logout).refused(401, "unauthorized");
    // Not signed out by that.
    assert_eq!(send(&svc, &signed("/api/v1/state")).status, 200);
    // Another scheme than Bearer is no token, and no cookie stands in.
    let basic = signed("/api/v1/state").header("Authorization", "Basic eDp5");
    tls(addr(&svc), &basic).refused(401, "unauthorized");
    svc.stop().unwrap();
}

/// Every route that hands a token out or ends one, with no cookie on the way.
#[test]
fn test_no_answer_over_tls_sets_a_cookie() {
    covers!("F-SVC-07", "R-AUT-08");
    crate::calls!("auth.request", "devices.allow");
    let world = World::new();
    let svc = start(&world);
    let code = invite_code(&svc);
    let ask = json!({"code": code, "device": "steamdeck"});
    let paired = tls(addr(&svc), &post("/api/v1/auth/pair", ask));
    let first = sample(&paired, "Token")["token"].clone();
    assert_eq!(paired.header("Set-Cookie"), None);
    let state = |token: &Value| {
        let req = Request::get("/api/v1/state").bearer(token.as_str().unwrap());
        tls(addr(&svc), &req).status
    };
    assert_eq!(state(&first), 200);

    let asked = send(
        &svc,
        &post("/api/v1/auth/request", json!({"device": "tablet"})),
    );
    let ticket = sample(&asked, "AccessTicket");
    let allow = format!(
        "/api/v1/auth/requests/{}/allow",
        ticket["id"].as_str().unwrap()
    );
    assert_eq!(local(&svc, &post(&allow, json!({}))).status, 200);
    let poll = |cookie: bool| {
        let ask = json!({"id": ticket["id"], "poll": ticket["poll"], "cookie": cookie});
        tls(addr(&svc), &post("/api/v1/auth/request/poll", ask))
    };
    // The token would go into a cookie nobody gets: refused before it is made.
    poll(true).refused(400, "invalid");
    let picked = poll(false);
    assert_eq!(picked.header("Set-Cookie"), None);
    let second = sample(&picked, "AccessPollState")["token"].clone();
    assert_eq!(state(&second), 200);

    let logout = post("/api/v1/auth/logout", json!({})).bearer(first.as_str().unwrap());
    let ended = tls(addr(&svc), &logout);
    assert_eq!((ended.status, ended.header("Set-Cookie")), (200, None));
    assert_eq!(state(&first), 401);
    svc.stop().unwrap();
}

fn request_for(method: Method, path: &str) -> Request {
    let path = path.replace(['{', '}'], "");
    match method {
        Method::Get => Request::get(&path),
        _ => Request {
            method: method.as_str().to_owned(),
            ..Request::post(&path, "{}")
        },
    }
}

/// Every route, for a device that only plays and for one that manages: the
/// refusals are those over http, and none of a local or socket route is
/// missing on loopback.
#[test]
fn test_the_rights_of_a_device_are_the_same_over_tls() {
    covers!("F-SVC-07", "F-DEV-14");
    let world = World::new();
    let svc = start(&world);
    let player = signed_in(&world, "tablet", DeviceRight::Play);
    let manager = token(&world);
    let api = ROUTES.iter().filter(|r| r.path.starts_with("/api/"));
    let mut asked = 0;
    for route in api.filter(|r| r.id != "auth.logout") {
        let answer = |token: &str| {
            let answer = tls(
                addr(&svc),
                &request_for(route.method, route.path).bearer(token),
            );
            (
                answer.status,
                String::from_utf8_lossy(&answer.body).into_owned(),
            )
        };
        let (status, body) = answer(&player);
        match route.caller {
            Caller::Manage => assert!(
                status == 403 && body.contains("manage_only"),
                "{}: {body}",
                route.id
            ),
            Caller::Local | Caller::Socket => {
                for (status, body) in [(status, body), answer(&manager)] {
                    assert!(
                        status == 403 && body.contains("local_only"),
                        "{}: {body}",
                        route.id
                    );
                }
            }
            Caller::Open | Caller::Device => assert_ne!(status, 401, "{}", route.id),
        }
        asked += 1;
    }
    assert!(asked > 60, "{asked}");
    svc.stop().unwrap();
}

#[test]
fn test_the_sign_in_limits_count_both_ways_together() {
    covers!("F-SVC-07", "R-AUT-09");
    let world = World::new();
    let svc = start(&world);
    let code = invite_code(&svc);
    let wrong = if code == "AAAAAA" { "BBBBBB" } else { "AAAAAA" };
    let ask = |code: &str| post("/api/v1/auth/pair", json!({"code": code, "device": "x"}));
    for i in 0..limits::INVITE_TRIES {
        let answer = if i % 2 == 0 {
            pair(&svc, wrong, "x")
        } else {
            tls(addr(&svc), &ask(wrong))
        };
        assert_eq!(answer.status / 100, 4, "{answer:?}");
    }
    for answer in [tls(addr(&svc), &ask(&code)), pair(&svc, &code, "x")] {
        assert_eq!(answer.code(), "no_invite", "the tries are spent");
    }
    // One address asks for access, whichever way it asks.
    let request = || post("/api/v1/auth/request", json!({"device": "tablet"}));
    let first = sample(&send(&svc, &request()), "AccessTicket");
    let withdrawn = json!({"id": first["id"], "poll": first["poll"]});
    let cancel = post("/api/v1/auth/request/cancel", withdrawn);
    assert_eq!(tls(addr(&svc), &cancel).status, 200);
    let answer = tls(addr(&svc), &request());
    assert_eq!(answer.code(), "too_many", "within the same half minute");
    svc.stop().unwrap();
}

/// Both the play right and manage, over TLS alone, and only as long as the
/// card is armed.
#[test]
fn test_the_address_that_wakes_the_host_is_told_to_signed_in_devices_only() {
    covers!("F-SVC-08");
    let world = World::new();
    world.config(LAN_ON);
    let armed = Arc::new(AtomicBool::new(true));
    let (now, asked) = (armed.clone(), Arc::new(Mutex::new(Vec::new())));
    let seen = asked.clone();
    let card: WakeLookup = Arc::new(move |address| {
        seen.lock().unwrap().push(address);
        let mac = "02:00:5e:10:00:0f".parse().unwrap();
        now.load(Ordering::SeqCst).then_some(mac)
    });
    let svc = start_with(
        &world,
        ServeOpts {
            wake: Some(card),
            ..opts()
        },
    );
    let state = Request::get("/api/v1/state");
    for (name, right) in [("tablet", DeviceRight::Play), ("deck", DeviceRight::Manage)] {
        let token = signed_in(&world, name, right);
        armed.store(true, Ordering::SeqCst);
        let req = Request::get("/api/v1/state").bearer(&token);
        let told = tls(addr(&svc), &req);
        assert_eq!(sample(&told, "State")["wake"], "02:00:5e:10:00:0f");
        // In plain nobody gets it, a browser neither.
        assert_eq!(send(&svc, &req).json().get("wake"), None);
        armed.store(false, Ordering::SeqCst);
        assert_eq!(tls(addr(&svc), &req).json().get("wake"), None);
    }
    armed.store(true, Ordering::SeqCst);
    // Asked about the address each request reached.
    let reached = addr(&svc).ip();
    assert!(asked.lock().unwrap().iter().all(|at| *at == reached));
    tls(addr(&svc), &state).refused(401, "unauthorized");
    let hello = tls(addr(&svc), &Request::get("/api/v1/hello")).json();
    assert!(!hello.to_string().contains("02:00:5e"), "{hello}");
    assert_eq!(local(&svc, &state).json().get("wake"), None);
    svc.stop().unwrap();
}

//! The auth routes and the invite page: sign-in, access requests, the
//! invite and sign-out, over TCP and the socket.

mod common;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use common::invites::{assert_never_logged, invite_code, pair, post, sample};
use common::{Answer, LAN_ON, Request, assert_frame_headers, local, send, start, token};
use podstage_testkit::{World, covers, logs};
use serde_json::{Value, json};

const IP_ADDR: [&str; 6] = ["-4", "-o", "addr", "show", "scope", "global"];
const CLEARED: &str = "podstage_token=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0";

fn store(world: &World, name: &str) -> PathBuf {
    world.paths().state_dir().join("web").join(name)
}

fn ask(svc: &podstage_service::Running, device: &str) -> Answer {
    send(
        svc,
        &post("/api/v1/auth/request", json!({"device": device})),
    )
}

fn poll(svc: &podstage_service::Running, ticket: &Value, cookie: bool) -> Answer {
    send(
        svc,
        &post(
            "/api/v1/auth/request/poll",
            json!({"id": ticket["id"], "poll": ticket["poll"], "cookie": cookie}),
        ),
    )
}

#[test]
fn test_pair_returns_the_token_and_a_strict_httponly_cookie() {
    covers!("R-AUT-08", "T-AUT-10");
    logs::capture();
    let world = World::new();
    let svc = start(&world);
    let code = invite_code(&svc);
    let answer = pair(&svc, &code, "steamdeck");
    let token = sample(&answer, "Token")["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        answer.all("Set-Cookie"),
        vec![format!(
            "podstage_token={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000"
        )]
    );
    assert_eq!(answer.header("Location"), None);
    assert_frame_headers(&answer);
    let state = send(
        &svc,
        &Request::get("/api/v1/state").header("Cookie", &format!("podstage_token={token}")),
    );
    assert_eq!(state.status, 200);
    assert_never_logged(&[&token, &code]);
    svc.stop().unwrap();
}

#[test]
fn test_pair_refusals() {
    let world = World::new();
    let svc = start(&world);
    send(
        &svc,
        &post(
            "/api/v1/auth/pair?x=1",
            json!({"code": "A", "device": "tablet"}),
        ),
    )
    .refused(400, "invalid");
    pair(&svc, "AAAAAA", "tablet").refused(403, "no_invite");
    let code = invite_code(&svc);
    pair(&svc, &code, "").refused(403, "bad_device");
    let wrong = if code == "AAAAAA" { "BBBBBB" } else { "AAAAAA" };
    pair(&svc, wrong, "tablet").refused(403, "bad_code");
    fs::write(store(&world, "devices.json"), "{").unwrap();
    pair(&svc, &code, "tablet").refused(500, "store_invalid");
    svc.stop().unwrap();
}

#[test]
fn test_the_request_flow_over_two_connections() {
    covers!("R-AUT-08", "R-AUT-10", "T-API-04");
    crate::calls!(
        "auth.request",
        "auth.request_poll",
        "devices.requests",
        "devices.allow"
    );
    logs::capture();
    let world = World::new();
    let svc = start(&world);
    let host = token(&world);

    // The new device asks, polls and waits.
    let ticket = sample(&ask(&svc, "tablet"), "AccessTicket");
    let pending = sample(&poll(&svc, &ticket, false), "AccessPollState");
    assert_eq!(pending, json!({"state": "pending"}));

    // The host sees the request and allows it.
    let list = sample(
        &send(&svc, &Request::get("/api/v1/auth/requests").bearer(&host)),
        "AccessRequestList",
    );
    assert_eq!(list["enabled"], true);
    assert_eq!(list["requests"][0]["id"], ticket["id"]);
    assert_eq!(list["requests"][0]["check"], ticket["check"]);
    assert_eq!(list["requests"][0]["name"], "tablet");
    assert_eq!(list["requests"][0]["address"], "127.0.0.1");
    let id = ticket["id"].as_str().unwrap();
    let allowed = send(
        &svc,
        &post(&format!("/api/v1/auth/requests/{id}/allow"), json!({})).bearer(&host),
    );
    sample(&allowed, "Empty");

    // The pickup: the token once, in the body, no cookie.
    let picked = poll(&svc, &ticket, false);
    let body = sample(&picked, "AccessPollState");
    assert_eq!(body["state"], "allowed");
    let new = body["token"].as_str().unwrap().to_owned();
    assert!(picked.all("Set-Cookie").is_empty());
    assert_eq!(picked.header("Location"), None);
    let state = send(&svc, &Request::get("/api/v1/state").bearer(&new));
    assert_eq!(state.status, 200);
    let again = sample(&poll(&svc, &ticket, false), "AccessPollState");
    assert_eq!(again, json!({"state": "unknown"}));
    let secret = ticket["poll"].as_str().unwrap();
    assert_never_logged(&[&new, secret, &host]);
    svc.stop().unwrap();
}

#[test]
fn test_a_cookie_poll_hands_the_token_over_as_the_cookie_only() {
    covers!("R-AUT-08", "T-API-04");
    logs::capture();
    let world = World::new();
    let svc = start(&world);
    let ticket = sample(&ask(&svc, "tablet"), "AccessTicket");
    let id = ticket["id"].as_str().unwrap();
    local(
        &svc,
        &post(&format!("/api/v1/auth/requests/{id}/allow"), json!({})),
    );
    // Cross-site, the poll is refused before it mints anything.
    let cross = send(
        &svc,
        &post(
            "/api/v1/auth/request/poll",
            json!({"id": ticket["id"], "poll": ticket["poll"], "cookie": true}),
        )
        .header("Origin", "http://evil.example"),
    );
    cross.refused(403, "bad_origin");
    assert!(cross.all("Set-Cookie").is_empty());
    let answer = poll(&svc, &ticket, true);
    assert_eq!(
        sample(&answer, "AccessPollState"),
        json!({"state": "allowed"})
    );
    let cookie = answer.header("Set-Cookie").unwrap().to_owned();
    let token = cookie
        .strip_prefix("podstage_token=")
        .and_then(|c| c.split(';').next())
        .unwrap()
        .to_owned();
    assert!(cookie.ends_with("; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000"));
    let state = send(&svc, &Request::get("/api/v1/state").bearer(&token));
    assert_eq!(state.status, 200);
    assert_never_logged(&[&token, ticket["poll"].as_str().unwrap()]);
    svc.stop().unwrap();
}

#[test]
fn test_poll_and_cancel_answer_alike_for_what_does_not_exist() {
    covers!("R-AUT-10");
    crate::calls!("auth.request_cancel");
    let world = World::new();
    let svc = start(&world);
    let ticket = sample(&ask(&svc, "tablet"), "AccessTicket");
    let wrong_secret = json!({"id": ticket["id"], "poll": "0".repeat(64)});
    let unknown_id = json!({"id": "00000000", "poll": ticket["poll"]});
    for body in [&wrong_secret, &unknown_id] {
        let answer = send(&svc, &post("/api/v1/auth/request/poll", body.clone()));
        assert_eq!(
            sample(&answer, "AccessPollState"),
            json!({"state": "unknown"})
        );
        let answer = send(&svc, &post("/api/v1/auth/request/cancel", body.clone()));
        assert_eq!(sample(&answer, "Empty"), json!({}));
    }
    let own = json!({"id": ticket["id"], "poll": ticket["poll"]});
    for _ in 0..2 {
        let answer = send(&svc, &post("/api/v1/auth/request/cancel", own.clone()));
        assert_eq!(sample(&answer, "Empty"), json!({}));
    }
    assert_eq!(
        sample(&poll(&svc, &ticket, false), "AccessPollState"),
        json!({"state": "unknown"})
    );
    send(&svc, &post("/api/v1/auth/request/cancel?x=1", own)).refused(400, "invalid");
    svc.stop().unwrap();
}

#[test]
fn test_request_refusals() {
    let world = World::new();
    let svc = start(&world);
    send(
        &svc,
        &post("/api/v1/auth/request?x=1", json!({"device": "tablet"})),
    )
    .refused(400, "invalid");
    ask(&svc, "").refused(403, "bad_device");
    sample(&ask(&svc, "tablet"), "AccessTicket");
    ask(&svc, "steamdeck").refused(429, "too_many");
    world.advance(Duration::from_secs(31));
    ask(&svc, "steamdeck").refused(409, "request_pending");
    world.config(&format!("{LAN_ON}access_requests = false\n"));
    ask(&svc, "steamdeck").refused(403, "requests_off");
    svc.stop().unwrap();
}

#[test]
fn test_poll_refusals() {
    let world = World::new();
    let svc = start(&world);
    let ticket = sample(&ask(&svc, "tablet"), "AccessTicket");
    let id = ticket["id"].as_str().unwrap();
    local(
        &svc,
        &post(&format!("/api/v1/auth/requests/{id}/allow"), json!({})),
    );
    send(
        &svc,
        &post(
            "/api/v1/auth/request/poll?x=1",
            json!({"id": id, "poll": ticket["poll"]}),
        ),
    )
    .refused(400, "invalid");
    // A stored name no device could have.
    let requests = store(&world, "requests.json");
    let stored = fs::read_to_string(&requests).unwrap();
    fs::write(&requests, stored.replace("\"tablet\"", "\"\"")).unwrap();
    poll(&svc, &ticket, false).refused(403, "bad_device");
    fs::write(&requests, stored).unwrap();
    fs::write(store(&world, "devices.json"), "{").unwrap();
    poll(&svc, &ticket, false).refused(500, "store_invalid");
    svc.stop().unwrap();
}

#[test]
fn test_invite_urls_and_the_link_invite() {
    let world = World::new();
    world
        .run()
        .on("ip", IP_ADDR)
        .ok("2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n");
    let svc = start(&world);
    let port = svc.tcp_addr().unwrap().port();
    let device = token(&world);

    // The host's own browser: the first base url.
    let invite = sample(
        &local(&svc, &post("/api/v1/auth/invite", json!({}))),
        "Invite",
    );
    let code = invite["code"].as_str().unwrap();
    let loopback = format!("http://127.0.0.1:{port}/i/{code}");
    assert_eq!(invite["url"], loopback);
    assert_eq!(invite["urls"], json!([loopback]));
    assert_eq!(invite["device"], Value::Null);

    // Another device: the address its browser used.
    let answer = send(
        &svc,
        &post("/api/v1/auth/invite", json!({"link": true}))
            .set("Host", &format!("192.168.1.50:{port}"))
            .bearer(&device),
    );
    let invite = sample(&answer, "Invite");
    let code = invite["code"].as_str().unwrap();
    assert_eq!(
        invite["url"],
        format!("http://192.168.1.50:{port}/i/{code}")
    );
    assert_eq!(invite["device"], "steamdeck");
    svc.stop().unwrap();
}

#[test]
fn test_invite_refusals_and_device_routes_need_a_token() {
    let world = World::new();
    let svc = start(&world);
    let device = token(&world);
    send(&svc, &post("/api/v1/auth/invite", json!({}))).refused(401, "unauthorized");
    send(&svc, &post("/api/v1/auth/logout", json!({}))).refused(401, "unauthorized");
    local(&svc, &post("/api/v1/auth/invite", json!({"link": true}))).refused(400, "invalid");
    local(&svc, &post("/api/v1/auth/logout", json!({}))).refused(400, "invalid");
    fs::write(store(&world, "devices.json"), "{").unwrap();
    send(
        &svc,
        &post("/api/v1/auth/invite", json!({"link": true})).bearer(&device),
    )
    .refused(500, "store_invalid");
    svc.stop().unwrap();
}

#[test]
fn test_logout_ends_the_calling_token_and_clears_the_cookie() {
    crate::calls!("auth.logout");
    let world = World::new();
    let svc = start(&world);
    let device = token(&world);
    let answer = send(
        &svc,
        &post("/api/v1/auth/logout", json!({})).bearer(&device),
    );
    assert_eq!(sample(&answer, "Empty"), json!({}));
    assert_eq!(answer.all("Set-Cookie"), vec![CLEARED]);
    send(&svc, &Request::get("/api/v1/state").bearer(&device)).refused(401, "unauthorized");
    svc.stop().unwrap();
}

#[test]
fn test_the_invite_page_spends_nothing_and_reflects_no_markup() {
    covers!("T-AUT-09", "T-AUT-10");
    crate::calls!(
        "open.invite_page",
        "auth.pair",
        "auth.invite",
        "devices.list"
    );
    logs::capture();
    let world = World::new();
    let svc = start(&world);
    let code = invite_code(&svc);
    let lower = code.to_lowercase();
    let page = send(&svc, &Request::get(&format!("/i/{lower}")));
    assert_eq!(page.status, 200);
    assert_eq!(page.header("Cache-Control"), Some("no-store"));
    assert_frame_headers(&page);
    let text = String::from_utf8(page.body.clone()).unwrap();
    assert!(text.contains(&code), "{text}");
    assert!(text.contains("podstage at localhost"), "{text}");
    assert!(!text.contains("{{"), "{text}");
    // The client links name the invite's own routes, with its code.
    assert!(
        text.contains(&format!("href=\"/i/{code}/client\"")),
        "{text}"
    );
    assert!(
        text.contains(&format!("/i/{code}/install.sh | sh")),
        "{text}"
    );
    assert!(!text.contains("/client/"), "{text}");
    for _ in 0..6 {
        send(&svc, &Request::get("/i/ZZZZZZ"));
    }
    send(
        &svc,
        &Request::get(&format!("/i/{code}")).set("Host", "<script>"),
    )
    .refused(421, "wrong_host");
    // The invite is still live, and a markup name comes back as JSON text.
    let answer = pair(&svc, &code, "<b>tablet</b>");
    sample(&answer, "Token");
    let list = local(&svc, &Request::get("/api/v1/auth/devices"));
    assert_eq!(list.header("Content-Type"), Some("application/json"));
    assert_eq!(list.json()["devices"][0]["name"], "<b>tablet</b>");
    assert_never_logged(&[&code]);
    svc.stop().unwrap();
}

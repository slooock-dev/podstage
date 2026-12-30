//! The local caller rule of four parts: every way a caller must never
//! become local is tried here and refused.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use hyper::Method;
use hyper::header::{COOKIE, HOST, HeaderMap, HeaderValue, ORIGIN};
use podstage_proto::api::{Method as RouteMethod, ROUTES};
use podstage_service::ServeOpts;
use podstage_service::guards::{self, Authority, Peer, Verdict};
use podstage_service::local::{LOCAL_COOKIE, Tickets};
use podstage_testkit::{World, covers, lan_ip};
use serde_json::Value;

use crate::common;
use crate::common::local_session::*;
use crate::common::{Request, echo, local, start_with, tcp, token};

#[test]
fn test_local_cookie_passes_the_local_routes() {
    covers!("R-LOC-04", "R-LOC-07");
    crate::calls!(
        "auth.local_ticket",
        "auth.local_open",
        "play.state",
        "sandboxes.host_login_prepare",
        "sandboxes.host_login_finish",
        "settings.quit",
        "settings.appimage_place",
        "sandboxes.host_login_run",
        "setup.fix_run",
        "setup.uninstall_run"
    );
    // The real owner lookup: the kernel's socket tables name this process.
    let world = World::new();
    let svc = start_local(&world, None);
    let cookie = session(&svc);
    let origin = origin(&svc);
    for (id, path) in LOCAL_ROUTES {
        let answer = post_local(&svc, path, Some(&cookie), Some(&origin));
        assert_eq!(
            answer.status,
            200,
            "{id}: {}",
            String::from_utf8_lossy(&answer.body)
        );
        post_local(&svc, path, None, Some(&origin)).refused(401, "unauthorized");
    }
    assert_eq!(state_with(&svc, &cookie), (200, Some("local".to_owned())));
    // Several cookies of that name (another port of 127.0.0.1 set one):
    // the live one counts.
    let several = format!("{LOCAL_COOKIE}=00; {cookie}");
    assert_eq!(state_with(&svc, &several).1.as_deref(), Some("local"));
    svc.stop().unwrap();
}

#[test]
fn test_each_part_of_the_rule_fails_alone() {
    covers!("R-LOC-04");
    let tickets = Tickets::new();
    let world = World::new();
    let ctx = world.ctx();
    let me = 1000;
    let lo = |port| SocketAddr::from(([127, 0, 0, 1], port));
    let peer = Peer {
        addr: lo(40000),
        local: Some(lo(47900)),
        owner: Some(me),
    };
    let t = tickets.issue(&ctx, None, None).unwrap();
    let headers = HeaderMap::new();
    let host = Authority {
        name: "127.0.0.1".to_owned(),
        port: Some(47900),
    };
    let value = tickets
        .trade(&ctx, t.as_str(), Some(&peer), me, &headers, &host)
        .unwrap()
        .value()
        .to_owned();
    let request = |host: &str, origin: Option<&str>, cookie: &str| {
        let mut h = HeaderMap::new();
        h.insert(HOST, HeaderValue::from_str(host).unwrap());
        h.insert(
            COOKIE,
            HeaderValue::from_str(&format!("{LOCAL_COOKIE}={cookie}")).unwrap(),
        );
        if let Some(o) = origin {
            h.insert(ORIGIN, HeaderValue::from_str(o).unwrap());
        }
        h
    };
    let judge = |peer: &Peer, h: &HeaderMap, method: Method| {
        let authority = guards::host(h).unwrap();
        guards::local_rule(peer, me, h, &authority, &method, |v| {
            tickets.live(&ctx, v.iter().copied())
        })
    };
    let good = request("127.0.0.1:47900", Some("http://127.0.0.1:47900"), &value);
    assert!(matches!(judge(&peer, &good, Method::POST), Verdict::Local));
    assert!(matches!(
        judge(
            &peer,
            &request("localhost:47900", None, &value),
            Method::GET
        ),
        Verdict::Local
    ));

    // (1) a LAN peer, a LAN arrival address, an IPv4-mapped LAN peer.
    for p in [
        Peer {
            addr: "192.168.1.50:40000".parse().unwrap(),
            ..peer
        },
        Peer {
            local: Some("192.168.1.50:47900".parse().unwrap()),
            ..peer
        },
        Peer {
            addr: "[::ffff:192.168.1.50]:40000".parse().unwrap(),
            ..peer
        },
    ] {
        assert!(
            matches!(judge(&p, &good, Method::POST), Verdict::Device),
            "{p:?}"
        );
    }
    // An IPv4-mapped loopback peer is judged by its IPv4 address.
    let mapped = Peer {
        addr: "[::ffff:127.0.0.1]:40000".parse().unwrap(),
        ..peer
    };
    assert!(matches!(
        judge(&mapped, &good, Method::POST),
        Verdict::Local
    ));
    // (2) another user, an owner not read.
    for p in [
        Peer {
            owner: Some(me + 1),
            ..peer
        },
        Peer {
            owner: None,
            ..peer
        },
    ] {
        assert!(
            matches!(judge(&p, &good, Method::POST), Verdict::Device),
            "{p:?}"
        );
    }
    // (3) no live session.
    let stale = request(
        "127.0.0.1:47900",
        Some("http://127.0.0.1:47900"),
        &"0".repeat(64),
    );
    assert!(matches!(
        judge(&peer, &stale, Method::POST),
        Verdict::Device
    ));
    // (4) a Host that names no loopback address (a LAN name, a rebound
    // name), a foreign Origin, no Origin on a change.
    let refused =
        |h: &HeaderMap, method: Method, code: podstage_proto::Code| match judge(&peer, h, method) {
            Verdict::Refused(r) => assert_eq!(r.code, code),
            other => panic!("{other:?}"),
        };
    use podstage_proto::Code::{BadOrigin, WrongHost};
    refused(
        &request(
            "192.168.1.50:47900",
            Some("http://192.168.1.50:47900"),
            &value,
        ),
        Method::POST,
        WrongHost,
    );
    refused(
        &request("rebind.example:47900", None, &value),
        Method::GET,
        WrongHost,
    );
    refused(
        &request("127.0.0.1:47900", Some("http://example.org"), &value),
        Method::GET,
        BadOrigin,
    );
    refused(
        &request("127.0.0.1:47900", Some("http://127.0.0.1:1"), &value),
        Method::POST,
        BadOrigin,
    );
    refused(
        &request("127.0.0.1:47900", None, &value),
        Method::POST,
        BadOrigin,
    );
    refused(
        &request("127.0.0.1:47900", None, &value),
        Method::DELETE,
        BadOrigin,
    );
}

/// (1) and (2) come before the cookie: for a peer of another user, a
/// live cookie with a foreign Origin is a device caller (the cookie is
/// never read), not a refusal by the Origin check behind it.
#[test]
fn test_the_cookie_is_not_read_for_a_foreign_peer() {
    covers!("R-LOC-04");
    let tickets = Tickets::new();
    let world = World::new();
    let ctx = world.ctx();
    let me = 1000;
    let lo = |port| SocketAddr::from(([127, 0, 0, 1], port));
    let peer = Peer {
        addr: lo(40000),
        local: Some(lo(47900)),
        owner: Some(me),
    };
    let host = Authority {
        name: "127.0.0.1".to_owned(),
        port: Some(47900),
    };
    let t = tickets.issue(&ctx, None, None).unwrap();
    let value = tickets
        .trade(&ctx, t.as_str(), Some(&peer), me, &HeaderMap::new(), &host)
        .unwrap()
        .value()
        .to_owned();
    let mut h = HeaderMap::new();
    h.insert(HOST, HeaderValue::from_static("127.0.0.1:47900"));
    h.insert(
        COOKIE,
        HeaderValue::from_str(&format!("{LOCAL_COOKIE}={value}")).unwrap(),
    );
    h.insert(ORIGIN, HeaderValue::from_static("http://example.org"));
    let authority = guards::host(&h).unwrap();
    let read = std::cell::Cell::new(false);
    let foreign = Peer {
        owner: Some(me + 1),
        ..peer
    };
    let verdict = guards::local_rule(&foreign, me, &h, &authority, &Method::POST, |v| {
        read.set(true);
        tickets.live(&ctx, v.iter().copied())
    });
    assert!(matches!(verdict, Verdict::Device), "{verdict:?}");
    assert!(!read.get(), "the cookie was read for a foreign peer");
    // The same request from the service's own user is refused by its
    // Origin: the order above is what keeps it a device.
    let verdict = guards::local_rule(&peer, me, &h, &authority, &Method::POST, |v| {
        tickets.live(&ctx, v.iter().copied())
    });
    assert!(matches!(verdict, Verdict::Refused(_)), "{verdict:?}");
}

/// A cookie the trade request carried is never adopted: the session is a
/// new value, and the carried one stays no session.
#[test]
fn test_a_carried_cookie_value_never_becomes_a_session() {
    covers!("R-LOC-05");
    let world = World::new();
    let svc = start_local(&world, None);
    let chosen = format!("{LOCAL_COOKIE}={}", "ab".repeat(32));
    let (t, _) = ticket(&svc, "{}");
    let answer = tcp(
        loopback(&svc),
        &Request::get(&format!("/local?t={t}"))
            .set("Host", &host_of(&svc))
            .header("Cookie", &chosen),
    );
    let made = cookie_of(&answer);
    assert_ne!(made, chosen);
    assert_eq!(state_with(&svc, &made), (200, Some("local".to_owned())));
    let origin = origin(&svc);
    post_local(&svc, "/api/v1/service/quit", Some(&chosen), Some(&origin))
        .refused(401, "unauthorized");
    assert_eq!(state_with(&svc, &chosen).0, 401);
    svc.stop().unwrap();
}

#[test]
fn test_cookie_from_a_lan_peer_is_a_device_caller() {
    covers!("R-LOC-04");
    let world = World::new();
    let me = own_uid(&world);
    let owner = Arc::new(AtomicU32::new(me));
    world.config(common::LAN_ON);
    let svc = start_with(
        &world,
        ServeOpts {
            tcp: Some(SocketAddr::from(([0, 0, 0, 0], 0))),
            stand_ins: LOCAL_ROUTES
                .iter()
                .map(|(id, _)| (*id, echo as _))
                .collect(),
            owner: Some(fake_owner(&owner)),
            ..ServeOpts::default()
        },
    );
    let cookie = session(&svc);
    let Some(ip) = lan_ip() else {
        eprintln!(
            "no LAN address: the peer part is judged by test_each_part_of_the_rule_fails_alone"
        );
        svc.stop().unwrap();
        return;
    };
    let port = svc.tcp_addr().unwrap().port();
    let at = SocketAddr::new(ip, port);
    let (_, path) = LOCAL_ROUTES[2];
    for host in ["localhost".to_owned(), format!("127.0.0.1:{port}")] {
        let answer = tcp(
            at,
            &Request::post(path, "{}")
                .set("Host", &host)
                .header("Cookie", &cookie)
                .header("Origin", &format!("http://{host}"))
                .header("X-Forwarded-For", "127.0.0.1")
                .header("Forwarded", "for=127.0.0.1"),
        );
        answer.refused(401, "unauthorized");
        let state = tcp(
            at,
            &Request::get("/api/v1/state")
                .set("Host", &host)
                .header("Cookie", &cookie),
        );
        state.refused(401, "unauthorized");
    }
    // With a device token it is that device, never the local caller.
    let device = token(&world);
    let answer = tcp(
        at,
        &Request::get("/api/v1/state")
            .set("Host", "localhost")
            .header("Cookie", &cookie)
            .bearer(&device),
    );
    assert_eq!(answer.json()["caller"], Value::from("device"));
    let refused = tcp(
        at,
        &Request::post(path, "{}")
            .set("Host", "localhost")
            .header("Cookie", &cookie)
            .header("Origin", "http://localhost")
            .bearer(&device),
    );
    refused.refused(403, "local_only");
    svc.stop().unwrap();
}

#[test]
fn test_cookie_with_a_foreign_origin_or_host_is_refused() {
    covers!("R-LOC-04");
    let world = World::new();
    // The Host guard looks up the LAN addresses for a name it does not know.
    world
        .run()
        .on("ip", ["-4", "-o", "addr", "show", "scope", "global"])
        .ok("");
    let svc = start_local(&world, None);
    let cookie = session(&svc);
    let (_, path) = LOCAL_ROUTES[2];
    post_local(&svc, path, Some(&cookie), Some("http://example.org")).refused(403, "bad_origin");
    post_local(&svc, path, Some(&cookie), Some("null")).refused(403, "bad_origin");
    // A change without Origin did not come from the page.
    post_local(&svc, path, Some(&cookie), None).refused(403, "bad_origin");
    let read = tcp(
        loopback(&svc),
        &Request::get("/api/v1/state")
            .set("Host", &host_of(&svc))
            .header("Cookie", &cookie)
            .header("Origin", "http://example.org"),
    );
    read.refused(403, "bad_origin");
    // DNS rebinding: a name that is no loopback name.
    let rebound = tcp(
        loopback(&svc),
        &Request::get("/api/v1/state")
            .set(
                "Host",
                &format!("rebind.example:{}", svc.tcp_addr().unwrap().port()),
            )
            .header("Cookie", &cookie),
    );
    rebound.refused(421, "wrong_host");
    svc.stop().unwrap();
}

#[test]
fn test_a_device_token_on_loopback_stays_a_device() {
    covers!("R-LOC-04", "R-LOC-07");
    // A reverse proxy of the same user, or a device's token sent from this
    // machine: loopback and the user's own uid, but no session cookie.
    let world = World::new();
    let svc = start_local(&world, None);
    let device = token(&world);
    let state = tcp(
        loopback(&svc),
        &Request::get("/api/v1/state")
            .set("Host", &host_of(&svc))
            .bearer(&device),
    );
    assert_eq!(state.json()["caller"], Value::from("device"));
    let socket = local(&svc, &Request::get("/api/v1/state"));
    assert_eq!(socket.json()["caller"], Value::from("local"));
    for (id, path) in LOCAL_ROUTES {
        let answer = tcp(
            loopback(&svc),
            &Request::post(path, "{}")
                .set("Host", &host_of(&svc))
                .header("Origin", &origin(&svc))
                .header("Cookie", &format!("{LOCAL_COOKIE}={}", "0".repeat(64)))
                .bearer(&device),
        );
        assert_eq!(answer.code(), "local_only", "{id}");
    }
    svc.stop().unwrap();
}

#[test]
fn test_nothing_on_tcp_mints_a_ticket() {
    covers!("R-LOC-05");
    // A process in a session container: the user's own uid on loopback.
    // Nothing on TCP answers a ticket, with a live session or a token.
    let world = World::new();
    let svc = start_local(&world, None);
    let cookie = session(&svc);
    let device = token(&world);
    let path = "/api/v1/auth/local-ticket";
    post_local(&svc, path, None, None).refused(403, "local_only");
    post_local(&svc, path, Some(&cookie), Some(&origin(&svc))).refused(403, "local_only");
    let with_token = tcp(
        loopback(&svc),
        &Request::post(path, "{}")
            .set("Host", &host_of(&svc))
            .bearer(&device),
    );
    with_token.refused(403, "local_only");
    // `/local` without a ticket sets nothing, also for a live session.
    let answer = tcp(
        loopback(&svc),
        &Request::get("/local")
            .set("Host", &host_of(&svc))
            .header("Cookie", &cookie),
    );
    assert_sign_in_page(&answer);
    svc.stop().unwrap();
}

#[test]
fn test_no_get_route_changes_state() {
    covers!("R-LOC-04");
    // The premise of the cookie limit: a page on another port of 127.0.0.1
    // is same-site, so the browser sends the session cookie with the GETs
    // it makes there (an image, a script, a navigation) without an Origin,
    // and part (4) lets a GET without an Origin pass as local. That is
    // harmless only while no GET route starts a job or answers a local
    // caller only. A GET handler that writes without either is not seen
    // here: it would break the premise silently. `/local` changes state
    // only with a ticket such a page cannot know.
    for route in ROUTES.iter().filter(|r| r.method == RouteMethod::Get) {
        assert_eq!(route.lane, None, "{} starts a job", route.id);
        assert_eq!(route.result, None, "{} answers a job", route.id);
        assert!(
            !route.caller.refuses_devices(),
            "{} is local-only",
            route.id
        );
        assert_eq!(route.status, 200, "{}", route.id);
    }
}

//! The guards of a request, in their order: header count, Host, route,
//! token, caller, query and body, and the headers every answer carries.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use podstage_proto::api::{Body, ROUTES, StartRequest};
use podstage_proto::{Code, Sid};
use podstage_service::routes;
use podstage_service::{Limits, ServeOpts};
use podstage_testkit::{World, covers};
use serde_json::json;

use crate::common;
use crate::common::{
    BODY_ROUTES, Request, assert_frame_headers, echo, opts, send, start, start_body, start_with,
    token,
};

/// The arguments `ip` is asked for the LAN addresses with.
const IP_ADDR: [&str; 6] = ["-4", "-o", "addr", "show", "scope", "global"];

#[test]
fn test_host_guard_stops_dns_rebinding() {
    covers!("R-SRV-01", "F-API-01");
    let world = World::new();
    world.run().on("ip", IP_ADDR).ok("");
    let svc = start(&world);
    let port = svc.tcp_addr().unwrap().port();
    let hello = || Request::get("/api/v1/hello");
    for host in [
        "evil.example",
        "evil.example:80",
        "localhost:x",
        "",
        "127.0.0.2",
    ] {
        let answer = send(&svc, &hello().set("Host", host));
        answer.refused(421, "wrong_host");
        assert_frame_headers(&answer);
    }
    send(&svc, &hello().without("Host")).refused(421, "wrong_host");
    send(&svc, &hello().header("Host", "localhost")).refused(421, "wrong_host");
    for host in [
        "localhost".to_owned(),
        format!("LOCALHOST:{port}"),
        format!("127.0.0.1:{port}"),
        format!("[::1]:{port}"),
    ] {
        let answer = send(&svc, &hello().set("Host", &host));
        assert_eq!(answer.status, 200, "{host}: {answer:?}");
    }
    svc.stop().unwrap();
}

#[test]
fn test_origin_must_name_the_host_on_body_methods() {
    covers!("R-SRV-01", "T-API-03", "T-API-10");
    let world = World::new();
    let svc = start_body(&world);
    let token = token(&world);
    let logout = || Request::post("/api/v1/auth/logout", "{}").bearer(&token);
    for origin in [
        "http://evil.example",
        "http://localhost:81",
        "https://localhost",
        "null",
        "http://[::1",
        "localhost",
        "http://user@localhost",
    ] {
        let answer = send(&svc, &logout().header("Origin", origin));
        answer.refused(403, "bad_origin");
        assert_frame_headers(&answer);
    }
    // The own origin and no origin at all (a bearer client) pass the guard.
    for req in [logout().header("Origin", "http://localhost"), logout()] {
        let answer = send(&svc, &req);
        assert_eq!(answer.status, 200, "{answer:?}");
        assert_frame_headers(&answer);
    }
    // A GET is not asked for its origin.
    let answer = send(
        &svc,
        &Request::get("/api/v1/hello").header("Origin", "http://evil.example"),
    );
    assert_eq!(answer.status, 200);
    assert_frame_headers(&answer);
    svc.stop().unwrap();
}

#[test]
fn test_guards_run_in_their_order() {
    covers!("R-SRV-01", "R-AUT-04");
    let world = World::new();
    world.run().on("ip", IP_ADDR).ok("");
    let svc = start(&world);
    let mut many = Request::get("/api/v1/state").set("Host", "evil.example");
    for i in 0..65 {
        many = many.header(&format!("X-Filler-{i}"), "1");
    }
    // Header count first, then Host, then the route, then the token.
    send(&svc, &many).refused(431, "too_many_headers");
    send(
        &svc,
        &Request::get("/api/v1/state").set("Host", "evil.example"),
    )
    .refused(421, "wrong_host");
    send(&svc, &Request::get("/api/v1/nothing")).refused(404, "not_found");
    let answer = send(&svc, &Request::new("PUT", "/api/v1/state"));
    answer.refused(405, "method_not_allowed");
    assert_eq!(answer.header("Allow"), Some("GET"));
    assert_eq!(answer.json()["error"]["allow"], json!(["GET"]));
    let answer = send(&svc, &Request::new("DELETE", "/api/v1/hello"));
    answer.refused(405, "method_not_allowed");
    send(&svc, &Request::get("/api/v1/state")).refused(401, "unauthorized");
    // 64 headers are fine.
    let mut fine = Request::get("/api/v1/hello");
    for i in 0..62 {
        fine = fine.header(&format!("X-Filler-{i}"), "1");
    }
    assert_eq!(fine.headers.len(), 64);
    assert_eq!(send(&svc, &fine).status, 200);
    svc.stop().unwrap();
}

#[test]
fn test_new_lan_address_is_accepted_without_restart() {
    covers!("T-API-05", "F-API-01");
    let world = World::new();
    world.run().on("ip", IP_ADDR).once().ok("");
    world.run().on("ip", IP_ADDR).ok(
        "2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global dynamic eth0\\       \
         valid_lft 86000sec preferred_lft 86000sec\n",
    );
    let svc = start(&world);
    let hello = || Request::get("/api/v1/hello").set("Host", "192.168.1.50:47900");
    send(&svc, &hello()).refused(421, "wrong_host");
    // The list is kept for 30 s.
    world.advance(Duration::from_secs(29));
    send(&svc, &hello()).refused(421, "wrong_host");
    world.advance(Duration::from_secs(2));
    let answer = send(&svc, &hello());
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(world.run().calls().len(), 2);
    // Names that are always allowed never ask for the addresses.
    send(&svc, &Request::get("/api/v1/hello"));
    assert_eq!(world.run().calls().len(), 2);
    svc.stop().unwrap();
}

#[test]
fn test_body_and_content_type_guards() {
    covers!("T-API-02", "T-API-03", "R-SRV-11");
    let world = World::new();
    let svc = start_body(&world);
    let token = token(&world);
    let logout = || {
        Request::new("POST", "/api/v1/auth/logout")
            .bearer(&token)
            .header("Content-Type", "application/json")
    };
    send(&svc, &logout()).refused(411, "length_required");
    send(
        &svc,
        &logout()
            .header("Transfer-Encoding", "chunked")
            .raw_body(b"2\r\n{}\r\n0\r\n\r\n"),
    )
    .refused(411, "length_required");
    let over = vec![b' '; 1024 * 1024 + 1];
    send(&svc, &logout().body(&over)).refused(413, "too_large");
    send(
        &svc,
        &logout()
            .set("Content-Type", "application/x-www-form-urlencoded")
            .body(b"a=1"),
    )
    .refused(415, "unsupported_type");
    send(&svc, &logout().body(b"[]")).refused(400, "bad_json");
    send(&svc, &logout().body(b"{nope")).refused(400, "bad_json");
    send(&svc, &logout().body(b"")).refused(400, "bad_json");
    // A JSON route refuses an image.
    send(
        &svc,
        &logout().set("Content-Type", "image/png").body(b"\x89PNG"),
    )
    .refused(415, "unsupported_type");
    // A JSON body of exactly the cap passes the body guards.
    let mut cap = vec![b' '; 1024 * 1024 - 2];
    cap.splice(0..0, *b"{}");
    let answer = send(&svc, &logout().body(&cap));
    assert_eq!(answer.status, 200, "{answer:?}");
    svc.stop().unwrap();
}

#[test]
fn test_only_the_art_upload_relaxes_the_body_rules() {
    covers!("R-SRV-11", "T-API-19");
    let relaxed: Vec<&str> = ROUTES
        .iter()
        .filter(|r| r.body == Body::Image)
        .map(|r| r.id)
        .collect();
    assert_eq!(relaxed, ["games.art_store"]);
    let world = World::new();
    let svc = start_body(&world);
    let token = token(&world);
    let upload = |ctype: &str| {
        Request::new("POST", "/api/v1/games/example-game/art/cover")
            .bearer(&token)
            .header("Content-Type", ctype)
    };
    // Two MiB of PNG pass where a JSON route stops at one.
    let png = vec![0u8; 2 * 1024 * 1024];
    let answer = send(&svc, &upload("image/png").body(&png));
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.json()["bytes"], 2 * 1024 * 1024);
    let answer = send(&svc, &upload("image/jpeg").body(b"\xff\xd8"));
    assert_eq!(answer.status, 200, "{answer:?}");
    send(&svc, &upload("application/json").body(b"{}")).refused(415, "unsupported_type");
    send(&svc, &upload("image/gif").body(b"GIF8")).refused(415, "unsupported_type");
    // A JSON route keeps its cap and its type for the same picture.
    let json_route = |body: &[u8]| {
        Request::new("POST", "/api/v1/games")
            .bearer(&token)
            .header("Content-Type", "image/png")
            .body(body)
    };
    send(&svc, &json_route(&png)).refused(413, "too_large");
    send(&svc, &json_route(b"\x89PNG")).refused(415, "unsupported_type");
    // Above its own cap, announced only: refused before a byte is read.
    let answer = send(
        &svc,
        &upload("image/png").header("Content-Length", &(16 * 1024 * 1024 + 1).to_string()),
    );
    answer.refused(413, "too_large");
    svc.stop().unwrap();
}

#[test]
fn test_refused_body_is_drained_before_the_close() {
    covers!("R-SRV-06", "T-API-03");
    let world = World::new();
    let svc = start_body(&world);
    let token = token(&world);
    // Over the cap and sent in full: the client reads the 413, not a reset.
    let over = vec![b' '; 2 * 1024 * 1024];
    for _ in 0..3 {
        let answer = send(
            &svc,
            &Request::new("POST", "/api/v1/auth/logout")
                .bearer(&token)
                .header("Content-Type", "application/json")
                .body(&over),
        );
        answer.refused(413, "too_large");
    }
    svc.stop().unwrap();
}

#[test]
fn test_over_cap_connection_is_released_within_the_drain_deadline() {
    covers!("T-API-08", "R-SRV-06");
    let world = World::new();
    world.config(common::LAN_ON);
    let svc = start_with(
        &world,
        ServeOpts {
            limits: Limits {
                drain: Duration::from_millis(300),
                ..Limits::default()
            },
            stand_ins: BODY_ROUTES.iter().map(|id| (*id, echo as _)).collect(),
            ..opts()
        },
    );
    let token = token(&world);
    let head = Request::new("POST", "/api/v1/auth/logout")
        .bearer(&token)
        .header("Content-Type", "application/json")
        .header("Content-Length", &(8 * 1024 * 1024).to_string())
        .head_bytes();
    let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(&head).unwrap();
    stream.write_all(&vec![b' '; 64 * 1024]).unwrap();
    // The client sends no more; the service answers and lets go of the
    // connection once the drain deadline has passed.
    let started = Instant::now();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    common::Answer::parse(&raw).refused(413, "too_large");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    svc.stop().unwrap();
}

#[test]
fn test_connections_past_the_cap_wait_for_a_slot_released_once() {
    covers!("T-API-08");
    let world = World::new();
    let max = podstage_proto::api::limits::CONNECTIONS_MAX as usize;
    // Every connection here comes from one address; the per-peer cap
    // (tests/limits.rs) is lifted to the listener's so this one is reached.
    world.config(common::LAN_ON);
    let svc = start_with(
        &world,
        ServeOpts {
            limits: Limits {
                connections_per_peer: max,
                ..Limits::default()
            },
            ..opts()
        },
    );
    let addr = svc.tcp_addr().unwrap();
    let idle = |n: usize| -> Vec<TcpStream> {
        (0..n).map(|_| TcpStream::connect(addr).unwrap()).collect()
    };
    let hello = Request::get("/api/v1/hello").bytes();
    let pending = |stream: &mut TcpStream| {
        stream.write_all(&hello).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut one = [0u8; 1];
        stream.read(&mut one).is_err()
    };
    for _round in 0..2 {
        let mut held = idle(max);
        let mut extra = TcpStream::connect(addr).unwrap();
        assert!(pending(&mut extra), "a connection past the cap is served");
        // One slot frees: the waiting connection is served.
        drop(held.pop());
        extra
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut raw = Vec::new();
        extra.read_to_end(&mut raw).unwrap();
        assert_eq!(common::Answer::parse(&raw).status, 200);
        drop(held);
        // Every slot came back once: with all idle ones gone, one less than
        // the cap leaves room for a request, the full cap does not.
        thread_settle();
    }
    let mut held = idle(max - 1);
    let answer = send(&svc, &Request::get("/api/v1/hello"));
    assert_eq!(answer.status, 200);
    held.push(TcpStream::connect(addr).unwrap());
    let mut extra = TcpStream::connect(addr).unwrap();
    assert!(pending(&mut extra));
    drop(held);
    svc.stop().unwrap();
}

/// Gives the service a moment to see closed connections.
fn thread_settle() {
    std::thread::sleep(Duration::from_millis(200));
}

#[test]
fn test_path_values_never_reach_a_path_join() {
    covers!("R-SRV-02", "R-SRV-03");
    crate::calls!("open.static_sub");
    let world = World::new();
    let svc = start(&world);
    for path in [
        "/static/..%2f..%2fCargo.toml",
        "/static/%2e%2e/%2e%2e/Cargo.toml",
        "/static/css/..",
        "/static/../Cargo.toml",
        "/static/css%2fbase.css",
        "/static/css//base.css",
        "/static/css/base.css/",
        "/api/v1/jobs/%2e%2e",
        "/api/v1/jobs/..",
        "/static/.",
    ] {
        let answer = send(&svc, &Request::get(path));
        answer.refused(404, "not_found");
    }
    assert_eq!(
        send(&svc, &Request::get("/static/css/base.css")).status,
        200
    );
    assert_eq!(
        send(&svc, &Request::get("/static/js/manage/shell.mjs")).status,
        200
    );
    // A capture longer than 64 bytes matches nothing.
    let long = format!("/static/{}.css", "a".repeat(61));
    send(&svc, &Request::get(&long)).refused(404, "not_found");
    svc.stop().unwrap();
}

#[test]
fn test_query_values_are_decoded_last_wins_blank_kept() {
    covers!("R-SRV-02");
    let query = routes::parse_query("a=1&a=2&b=&c=%41%20b&d+e=x+y&f").unwrap();
    let want: BTreeMap<String, String> = [
        ("a", "2"),
        ("b", ""),
        ("c", "A b"),
        ("d e", "x y"),
        ("f", ""),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    assert_eq!(query, want);
    assert_eq!(routes::parse_query("x=%zz").unwrap_err(), "x");
    assert_eq!(routes::parse_query("x=%ff").unwrap_err(), "x");
    let world = World::new();
    let svc = start(&world);
    // A route without query parameters refuses one, naming it.
    let answer = send(&svc, &Request::get("/api/v1/hello?lang=de"));
    answer.refused(400, "invalid");
    assert!(answer.json()["error"]["fields"]["lang"].is_string());
    send(&svc, &Request::get("/api/v1/hello?x=%zz")).refused(400, "invalid");
    // A page reads no query and ignores one.
    assert_eq!(send(&svc, &Request::get("/login?next=x")).status, 200);
    svc.stop().unwrap();
}

#[test]
fn test_body_decoding_names_a_malformed_id_and_refuses_extra_keys() {
    covers!("R-SRV-09");
    let decode = |v: serde_json::Value| routes::decode_body::<StartRequest>(v.as_object().unwrap());
    let ok = decode(json!({"sandbox": "stream-a", "confirm_desktop_steam": true})).unwrap();
    assert!(ok.confirm_desktop_steam);
    // The caller comes from the transport: a body cannot name it.
    for key in ["remote", "attach", "app", "caller"] {
        let e = decode(json!({"sandbox": "stream-a", key: true})).unwrap_err();
        assert_eq!(e.code, Code::BadJson, "{key}");
    }
    let e = decode(json!({"sandbox": 5})).unwrap_err();
    assert_eq!(e.code, Code::BadJson);
    let e = decode(json!({"sandbox": "no/name"})).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    let fields = e.into_inner().extra.fields.unwrap();
    assert!(fields.contains_key("sandbox"), "{fields:?}");
    assert!(
        !fields["sandbox"].contains("no/name"),
        "the value is not echoed"
    );
    // The runtime session's name decodes, and a client field refuses it.
    let runtime = decode(json!({"sandbox": "_runtime"})).unwrap();
    let e = routes::client_sid("sandbox", runtime.sandbox).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert!(routes::client_sid("sandbox", Sid::parse("stream-a").unwrap()).is_ok());
}

/// Proven for every `/api/` answer of this version and for the embedded
/// files' ETag revalidation; the preview and art answers revalidate
/// with their own `Cache-Control`, which their routes' tasks pin.
#[test]
fn test_api_answers_are_never_cached() {
    covers!("R-SRV-04");
    crate::calls!("open.hello", "open.index");
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    for req in [
        Request::get("/api/v1/hello"),
        Request::get("/api/v1/state").bearer(&token),
        Request::get("/api/v1/state"),
        Request::get("/api/v1/nothing"),
        Request::get("/api/v1/jobs/0123").bearer(&token),
    ] {
        let answer = send(&svc, &req);
        assert_eq!(
            answer.header("Cache-Control"),
            Some("no-store"),
            "{answer:?}"
        );
        assert_frame_headers(&answer);
    }
    let page = send(&svc, &Request::get("/"));
    assert_eq!(page.status, 302);
    assert_frame_headers(&page);
    svc.stop().unwrap();
}

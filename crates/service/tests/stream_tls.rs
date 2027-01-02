//! The stream page on the https side of the web port: its files and, beside
//! the API (`api_tls.rs`), nothing else, its headers, its guards, its
//! certificate, its limits, and where it is open.

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use podstage_proto::api::{Method, ROUTES, Route};
use podstage_service::server::PAGE_FILES;
use podstage_service::{Limits, Running, ServeOpts};
use podstage_testkit::net::free_port;
use podstage_testkit::{World, covers, lan_ip, wait};

use crate::common::local_session::wait_for;
use crate::common::tls::{self, exchange, tls};
use crate::common::{LAN_ON, Request, local, opts, sample, send, start, start_with, token};

const IP_ADDR: [&str; 6] = ["-4", "-o", "addr", "show", "scope", "global"];

fn addr(svc: &Running) -> SocketAddr {
    svc.tcp_addr().unwrap()
}

fn get(path: &str) -> Request {
    Request::get(path)
}

#[test]
fn test_a_tls_client_reads_the_pages_files_with_their_headers() {
    covers!("F-BRS-06");
    let world = World::new();
    world.run().on("ip", IP_ADDR).ok("");
    let svc = start(&world);
    for (path, kind, bytes) in PAGE_FILES {
        let answer = tls(addr(&svc), &get(path));
        assert_eq!(answer.status, 200, "{path}");
        assert_eq!(answer.body, *bytes, "{path}");
        assert_eq!(answer.header("Content-Type"), Some(*kind), "{path}");
        let head = tls(addr(&svc), &Request::new("HEAD", path));
        assert_eq!(head.status, 200, "{path}");
        assert!(head.body.is_empty(), "{path}");
        assert_eq!(
            head.header("Content-Length"),
            Some(bytes.len().to_string().as_str())
        );
    }
    // On a file, on a refusal, on a wrong name.
    for req in [
        get("/"),
        get("/login"),
        get("/").set("Host", "evil.example"),
    ] {
        let answer = tls(addr(&svc), &req);
        assert_eq!(
            answer.header("Content-Security-Policy"),
            Some(
                "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self' \
                 https://127.0.0.1:*; media-src 'self' blob: mediastream:; worker-src 'self'; \
                 base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
            )
        );
        for (name, value) in [
            ("X-Content-Type-Options", "nosniff"),
            ("X-Frame-Options", "DENY"),
            ("Referrer-Policy", "no-referrer"),
            ("Cross-Origin-Resource-Policy", "same-origin"),
            ("Cache-Control", "no-store"),
        ] {
            assert_eq!(answer.all(name), [value], "{answer:?}");
        }
        // No cookie, no reader of another origin, no HSTS (it would turn the
        // web UI's own address into this one), no opener policy (it would cut
        // the page from the web UI).
        for (name, _) in &answer.headers {
            let name = name.to_ascii_lowercase();
            assert!(
                !name.starts_with("access-control-")
                    && name != "set-cookie"
                    && name != "strict-transport-security"
                    && name != "cross-origin-opener-policy",
                "{answer:?}"
            );
        }
    }
    svc.stop().unwrap();
}

#[test]
fn test_no_other_path_and_no_page_of_the_web_ui_answers_a_tls_client() {
    covers!("F-BRS-06");
    let world = World::new();
    let svc = start(&world);
    for path in [
        "/index.html",
        "/login",
        "/play.css/",
        "/PLAY.CSS",
        "//play.css",
        "/./play.css",
        "/../play.css",
        "/x/../play.css",
        "/%2e%2e/play.css",
        "/play%2ecss",
        "/play.css%00",
        "/static/js/app.mjs",
        "/static/../play.css",
        "/i/ABC234",
        "/favicon.ico",
        "/api",
        "/API/v1/hello",
        "/x/../api/v1/hello",
        "//api/v1/hello",
        "/client/podstage.AppImage/",
        "*",
    ] {
        let answer = tls(addr(&svc), &get(path));
        assert_eq!(answer.status, 404, "{path}");
        assert!(answer.body.is_empty(), "{path}");
    }
    // Every page and file of the web UI, "/" aside, which is the page's own,
    // and the package, which the client fetches here.
    let mut asked = 0;
    let web = |r: &&Route| !r.path.starts_with("/api/") && r.path != "/";
    for route in ROUTES.iter().filter(web) {
        if route.id == "open.client_package" {
            continue;
        }
        let method = match route.method {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        };
        let path = route.path.replace(['{', '}'], "");
        assert_eq!(
            tls(addr(&svc), &Request::new(method, &path)).status,
            404,
            "{}",
            route.id
        );
        asked += 1;
    }
    assert!(asked > 8, "{asked}");
    for method in ["POST", "PUT", "PATCH", "DELETE", "OPTIONS", "TRACE", "X"] {
        for path in ["/", "/play.js"] {
            let answer = tls(addr(&svc), &Request::new(method, path));
            assert_eq!(answer.status, 405, "{method} {path}");
            assert_eq!(answer.header("Allow"), Some("GET, HEAD"));
            assert!(answer.body.is_empty());
        }
    }
    svc.stop().unwrap();
}

#[test]
fn test_a_cookie_or_a_token_changes_no_answer() {
    covers!("F-BRS-06");
    // A browser sends the web UI's cookie here, too: cookies ignore scheme
    // and port.
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    let signed = |path: &str| get(path).header("Cookie", &format!("podstage_token={token}"));
    // The token is good: the web UI answers it.
    assert_eq!(send(&svc, &get("/api/v1/state").bearer(&token)).status, 200);
    let plain = |answer: crate::common::Answer| {
        let headers: Vec<_> = answer
            .headers
            .into_iter()
            .filter(|(name, _)| !name.eq_ignore_ascii_case("date"))
            .collect();
        (answer.status, headers, answer.body)
    };
    for path in ["/", "/play.js", "/login"] {
        let without = plain(tls(addr(&svc), &get(path)));
        assert_eq!(plain(tls(addr(&svc), &signed(path))), without, "{path}");
        let bearer = get(path).bearer(&token);
        assert_eq!(plain(tls(addr(&svc), &bearer)), without, "{path}");
    }
    svc.stop().unwrap();
}

#[test]
fn test_the_page_answers_to_this_hosts_names_only() {
    covers!("F-BRS-06");
    let world = World::new();
    world
        .run()
        .on("ip", IP_ADDR)
        .ok("2: eth0    inet 192.0.2.7/24 brd 192.0.2.255 scope global eth0\n");
    let svc = start(&world);
    for host in [
        "localhost",
        "LOCALHOST:47800",
        "127.0.0.1",
        "192.0.2.7:47800",
    ] {
        let answer = tls(addr(&svc), &get("/").set("Host", host));
        assert_eq!(answer.status, 200, "{host}");
    }
    for req in [
        get("/").set("Host", "evil.example"),
        get("/").set("Host", "192.0.2.8"),
        get("/").without("Host"),
        get("/").header("Host", "localhost"),
    ] {
        let answer = tls(addr(&svc), &req);
        assert_eq!(answer.status, 421, "{:?}", req.headers);
        assert!(answer.body.is_empty());
    }
    let mut many = get("/");
    for i in 0..200 {
        many = many.header(&format!("X-{i}"), "1");
    }
    assert_eq!(tls(addr(&svc), &many).status, 431);
    svc.stop().unwrap();
}

#[test]
fn test_the_page_is_open_where_the_web_ui_is_and_closes_with_it() {
    covers!("F-BRS-06", "F-SVC-02");
    let Some(ip) = lan_ip() else {
        return;
    };
    let world = World::new();
    let port = free_port();
    let on = |lan: bool| {
        world.config(&format!(
            "schema = 1\n\n[web]\nlan = {lan}\nport = {port}\n"
        ));
    };
    on(true);
    let svc = start_with(&world, ServeOpts::default());
    let lan = SocketAddr::new(ip, port);
    let loopback = SocketAddr::from(([127, 0, 0, 1], port));
    let page = || get("/play.js");
    assert_eq!(tls(lan, &page()).status, 200);
    on(false);
    svc.shared().follow_config();
    wait_for("the LAN bind closed", || !svc.shared().lan_bound());
    assert!(TcpStream::connect(lan).is_err(), "the LAN still answers");
    assert_eq!(tls(loopback, &page()).status, 200);
    svc.stop().unwrap();
    assert!(TcpStream::connect(loopback).is_err());
}

/// A service on the LAN with `limits`.
fn start_limited(world: &World, limits: Limits) -> Running {
    world.config(LAN_ON);
    start_with(world, ServeOpts { limits, ..opts() })
}

/// How long the service keeps a connection that got `sent` and nothing more.
fn kept(svc: &Running, sent: &[u8]) -> Duration {
    let started = Instant::now();
    let mut stream = TcpStream::connect(addr(svc)).unwrap();
    stream.set_read_timeout(Some(wait::LIVENESS)).unwrap();
    stream.write_all(sent).unwrap();
    let mut rest = Vec::new();
    // An end or a reset: closed either way.
    let _ = stream.read_to_end(&mut rest);
    started.elapsed()
}

/// The first bytes of a client that never goes on: none, half a TLS hello,
/// half a request head.
const UNFINISHED: [&[u8]; 4] = [
    b"",
    b"\x16",
    b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03",
    b"GET / HTTP/1.1\r\nHost: local",
];

#[test]
fn test_a_silent_client_and_half_a_tls_hello_are_closed_in_time() {
    covers!("F-BRS-06", "R-HST-05");
    let world = World::new();
    let limit = Duration::from_millis(700);
    let svc = start_limited(
        &world,
        Limits {
            socket_timeout: limit,
            ..Limits::default()
        },
    );
    for sent in UNFINISHED {
        let took = kept(&svc, sent);
        assert!(took >= limit, "{sent:?}: {took:?}");
        // One limit for all of it, not one per step.
        assert!(took < 2 * limit, "{sent:?}: {took:?}");
    }
    svc.stop().unwrap();
}

/// The handshake takes most of the limit; what is left of it, and no whole
/// new one, is for the request.
#[test]
fn test_a_client_that_stops_after_the_handshake_is_closed_within_the_same_limit() {
    covers!("F-BRS-06", "R-HST-05");
    let world = World::new();
    let limit = Duration::from_secs(2);
    let svc = start_limited(
        &world,
        Limits {
            socket_timeout: limit,
            ..Limits::default()
        },
    );
    let half: &[u8] = b"GET / HTTP/1.1\r\nHost: local";
    for sent in [b"", half] {
        let started = Instant::now();
        let mut stream = tls::connect(addr(&svc));
        std::thread::sleep(limit * 3 / 4);
        tls::shake(&mut stream);
        stream.write_all(sent).unwrap();
        stream.flush().unwrap();
        // An end with or without TLS' own goodbye.
        let _ = stream.read_to_end(&mut Vec::new());
        let took = started.elapsed();
        assert!(took >= limit, "{sent:?}: {took:?}");
        assert!(took < limit * 3 / 2, "{sent:?}: {took:?}");
    }
    svc.stop().unwrap();
}

#[test]
fn test_a_client_that_never_reads_its_answer_loses_its_slot() {
    covers!("F-BRS-06", "R-HST-05");
    let world = World::new();
    let limit = Duration::from_secs(2);
    let svc = start_limited(
        &world,
        Limits {
            socket_timeout: limit,
            connections_per_peer: 1,
            ..Limits::default()
        },
    );
    // The largest file, more than the buffers between the two hold.
    let mut stream = tls::connect_narrow(addr(&svc));
    tls::shake(&mut stream);
    stream.write_all(&get("/de.json").bytes()).unwrap();
    stream.flush().unwrap();
    let asked = Instant::now();
    let free = || {
        let mut other = tls::connect(addr(&svc));
        other.write_all(&get("/").bytes()).is_ok() && other.read(&mut [0; 16]).is_ok_and(|n| n > 0)
    };
    std::thread::sleep(limit / 2);
    // Held: the answer is under way, not done.
    assert!(!free(), "the answer fits the buffers: nothing is tested");
    wait::until("the slot is free", free);
    assert!(asked.elapsed() >= limit, "{:?}", asked.elapsed());
    drop(stream);
    svc.stop().unwrap();
}

#[test]
fn test_unfinished_tls_clients_count_as_connections_of_their_address() {
    covers!("F-BRS-06", "R-HST-05");
    for sent in UNFINISHED {
        let world = World::new();
        let svc = start_limited(
            &world,
            Limits {
                connections_per_peer: 2,
                ..Limits::default()
            },
        );
        let hold = || {
            let mut stream = TcpStream::connect(addr(&svc)).unwrap();
            stream.write_all(sent).unwrap();
            stream
        };
        let held = [hold(), hold()];
        // Both are being served by then: a slot given back too early shows.
        std::thread::sleep(Duration::from_millis(300));
        // The third of this address is closed at once, whatever it speaks,
        // not after the time limit of a silent client.
        let took = kept(&svc, b"");
        assert!(
            took < Limits::default().socket_timeout / 2,
            "{sent:?}: {took:?}"
        );
        drop(held);
        wait::until("the slots are free", || {
            let mut stream = tls::connect(addr(&svc));
            stream.write_all(&get("/").bytes()).is_ok()
                && stream.read(&mut [0; 16]).is_ok_and(|n| n > 0)
        });
        svc.stop().unwrap();
    }
}

#[test]
fn test_a_stop_ends_silent_clients_and_half_hellos_at_once() {
    covers!("F-BRS-06");
    let world = World::new();
    let svc = start(&world);
    let mut held = Vec::new();
    for sent in &UNFINISHED[..3] {
        let mut stream = TcpStream::connect(addr(&svc)).unwrap();
        stream.write_all(sent).unwrap();
        held.push(stream);
    }
    // Accepted by then, so that the stop meets them.
    std::thread::sleep(Duration::from_millis(500));
    let started = Instant::now();
    svc.stop().unwrap();
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn test_every_start_serves_the_same_certificate_from_a_private_file() {
    covers!("F-BRS-10");
    let world = World::new();
    let svc = start(&world);
    let file = world.paths().stream_page_file();
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let (_, first) = exchange(addr(&svc), &get("/"));
    svc.stop().unwrap();
    let svc = start(&world);
    let (_, second) = exchange(addr(&svc), &get("/"));
    assert_eq!(first, second);
    svc.stop().unwrap();
    // Another install has another one.
    let other = World::new();
    let svc = start(&other);
    assert_ne!(exchange(addr(&svc), &get("/")).1, first);
    svc.stop().unwrap();
}

#[test]
fn test_hello_names_the_page_by_the_name_the_browser_used() {
    covers!("F-BRS-12");
    let world = World::new();
    let port = free_port();
    world.config(&format!(
        "schema = 1\n\n[web]\nlan = false\nport = {port}\n"
    ));
    let svc = start_with(&world, ServeOpts::default());
    let named = |host: &str| {
        let hello = sample(
            &send(&svc, &get("/api/v1/hello").set("Host", host)),
            "Hello",
        );
        hello.get("stream_page").cloned()
    };
    for name in ["localhost", "127.0.0.1"] {
        assert_eq!(
            named(&format!("{name}:{port}")).unwrap(),
            format!("https://{name}:{port}/")
        );
    }
    assert_eq!(
        named(&format!("LOCALHOST:{port}")).unwrap(),
        format!("https://localhost:{port}/")
    );
    // The page is served on IPv4, and a session admits it at web.port only.
    for host in [format!("[::1]:{port}"), "localhost:81".to_owned()] {
        assert_eq!(named(&host), None, "{host}");
    }
    assert_eq!(named("localhost"), None);
    let socket = sample(&local(&svc, &get("/api/v1/hello")), "Hello");
    assert!(socket.get("stream_page").is_none() && socket.get("api_tls").is_none());
    svc.stop().unwrap();
}

#[test]
fn test_hello_names_the_page_only_where_a_session_admits_it() {
    covers!("F-BRS-11", "F-BRS-12");
    let world = World::new();
    world
        .run()
        .on("ip", IP_ADDR)
        .ok("2: eth0    inet 192.0.2.7/24 brd 192.0.2.255 scope global eth0\n");
    let port = free_port();
    // `serve --bind lan` opens the LAN, whatever the config says; a session
    // knows the config alone.
    for lan in [false, true] {
        world.config(&format!(
            "schema = 1\n\n[web]\nlan = {lan}\nport = {port}\n"
        ));
        let svc = start_with(
            &world,
            ServeOpts {
                lan: Some(true),
                ..ServeOpts::default()
            },
        );
        let named = |name: &str| {
            let host = format!("{name}:{port}");
            let answer = send(&svc, &get("/api/v1/hello").set("Host", &host));
            sample(&answer, "Hello").get("stream_page").is_some()
        };
        assert!(named("localhost") && named("127.0.0.1"), "lan = {lan}");
        assert_eq!(named("192.0.2.7"), lan);
        svc.stop().unwrap();
    }
}

#[test]
fn test_without_a_certificate_the_web_ui_works_and_names_no_page() {
    covers!("F-BRS-10", "F-BRS-12");
    let world = World::new();
    let port = free_port();
    world.config(&format!(
        "schema = 1\n\n[web]\nlan = false\nport = {port}\n"
    ));
    // A file where the folder belongs: nothing can be written below it.
    let folder = world.paths().host_dir();
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    fs::write(&folder, "").unwrap();
    let svc = start_with(&world, ServeOpts::default());
    let host = format!("localhost:{port}");
    let hello = sample(
        &send(&svc, &get("/api/v1/hello").set("Host", &host)),
        "Hello",
    );
    assert!(hello.get("stream_page").is_none() && hello.get("api_tls").is_none());
    let mut stream = tls::connect(addr(&svc));
    assert!(stream.write_all(b"GET / HTTP/1.1\r\n").is_err());
    svc.stop().unwrap();
}

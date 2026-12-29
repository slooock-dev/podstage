//! What the transport answers itself, the time a body may take, and the
//! answers that end a connection.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use common::{
    Answer, BODY_ROUTES, Request, assert_frame_headers, echo, local, opts, send, start, start_with,
    token,
};
use podstage_proto::Code;
use podstage_service::routes::{Answer as Reply, Refusal, Req};
use podstage_service::{Limits, ServeOpts, Shared};
use podstage_testkit::{World, covers};

/// Sends `raw` as it is, reads to the end of the connection.
fn exchange(svc: &podstage_service::Running, raw: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(raw).unwrap();
    let mut out = Vec::new();
    stream.read_to_end(&mut out).expect("the connection ends");
    out
}

/// Seven requests the transport answers itself (the request line, the
/// header syntax, a non-digit and a conflicting length, a transfer coding
/// other than chunked, a request target past the library's bound, a head
/// past its bounds): each gets a bare 400, 414 or 431, no body, none of
/// the service's headers, and the connection closed (`read_to_end`
/// returns).
#[test]
fn test_the_transport_answers_what_it_cannot_parse() {
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    let post = |extra: &str| {
        format!(
            "POST /api/v1/auth/logout HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Bearer {token}\r\nContent-Type: application/json\r\n{extra}\r\n{{}}"
        )
    };
    let mut many = String::from("GET /api/v1/hello HTTP/1.1\r\nHost: localhost\r\n");
    for i in 0..300 {
        many.push_str(&format!("X-Filler-{i}: 1\r\n"));
    }
    many.push_str("\r\n");
    let long_target = format!(
        "GET /{} HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "a".repeat(70_000)
    );
    let cases: [(&str, String, u16); 7] = [
        ("request line", "GET /api/v1/hello\r\n\r\n".to_owned(), 400),
        (
            "header syntax",
            "GET /api/v1/hello HTTP/1.1\r\nHost localhost\r\n\r\n".to_owned(),
            400,
        ),
        ("length header", post("Content-Length: 2x\r\n"), 400),
        (
            "two lengths",
            post("Content-Length: 2\r\nContent-Length: 3\r\n"),
            400,
        ),
        (
            "transfer coding",
            post("Transfer-Encoding: gzip\r\nContent-Length: 2\r\n"),
            400,
        ),
        ("request target past the bound", long_target, 414),
        ("head past the bounds", many, 431),
    ];
    for (name, raw, status) in cases {
        let answer = Answer::parse(&exchange(&svc, raw.as_bytes()));
        assert_eq!(answer.status, status, "{name}: {answer:?}");
        assert!(answer.body.is_empty(), "{name}: {answer:?}");
        assert_eq!(answer.header("X-Content-Type-Options"), None, "{name}");
        assert_eq!(answer.header("Content-Security-Policy"), None, "{name}");
    }
    svc.stop().unwrap();
}

/// An HTTP/2 preface and a head that stops arriving get no answer at
/// all: the connection is closed without a byte.
#[test]
fn test_the_transport_closes_without_an_answer() {
    let world = World::new();
    world.config(common::LAN_ON);
    let svc = start_with(
        &world,
        ServeOpts {
            limits: Limits {
                socket_timeout: Duration::from_millis(300),
                ..Limits::default()
            },
            ..opts()
        },
    );
    for (name, raw) in [
        ("http/2 preface", "PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"),
        (
            "stalled head",
            "GET /api/v1/hello HTTP/1.1\r\nHost: localhost\r\n",
        ),
    ] {
        let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let started = Instant::now();
        let mut out = Vec::new();
        match stream.read_to_end(&mut out) {
            Ok(_) => {}
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{name}"),
        }
        assert!(
            out.is_empty(),
            "{name}: {:?}",
            String::from_utf8_lossy(&out)
        );
        assert!(started.elapsed() < Duration::from_secs(5), "{name}");
    }
    svc.stop().unwrap();
}

/// No CORS: an OPTIONS preflight is a 405 like any method a path does
/// not take, and nothing in it grants another origin a read.
#[test]
fn test_options_is_not_allowed_and_grants_no_origin() {
    covers!("R-SRV-01");
    let world = World::new();
    let svc = start(&world);
    let answer = send(
        &svc,
        &Request::new("OPTIONS", "/api/v1/hello")
            .header("Origin", "http://evil.example")
            .header("Access-Control-Request-Method", "GET"),
    );
    answer.refused(405, "method_not_allowed");
    assert_eq!(answer.header("Allow"), Some("GET"));
    assert_frame_headers(&answer);
    svc.stop().unwrap();
}

/// A route without a handler answers before its body is read: an
/// announced body that never comes does not delay the 404.
#[test]
fn test_a_route_without_a_handler_answers_before_the_body() {
    let world = World::new();
    world.config(common::LAN_ON);
    let svc = start_with(
        &world,
        ServeOpts {
            limits: Limits {
                drain: Duration::from_millis(300),
                ..Limits::default()
            },
            unserved: vec!["auth.logout"],
            ..opts()
        },
    );
    let token = token(&world);
    let head = Request::new("POST", "/api/v1/auth/logout")
        .bearer(&token)
        .header("Content-Type", "application/json")
        .header("Content-Length", "1000")
        .head_bytes();
    let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(&head).unwrap();
    let mut buf = [0u8; 12];
    stream
        .read_exact(&mut buf)
        .expect("an answer before any body byte");
    assert_eq!(&buf, b"HTTP/1.1 404");
    // The rest comes once the drain of the announced body gives up.
    let mut raw = buf.to_vec();
    stream.read_to_end(&mut raw).unwrap();
    Answer::parse(&raw).refused(404, "not_found");
    svc.stop().unwrap();
}

fn body_svc(world: &World, limits: Limits) -> podstage_service::Running {
    world.config(common::LAN_ON);
    start_with(
        world,
        ServeOpts {
            limits,
            stand_ins: BODY_ROUTES.iter().map(|id| (*id, echo as _)).collect(),
            ..opts()
        },
    )
}

/// A body that keeps arriving, each gap under the socket timeout, is cut
/// at the body's total time: 408 within that time. The `Connection:
/// close` and the end of the connection seen here pass on the transport's
/// `keep_alive(false)` alone; the pipeline's own close decision is pinned
/// by the unit test of `closes_connection` in `server/pipeline.rs`.
#[test]
fn test_a_trickled_body_is_cut_at_its_total_time() {
    let world = World::new();
    let svc = body_svc(
        &world,
        Limits {
            socket_timeout: Duration::from_secs(5),
            body_total: Duration::from_millis(600),
            ..Limits::default()
        },
    );
    let token = token(&world);
    let head = Request::new("POST", "/api/v1/auth/logout")
        .without("Connection")
        .bearer(&token)
        .header("Content-Type", "application/json")
        .header("Content-Length", "200")
        .head_bytes();
    let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(&head).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let trickle = std::thread::spawn(move || {
        for _ in 0..40 {
            if writer.write_all(b" ").is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let started = Instant::now();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("the connection ends");
    let answer = Answer::parse(&raw);
    answer.refused(408, "timeout");
    assert_eq!(answer.header("Connection"), Some("close"));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    trickle.join().unwrap();
    svc.stop().unwrap();
}

/// A body that stops arriving is cut at the socket timeout, the gap
/// between two body frames, long before the body's total time: 408 within
/// that gap, and the connection ends.
#[test]
fn test_a_silent_body_is_cut_at_the_socket_timeout() {
    covers!("T-API-03");
    let world = World::new();
    let svc = body_svc(
        &world,
        Limits {
            socket_timeout: Duration::from_millis(300),
            ..Limits::default()
        },
    );
    let token = token(&world);
    let head = Request::new("POST", "/api/v1/auth/logout")
        .without("Connection")
        .bearer(&token)
        .header("Content-Type", "application/json")
        .header("Content-Length", "10")
        .head_bytes();
    let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(&head).unwrap();
    stream.write_all(b"{\"").unwrap();
    let started = Instant::now();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("the connection ends");
    let answer = Answer::parse(&raw);
    answer.refused(408, "timeout");
    assert_eq!(answer.header("Connection"), Some("close"));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    svc.stop().unwrap();
}

/// A body shorter than its length: 400 `short_body`, also when the client
/// asked to keep the connection. As above, the close seen here passes on
/// the transport's `keep_alive(false)` alone; `closes_connection` pins the
/// pipeline's own decision.
#[test]
fn test_a_short_body_closes_the_connection() {
    covers!("T-API-03");
    let world = World::new();
    let svc = body_svc(&world, Limits::default());
    let token = token(&world);
    let req = Request::new("POST", "/api/v1/auth/logout")
        .set("Connection", "keep-alive")
        .bearer(&token)
        .header("Content-Type", "application/json")
        .header("Content-Length", "100")
        .raw_body(b"{}");
    let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(&req.bytes()).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let answer = Answer::parse(&raw);
    answer.refused(400, "short_body");
    assert_eq!(answer.header("Connection"), Some("close"));
    svc.stop().unwrap();
}

fn internal(_: &Shared, _: Req) -> Reply {
    Err(Refusal::new(
        Code::Internal,
        "/var/lib/secret: permission denied",
    ))
}

fn missing(_: &Shared, _: Req) -> Reply {
    Err(Refusal::new(Code::NotFound, "no sandbox stream-a"))
}

/// `internal` carries its code and no detail; the detail is the log's.
/// Every other code keeps its detail.
#[test]
fn test_an_internal_answer_carries_no_detail() {
    let world = World::new();
    let svc = start_with(
        &world,
        ServeOpts {
            stand_ins: vec![
                ("sandboxes.list", internal as _),
                ("games.list", missing as _),
            ],
            ..opts()
        },
    );
    let answer = local(&svc, &Request::get("/api/v1/sandboxes"));
    answer.refused(500, "internal");
    assert_eq!(answer.json()["error"]["detail"], "");
    assert!(!String::from_utf8_lossy(&answer.body).contains("secret"));
    let answer = local(&svc, &Request::get("/api/v1/games"));
    answer.refused(404, "not_found");
    assert_eq!(answer.json()["error"]["detail"], "no sandbox stream-a");
    svc.stop().unwrap();
}

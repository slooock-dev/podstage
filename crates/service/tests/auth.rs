//! Who reaches which route: the socket caller, the token over TCP, the
//! open routes, the local-only routes, and the token before the body.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use podstage_proto::api::{Caller, Method, ROUTES};
use podstage_testkit::{World, covers};

use crate::common::{Request, local, send, start, token};

/// A concrete path for a route pattern: every capture filled with a valid
/// value of its kind.
pub fn concrete(pattern: &str) -> String {
    pattern
        .split('/')
        .map(|segment| match segment {
            "{sid}" => "stream-a",
            "{game}" => "example-game",
            "{device}" => "0a1b2c3d",
            "{index}" => "0",
            s if s.starts_with('{') => "x1",
            s => s,
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn request_for(method: Method, path: &str) -> Request {
    match method {
        Method::Get => Request::get(path),
        _ => {
            let mut req = Request::post(path, "{}");
            req.method = method.as_str().to_owned();
            req
        }
    }
}

#[test]
fn test_socket_caller_is_local_without_a_token() {
    covers!("F-SVC-05", "T-AUT-02");
    let world = World::new();
    let svc = start(&world);
    // A device route answers on the socket without any token.
    let answer = local(&svc, &Request::get("/api/v1/state"));
    assert_eq!(answer.status, 200, "{answer:?}");
    // A local-only route passes the caller check on the socket: it is not
    // refused, neither for the token nor as local_only.
    let answer = local(
        &svc,
        &Request::post("/api/v1/sandboxes/stream-a/host-login/prepare", "{}"),
    );
    assert_ne!(answer.status, 401, "{answer:?}");
    assert_ne!(answer.code(), "local_only");
    // The page needs no sign-in either.
    assert_eq!(local(&svc, &Request::get("/")).status, 200);
    svc.stop().unwrap();
}

#[test]
fn test_tcp_without_a_token_is_401() {
    covers!("T-AUT-02", "R-AUT-04");
    let world = World::new();
    let svc = start(&world);
    let answer = send(&svc, &Request::get("/api/v1/state"));
    answer.refused(401, "unauthorized");
    assert_eq!(
        answer.header("WWW-Authenticate"),
        Some("Bearer realm=\"podstage\"")
    );
    // A wrong token is no token.
    let answer = send(&svc, &Request::get("/api/v1/state").bearer("f00d"));
    answer.refused(401, "unauthorized");
    // The page sends the browser to the sign-in.
    let answer = send(&svc, &Request::get("/"));
    assert_eq!(answer.status, 302);
    assert_eq!(answer.header("Location"), Some("/login"));
    // With a token the same routes answer.
    let token = token(&world);
    let answer = send(&svc, &Request::get("/api/v1/state").bearer(&token));
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(send(&svc, &Request::get("/").bearer(&token)).status, 200);
    svc.stop().unwrap();
}

#[test]
fn test_every_authenticated_route_answers_401_without_a_token() {
    covers!("T-AUT-02");
    let world = World::new();
    let svc = start(&world);
    for route in ROUTES.iter().filter(|r| r.caller != Caller::Open) {
        let path = concrete(route.path);
        let answer = send(&svc, &request_for(route.method, &path));
        if route.caller == Caller::Socket {
            // Refused on TCP before any token is looked at.
            answer.refused(403, "local_only");
        } else if route.method == Method::Get && !route.path.starts_with("/api/") {
            assert_eq!(answer.status, 302, "{} {path}", route.id);
        } else {
            assert_eq!(answer.status, 401, "{} {path}: {answer:?}", route.id);
            assert_eq!(answer.code(), "unauthorized", "{}", route.id);
        }
    }
    svc.stop().unwrap();
}

#[test]
fn test_unauthenticated_surface_is_exactly_the_listed_routes() {
    covers!("T-AUT-01", "T-API-01");
    let open: Vec<(&str, &str)> = ROUTES
        .iter()
        .filter(|r| r.caller == Caller::Open)
        .map(|r| (r.method.as_str(), r.path))
        .collect();
    assert_eq!(
        open,
        [
            ("GET", "/api/v1/hello"),
            ("GET", "/login"),
            ("GET", "/i/{code}"),
            ("GET", "/static/{name}"),
            ("GET", "/static/{dir}/{name}"),
            ("GET", "/static/{dir}/{sub}/{name}"),
            ("GET", "/client/podstage.AppImage"),
            ("GET", "/client/podstage-client.AppImage"),
            ("GET", "/client"),
            ("GET", "/i/{code}/install.sh"),
            ("GET", "/i/{code}/client"),
            ("POST", "/api/v1/auth/pair"),
            ("POST", "/api/v1/auth/request"),
            ("POST", "/api/v1/auth/request/poll"),
            ("POST", "/api/v1/auth/request/cancel"),
            ("GET", "/local"),
            ("POST", "/api/v1/auth/handover/codes"),
        ]
    );
    // Each of them passes the token check without a token.
    let world = World::new();
    let svc = start(&world);
    for route in ROUTES.iter().filter(|r| r.caller == Caller::Open) {
        let path = concrete(route.path);
        let answer = send(&svc, &request_for(route.method, &path));
        assert_ne!(answer.status, 401, "{} {path}", route.id);
        assert_ne!(answer.status, 302, "{} {path}", route.id);
    }
    svc.stop().unwrap();
}

#[test]
fn test_local_only_route_is_refused_over_tcp() {
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    let mut seen = 0;
    for route in ROUTES.iter().filter(|r| r.caller == Caller::Local) {
        let path = concrete(route.path);
        let answer = send(&svc, &request_for(route.method, &path).bearer(&token));
        answer.refused(403, "local_only");
        seen += 1;
    }
    assert!(seen >= 3, "the contract names local routes");
    svc.stop().unwrap();
}

#[test]
fn test_bearer_wins_over_the_cookie() {
    covers!("T-AUT-10");
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    let state = || Request::get("/api/v1/state");
    // The cookie alone signs in.
    let answer = send(
        &svc,
        &state().header("Cookie", &format!("theme=dark; podstage_token={token}")),
    );
    assert_eq!(answer.status, 200, "{answer:?}");
    // A wrong bearer is not rescued by a good cookie.
    let answer = send(
        &svc,
        &state()
            .bearer("0000")
            .header("Cookie", &format!("podstage_token={token}")),
    );
    answer.refused(401, "unauthorized");
    // A good bearer wins over a wrong cookie.
    let answer = send(
        &svc,
        &state()
            .bearer(&token)
            .header("Cookie", "podstage_token=0000"),
    );
    assert_eq!(answer.status, 200);
    svc.stop().unwrap();
}

#[test]
fn test_token_is_checked_before_the_body_is_read() {
    covers!("R-AUT-04", "R-SRV-06");
    let world = World::new();
    let svc = start(&world);
    let addr = svc.tcp_addr().unwrap();
    // A body announced but never sent: the 401 comes back at once, so
    // nothing waited for the body.
    let head = Request::new("POST", "/api/v1/auth/logout")
        .header("Content-Type", "application/json")
        .header("Content-Length", "1000000")
        .head_bytes();
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(&head).unwrap();
    let mut buf = [0u8; 12];
    stream
        .read_exact(&mut buf)
        .expect("an answer before any body byte");
    assert_eq!(&buf, b"HTTP/1.1 401");
    // The same refusal with the body sent in full: the client reads the
    // whole answer, not a reset.
    let body = vec![b' '; 512 * 1024];
    let answer = send(
        &svc,
        &Request::new("POST", "/api/v1/auth/logout")
            .header("Content-Type", "application/json")
            .body(&body),
    );
    answer.refused(401, "unauthorized");
    svc.stop().unwrap();
}

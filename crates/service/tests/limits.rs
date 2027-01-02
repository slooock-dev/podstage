//! The limits of a connection besides the transport's: the connections
//! one peer address may hold open on TCP (`connections_per_peer`), the
//! share of the slots only loopback peers take (`loopback_slots`) and the
//! time a handler may take (`handler_s`), job routes and the quit aside.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::ops::devices::{HEAD_CONNECT, PAIR_WAIT};
use podstage_core::ops::play::{ASK_WAIT, TICKET_WAIT};
use podstage_proto::api::ROUTES;
use podstage_service::jobs::Spec;
use podstage_service::routes::{Answer, Reply, Req};
use podstage_service::{HANDLER_UNBOUNDED, Limits, ServeOpts, Shared, handler_limit};
use podstage_testkit::{World, covers, lan_ip, wait};
use serde_json::json;

use crate::common;
use crate::common::jobs::sid;
use crate::common::{Request, local, opts, start_with};

/// Ends the work of [`held`].
static HELD_RELEASE: AtomicBool = AtomicBool::new(false);
/// Set once the work of [`held`] ended.
static HELD_ENDED: AtomicBool = AtomicBool::new(false);

/// A handler that runs until the test releases it, then answers `{}`: an
/// answer before the release is the limit's.
fn held(_: &Shared, _: Req) -> Answer {
    // Bounded only against a test that failed before its release.
    let end = wait::deadline();
    while !HELD_RELEASE.load(Ordering::SeqCst) && Instant::now() < end {
        thread::sleep(Duration::from_millis(10));
    }
    HELD_ENDED.store(true, Ordering::SeqCst);
    Reply::ok(&json!({}))
}

/// A handler that takes a second, then answers `{}`.
fn slow(_: &Shared, _: Req) -> Answer {
    thread::sleep(Duration::from_secs(1));
    Reply::ok(&json!({}))
}

/// Longer than any run of a test here: a connection that sends nothing
/// is closed by the test, not by the socket timeout.
const IDLE_HELD: Duration = Duration::from_secs(600);

/// A job route's handler that takes a second before its job starts.
fn slow_job(shared: &Shared, req: Req) -> Answer {
    thread::sleep(Duration::from_secs(1));
    let spec = Spec::for_route(&req.route, Some(sid("stream-a")))?;
    let id = shared.jobs.start(spec, || Ok(()), |_| Ok(json!({})))?;
    Reply::started(id)
}

fn serve_with_limits(world: &World, limits: Limits) -> podstage_service::Running {
    world.config(common::LAN_ON);
    start_with(
        world,
        ServeOpts {
            limits,
            stand_ins: vec![
                ("settings.hint_dismiss", held as _),
                ("settings.quit", slow as _),
                ("play.start", slow_job as _),
            ],
            ..opts()
        },
    )
}

#[test]
fn test_the_default_handler_limit_outlasts_every_long_call() {
    // A pairing waits up to PAIR_WAIT for the PIN after the connect to the
    // head; the handler limit must not cut it. A session start runs as a
    // job (up to 110 s) and is never bounded by it.
    covers!("R-HST-05", "F-DEV-10", "F-BSD-01");
    let limits = Limits::default();
    assert!(limits.handler >= Duration::from_secs(180), "{limits:?}");
    // The limit the pairing route itself runs under: a per-route value
    // below its worst case would cut a pairing a person is still typing.
    let route = |id: &str| ROUTES.iter().find(|r| r.id == id).unwrap();
    let pair = handler_limit(&limits, route("devices.pair"));
    let worst = PAIR_WAIT + HEAD_CONNECT + limits.socket_timeout;
    assert!(pair.is_none_or(|d| d > worst), "{pair:?} against {worst:?}");
    // A ticket beside the device that plays waits for the link, its hello and
    // the player's answer.
    let ticket = handler_limit(&limits, route("play.stream"));
    let worst = 2 * TICKET_WAIT + ASK_WAIT + limits.socket_timeout;
    assert!(
        ticket.is_none_or(|d| d > worst),
        "{ticket:?} against {worst:?}"
    );
    // Every route the limit leaves alone exists and is no job route.
    for id in HANDLER_UNBOUNDED {
        assert!(route(id).lane.is_none(), "{id}");
        assert_eq!(handler_limit(&limits, route(id)), None, "{id}");
    }
    assert!(limits.connections_per_peer < limits.connections_max);
    assert!(
        limits.connections_per_peer >= 8,
        "a browser opens six at once"
    );
}

#[test]
fn test_a_handler_past_its_limit_answers_timeout_and_runs_on() {
    covers!("R-HST-05");
    let world = World::new();
    let svc = serve_with_limits(
        &world,
        Limits {
            handler: Duration::from_millis(300),
            ..Limits::default()
        },
    );
    HELD_RELEASE.store(false, Ordering::SeqCst);
    HELD_ENDED.store(false, Ordering::SeqCst);
    let answer = local(&svc, &Request::post("/api/v1/hint/dismiss", "{}"));
    // Answered while the work still runs: cut at its limit.
    answer.refused(408, "timeout");
    // The answer closes the connection, as the contract says.
    assert!(
        answer
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close")),
        "{:?}",
        answer.headers
    );
    assert!(!HELD_ENDED.load(Ordering::SeqCst));
    // The work is not cut: a thread cannot be, and what it does ends.
    HELD_RELEASE.store(true, Ordering::SeqCst);
    wait::until("the work ends", || HELD_ENDED.load(Ordering::SeqCst));

    // A job route's handler and the quit are not bounded by it.
    let job = local(&svc, &Request::post("/api/v1/session/start", "{}"));
    assert_eq!(job.status, 202, "{job:?}");
    let quit = local(&svc, &Request::post("/api/v1/service/quit", "{}"));
    assert_eq!(quit.status, 200, "{quit:?}");
    svc.stop().unwrap();
}

/// A TCP connection to `addr` from `from` (a loopback address of its own,
/// or the machine's LAN address).
fn connect_from(from: impl Into<IpAddr>, addr: SocketAddr) -> TcpStream {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .unwrap();
    let from = from.into();
    let stream = rt.block_on(async {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind(SocketAddr::from((from, 0))).unwrap();
        socket.connect(addr).await.unwrap()
    });
    let stream = stream.into_std().unwrap();
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(wait::LIVENESS)).unwrap();
    stream
}

/// What the service sends on `stream` before it closes: empty for a
/// connection closed without an answer.
fn hello_on(mut stream: TcpStream) -> String {
    let _ = stream
        .write_all(b"GET /api/v1/hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    let mut out = Vec::new();
    let _ = stream.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn test_a_peer_past_its_connection_cap_is_closed_without_an_answer() {
    // One address cannot take every slot of the listener: past its cap a
    // connection is closed at once, and other peers and the socket answer.
    covers!("R-HST-05", "T-API-08");
    let world = World::new();
    let svc = serve_with_limits(
        &world,
        Limits {
            connections_per_peer: 2,
            socket_timeout: IDLE_HELD,
            ..Limits::default()
        },
    );
    let addr = svc.tcp_addr().unwrap();
    // Two connections that send nothing hold the address's two places.
    let held = [
        connect_from([127, 0, 0, 1], addr),
        connect_from([127, 0, 0, 1], addr),
    ];
    // The two held connections may not be counted yet.
    wait::until("the cap closes the third", || {
        hello_on(connect_from([127, 0, 0, 1], addr)).is_empty()
    });
    // Another address and the socket are not this peer's.
    assert!(hello_on(connect_from([127, 0, 0, 2], addr)).starts_with("HTTP/1.1 200"));
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    // A held connection that ends gives its place back.
    drop(held);
    wait::until("the places come back", || {
        hello_on(connect_from([127, 0, 0, 1], addr)).starts_with("HTTP/1.1 200")
    });
    svc.stop().unwrap();
}

#[test]
fn test_lan_peers_leave_the_loopback_share_free() {
    // LAN connections that send nothing hold every slot but the loopback
    // share: one more from the LAN is closed at once, the host's own
    // browser on loopback is answered.
    covers!("R-HST-05", "T-API-08");
    let Some(lan) = lan_ip() else {
        return;
    };
    let world = World::new();
    world.config(common::LAN_ON);
    let svc = start_with(
        &world,
        ServeOpts {
            tcp: Some(SocketAddr::from(([0, 0, 0, 0], 0))),
            limits: Limits {
                connections_max: 4,
                loopback_slots: 2,
                connections_per_peer: 4,
                socket_timeout: IDLE_HELD,
                ..Limits::default()
            },
            ..ServeOpts::default()
        },
    );
    let port = svc.tcp_addr().unwrap().port();
    let at_lan = SocketAddr::new(lan, port);
    let at_loopback = SocketAddr::from(([127, 0, 0, 1], port));
    let held = [connect_from(lan, at_lan), connect_from(lan, at_lan)];
    // The two held connections may not be counted yet.
    wait::until("the LAN share closes the third", || {
        hello_on(connect_from(lan, at_lan)).is_empty()
    });
    for _ in 0..2 {
        let answer = hello_on(connect_from([127, 0, 0, 1], at_loopback));
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }
    // A LAN connection that ends gives its slot back.
    drop(held);
    wait::until("the LAN share comes back", || {
        !hello_on(connect_from(lan, at_lan)).is_empty()
    });
    svc.stop().unwrap();
}

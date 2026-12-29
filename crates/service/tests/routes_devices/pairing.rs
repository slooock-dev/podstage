//! `POST auth/devices/pair` and `GET auth/devices/pending`, the head the
//! testkit's fake.

use std::thread;
use std::time::Duration;

use podstage_proto::api::ROUTES;
use podstage_proto::host::{CONTRACT, HostCode};
use podstage_service::{Limits, Running, ServeOpts, handler_limit};
use podstage_testkit::fake_head::{FakeHead, Options, Pair, waiting};
use podstage_testkit::{World, covers};
use serde_json::{Value, json};

use super::common::{Request, local, opts, send, start_with, token};
use super::{sample, with_body};

const HEAD_ID: &str = "4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead";
const IMAGE: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const CERT: &str = "-----BEGIN CERTIFICATE-----\n\
                    cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBhIAAB/v8=\n\
                    -----END CERTIFICATE-----\n";
const SHA: &str = "5d820f7ceaf51724ebf17d8812173a4187bfbb514d76b9c909042e5a3152864f";
const PAIR: &str = "/api/v1/auth/devices/pair";
const PENDING: &str = "/api/v1/auth/devices/pending";

/// A head that runs, proven, and pairs `tablet`.
fn head(world: &World) -> FakeHead {
    let pod = world.run().podman();
    pod.image(IMAGE).name(&world.paths().session_image()).add();
    pod.container(&world.paths().head_container())
        .id(HEAD_ID)
        .state("running")
        .image(IMAGE)
        .head()
        .pid(std::process::id())
        .add();
    world.procs().add_complete(std::process::id(), "head");
    let head = FakeHead::start(Options::new(&world.paths().head_socket(), CONTRACT));
    head.pair_with(Pair::Done {
        cert: CERT.to_owned(),
        sha: SHA.to_owned(),
        name: "tablet".to_owned(),
    });
    head.pending_with(vec![waiting(REQUEST, "tablet", "192.168.1.50")]);
    head
}

/// The one request [`head`] has waiting.
const REQUEST: &str = "r1";

fn ask(request: &str, pin: &str) -> Value {
    json!({"request": request, "pin": pin})
}

fn pair(svc: &Running, pin: &str) -> super::common::Answer {
    local(svc, &with_body("POST", PAIR, ask(REQUEST, pin)))
}

fn serve(world: &World, socket_timeout: Duration) -> Running {
    let mut o: ServeOpts = opts();
    o.limits.socket_timeout = socket_timeout;
    start_with(world, o)
}

#[test]
fn test_pair_route_answers_the_device() {
    crate::calls!("devices.pair");
    covers!("F-BKD-04", "F-DEV-10");
    let world = World::new();
    let fake = head(&world);
    let svc = serve(&world, Duration::from_secs(10));
    let mine = token(&world);
    let answer = send(
        &svc,
        &with_body("POST", PAIR, ask(REQUEST, "0042")).bearer(&mine),
    );
    let device = sample(&answer, "Device");
    assert_eq!(device["name"], "tablet");
    assert_eq!(device["kind"], "moonlight");
    assert_eq!(device["sandboxes"], Value::Null);
    assert_eq!(fake.devices_sets().len(), 1);
    svc.stop().unwrap();
}

#[test]
fn test_pair_route_refusals() {
    crate::calls!("devices.pair");
    covers!("F-BKD-04");
    let world = World::new();
    let svc = serve(&world, Duration::from_secs(10));
    let fake_down = pair(&svc, "1234");
    fake_down.refused(409, "host_offline");
    let fake = head(&world);
    // No sign-in, no pairing: the PIN never leaves the service.
    send(&svc, &with_body("POST", PAIR, ask(REQUEST, "1234"))).refused(401, "unauthorized");
    pair(&svc, "12x4").refused(400, "invalid");
    local(&svc, &with_body("POST", PAIR, json!({}))).refused(400, "bad_json");
    // A PIN without its request names nothing.
    local(&svc, &with_body("POST", PAIR, json!({"pin": "1234"}))).refused(400, "bad_json");
    assert!(fake.requests().is_empty());
    fake.pair_with(Pair::Fails(HostCode::NoPending));
    pair(&svc, "1234").refused(409, "no_pending");
    fake.pending_with(vec![waiting(REQUEST, "tablet", "192.168.1.50")]);
    fake.pair_with(Pair::Fails(HostCode::PairFailed));
    pair(&svc, "1234").refused(409, "pair_failed");
    assert!(fake.devices_sets().is_empty());
    svc.stop().unwrap();
}

#[test]
fn test_pair_route_outlasts_the_socket_timeout() {
    covers!("F-BKD-04");
    // The handshake takes longer than the transport's idle bound.
    let world = World::new();
    let fake = head(&world);
    let svc = serve(&world, Duration::from_millis(500));
    fake.hold_pairing();
    thread::scope(|scope| {
        let first = scope.spawn(|| pair(&svc, "1234"));
        assert!(fake.wait_handshake(Duration::from_secs(10)));
        // A second PIN while the handshake runs.
        pair(&svc, "5678").refused(409, "no_pending");
        thread::sleep(Duration::from_millis(1200));
        fake.release_pairing();
        sample(&first.join().unwrap(), "Device");
    });
    svc.stop().unwrap();
}

/// The pairing runs under the handler limit of its route, the default
/// one: a handshake five socket timeouts long completes with the device,
/// no `timeout` answer cuts it.
#[test]
fn test_a_pairing_completes_under_the_default_handler_limit() {
    covers!("F-BKD-04", "R-HST-05");
    let world = World::new();
    let fake = head(&world);
    let mut o: ServeOpts = opts();
    o.limits.socket_timeout = Duration::from_millis(300);
    let route = ROUTES.iter().find(|r| r.id == "devices.pair").unwrap();
    assert_eq!(
        handler_limit(&o.limits, route),
        Some(Limits::default().handler)
    );
    let svc = start_with(&world, o);
    fake.hold_pairing();
    thread::scope(|scope| {
        let first = scope.spawn(|| pair(&svc, "1234"));
        assert!(fake.wait_handshake(Duration::from_secs(10)));
        thread::sleep(Duration::from_millis(1500));
        fake.release_pairing();
        let device = sample(&first.join().unwrap(), "Device");
        assert_eq!(device["name"], "tablet");
    });
    assert_eq!(fake.devices_sets().len(), 1);
    svc.stop().unwrap();
}

#[test]
fn test_pending_route_lists_what_waits() {
    crate::calls!("devices.pending");
    covers!("F-BKD-04");
    let world = World::new();
    let svc = serve(&world, Duration::from_secs(10));
    local(&svc, &Request::get(PENDING)).refused(409, "host_offline");
    let fake = head(&world);
    send(&svc, &Request::get(PENDING)).refused(401, "unauthorized");
    let list = sample(&local(&svc, &Request::get(PENDING)), "PendingList");
    assert_eq!(
        list,
        json!({"pending": [{"request": "r1", "name": "tablet", "address": "192.168.1.50",
            "since": 1_797_490_000u64}]})
    );
    drop(fake);
    svc.stop().unwrap();
}

/// Two requests of one name stay two: the PIN goes to the chosen one, and
/// a request that is gone takes no other's place.
#[test]
fn test_two_waiting_requests_stay_separate() {
    crate::calls!("devices.pair");
    covers!("F-BKD-04", "F-HST-03");
    let world = World::new();
    let fake = head(&world);
    let svc = serve(&world, Duration::from_secs(10));
    fake.pending_with(vec![
        waiting("r1", "tablet", "192.0.2.66"),
        waiting("r2", "tablet", "::ffff:192.168.1.50"),
    ]);
    let list = local(&svc, &Request::get(PENDING)).json();
    assert_eq!(list["pending"][0]["address"], "192.0.2.66");
    assert_eq!(list["pending"][1]["address"], "192.168.1.50");
    sample(
        &local(&svc, &with_body("POST", PAIR, ask("r2", "0042"))),
        "Device",
    );
    assert_eq!(fake.pins(), [("r2".to_owned(), "0042".to_owned())]);
    let gone = local(&svc, &with_body("POST", PAIR, ask("r2", "0042")));
    gone.refused(409, "no_pending");
    let list = local(&svc, &Request::get(PENDING)).json();
    assert_eq!(list["pending"][0]["request"], "r1");
    assert_eq!(fake.devices_sets().len(), 1);
    svc.stop().unwrap();
}

/// A head of another contract is told apart from an absent one.
#[test]
fn test_an_old_head_is_said_and_gets_no_pin() {
    covers!("F-BKD-04", "R-HST-01");
    let world = World::new();
    let svc = serve(&world, Duration::from_secs(10));
    drop(head(&world));
    let old = FakeHead::start(Options::new(&world.paths().head_socket(), CONTRACT - 1));
    local(&svc, &Request::get(PENDING)).refused(409, "image_missing");
    pair(&svc, "1234").refused(409, "image_missing");
    assert!(old.pins().is_empty());
    svc.stop().unwrap();
}

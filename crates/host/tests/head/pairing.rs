//! Moonlight pairing through the head: the PIN arrives on `head.sock` only,
//! for the request it names, one pairing at a time, the certificate is
//! answered once and the head keeps none of it.

use std::net::IpAddr;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_proto::host::MAX_PAIR_REQUEST_BYTES;
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::fixture::{LOOPBACK, TestHead, identity_cert_pem, lan_ip, steamdeck, tablet};
use super::moonlight::{self, Moonlight, http, http_raw, plain_cert, random, request_pairing};
use super::service::{Service, device};

/// Waits until `n` pairings wait for their PIN; returns them. Bounded
/// well below the 30 s handshake wait: a request that is dropped only when
/// that wait runs out fails the tests that await none pending.
fn wait_pending(svc: &mut Service, n: usize) -> Vec<Value> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let answer = svc.request("pair.pending", json!({}));
        let pending = answer["pending"].as_array().cloned().unwrap_or_default();
        if pending.len() == n {
            return pending;
        }
        assert!(Instant::now() < until, "pending: {answer}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Waits until one pairing waits whose request is not `old`; returns it.
/// A device that asks again replaces its request a moment after it sent.
fn wait_replaced(svc: &mut Service, old: &Value) -> Value {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let pending = wait_pending(svc, 1);
        if pending[0]["request"] != *old {
            return pending[0].clone();
        }
        assert!(Instant::now() < until, "still {old}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// `pair.pin` with `pin` for the waiting request `request` (a
/// `pair.pending` entry's `request`).
fn pin_for(svc: &mut Service, request: &Value, pin: &str) -> Value {
    svc.request("pair.pin", json!({"request": request, "pin": pin}))
}

/// A Moonlight that asks to pair and, once the head got a PIN, runs the
/// handshake with `pin`. Joins to the handshake's result and the server
/// certificate it received.
fn moonlight_pairs(
    t: &TestHead,
    ml: &Moonlight,
    pin: &'static str,
) -> thread::JoinHandle<(Result<(), String>, Option<String>)> {
    moonlight_pairs_at(t, ml, LOOPBACK, pin)
}

/// [`moonlight_pairs`] to the head's address `ip`, the address the
/// request then comes from.
fn moonlight_pairs_at(
    t: &TestHead,
    ml: &Moonlight,
    ip: IpAddr,
    pin: &'static str,
) -> thread::JoinHandle<(Result<(), String>, Option<String>)> {
    let ml = ml.clone();
    let ports = (ip, t.http_port(), t.https_port());
    thread::spawn(move || {
        let salt = random::<16>();
        let answer = request_pairing(&ml, ports.0, ports.1, salt);
        let Some(server_cert) = plain_cert(&answer) else {
            return (Err(format!("getservercert: {}", answer.text())), None);
        };
        let result = ml.finish_pairing(&server_cert, ports, pin, salt);
        (result, Some(server_cert))
    })
}

#[test]
fn pairing_with_the_right_pin_answers_the_certificate_once() {
    covers!("F-HST-03");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut action = Service::connect(&t.socket());
    let client = moonlight_pairs(&t, &deck, "4711");

    let pending = wait_pending(&mut action, 1);
    assert_eq!(pending[0]["name"], "steamdeck");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(pending[0]["since"].as_u64().unwrap().abs_diff(now) < 30);

    let request = &pending[0]["request"];
    let done = pin_for(&mut action, request, "4711");
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["cert"], json!(deck.cert_pem));
    assert_eq!(done["cert_sha256"], json!(deck.fingerprint));
    assert_eq!(done["name"], "steamdeck");
    // The service registers the certificate and lists it, as
    // `pair_moonlight` does: Moonlight's pairchallenge, sent right after
    // its pairing secret, answers paired once the list has it.
    action.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    let (result, server_cert) = client.join().unwrap();
    assert_eq!(result, Ok(()));
    assert_eq!(server_cert.as_deref(), Some(identity_cert_pem()));

    // Once: the PIN again finds no pairing, a replayed step pairs nothing.
    let again = pin_for(&mut action, request, "4711");
    assert_eq!(again["error"]["code"], "no_pending", "{again}");
    assert_eq!(again["error"]["status"], 409);
    let replay = http(
        LOOPBACK,
        t.http_port(),
        &format!(
            "/pair?uniqueid={}&clientpairingsecret=00",
            moonlight::UNIQUE_ID
        ),
    );
    assert_ne!(
        replay.tag("paired").as_deref(),
        Some("1"),
        "{}",
        replay.text()
    );

    // The head keeps nothing: paired only while the service lists it.
    let paired = || {
        deck.https(LOOPBACK, t.https_port(), "/serverinfo")
            .tag("PairStatus")
            .unwrap()
    };
    assert_eq!(paired(), "1");
    action.devices(Vec::new());
    assert_eq!(paired(), "0");
    action.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    assert_eq!(paired(), "1");
}

#[test]
fn pairchallenge_answers_paired_only_for_a_listed_certificate() {
    covers!("F-HST-03");
    let t = TestHead::start();
    let (deck, tab) = (steamdeck(), tablet());
    let mut action = Service::connect(&t.socket());
    let path = format!(
        "/pair?uniqueid={}&phrase=pairchallenge",
        moonlight::UNIQUE_ID
    );
    let challenge = |ml: &Moonlight| ml.https(LOOPBACK, t.https_port(), &path).tag("paired");
    // A certificate nobody paired: 0 at once, as serverinfo's PairStatus.
    let started = Instant::now();
    assert_eq!(challenge(&tab).as_deref(), Some("0"));
    assert!(started.elapsed() < Duration::from_secs(2));
    // Listed by the service: 1.
    action.devices(vec![device("0000000b", "tablet", &tab, json!("all"))]);
    assert_eq!(challenge(&tab).as_deref(), Some("1"));
    // Plain HTTP shows no certificate: 0.
    let plain = http(LOOPBACK, t.http_port(), &path);
    assert_eq!(
        plain.tag("paired").as_deref(),
        Some("0"),
        "{}",
        plain.text()
    );
    // A handshake that ends but is never listed (the service refused to
    // register it): 0 after a wait bounded below Moonlight's 5 s.
    let client = moonlight_pairs(&t, &deck, "4711");
    let pending = wait_pending(&mut action, 1);
    let done = pin_for(&mut action, &pending[0]["request"], "4711");
    assert_eq!(done["ok"], true, "{done}");
    let started = Instant::now();
    let (result, _) = client.join().unwrap();
    let error = result.unwrap_err();
    assert!(error.starts_with("pairchallenge"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(challenge(&deck).as_deref(), Some("0"));
}

#[test]
fn pairing_with_a_wrong_pin_fails_and_adds_nothing() {
    covers!("F-HST-03");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut action = Service::connect(&t.socket());
    let client = moonlight_pairs(&t, &deck, "1111");
    let pending = wait_pending(&mut action, 1);
    let request = &pending[0]["request"];

    let started = Instant::now();
    let failed = pin_for(&mut action, request, "2222");
    assert_eq!(failed["error"]["code"], "pair_failed", "{failed}");
    assert_eq!(failed["error"]["status"], 409);
    // Moonlight unpairs once the PIN did not check: no wait for a timeout.
    assert!(started.elapsed() < Duration::from_secs(10));
    let (result, _) = client.join().unwrap();
    assert_eq!(result, Err("wrong PIN".to_owned()));

    // The request took its one PIN; nothing waits, nothing is paired.
    wait_pending(&mut action, 0);
    let again = pin_for(&mut action, request, "1111");
    assert_eq!(again["error"]["code"], "no_pending", "{again}");
    let info = deck.https(LOOPBACK, t.https_port(), "/serverinfo");
    assert_eq!(info.tag("PairStatus").as_deref(), Some("0"));

    // A PIN that is not four digits, or that names no request, is no
    // request.
    let bad = pin_for(&mut action, request, "12a4");
    assert_eq!(bad["error"]["code"], "bad_request", "{bad}");
    let unnamed = action.request("pair.pin", json!({"pin": "1111"}));
    assert_eq!(unnamed["error"]["code"], "bad_request", "{unnamed}");
}

#[test]
fn a_pairing_request_while_another_waits_fails_both() {
    covers!("F-HST-03");
    let t = TestHead::start();
    let (deck, tab) = (steamdeck(), tablet());
    let mut action = Service::connect(&t.socket());
    let first = moonlight_pairs(&t, &deck, "4711");
    let pending = wait_pending(&mut action, 1);

    // A second device races the first: both requests end and the user
    // starts again.
    let second = request_pairing(&tab, LOOPBACK, t.http_port(), random::<16>());
    assert_eq!(second.status, 400, "{}", second.text());
    let (result, _) = first.join().unwrap();
    assert!(result.is_err(), "{result:?}");
    wait_pending(&mut action, 0);
    let pin = pin_for(&mut action, &pending[0]["request"], "4711");
    assert_eq!(pin["error"]["code"], "no_pending", "{pin}");

    // The same device asking again replaces its own request.
    let retry = moonlight_pairs(&t, &deck, "4711");
    let old = wait_pending(&mut action, 1)[0]["request"].clone();
    let replaced = moonlight_pairs(&t, &deck, "4711");
    let (stale, _) = retry.join().unwrap();
    assert!(stale.is_err(), "{stale:?}");
    let new = wait_replaced(&mut action, &old)["request"].clone();
    let done = pin_for(&mut action, &new, "4711");
    assert_eq!(done["cert_sha256"], json!(deck.fingerprint), "{done}");
    action.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    assert_eq!(replaced.join().unwrap().0, Ok(()));
}

#[test]
fn pin_page_and_submit_pin_are_off() {
    covers!("F-HST-03");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut action = Service::connect(&t.socket());
    let client = moonlight_pairs(&t, &deck, "4711");
    wait_pending(&mut action, 1);

    // A device on the network cannot hand the head a PIN.
    let page = http(LOOPBACK, t.http_port(), "/pin");
    assert_eq!(page.status, 404);
    let body = "pin=4711";
    let post = format!(
        "POST /submit-pin HTTP/1.1\r\nHost: podstage\r\nConnection: close\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert_eq!(
        http_raw(LOOPBACK, t.http_port(), post.as_bytes()).status,
        404
    );
    let pending = wait_pending(&mut action, 1);

    let done = pin_for(&mut action, &pending[0]["request"], "4711");
    assert_eq!(done["ok"], true, "{done}");
    action.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    assert_eq!(client.join().unwrap().0, Ok(()));
}

/// Each waiting request shows where its `getservercert` came from, as the
/// head's socket saw it: a device that asks again from another address
/// shows that one, under a new request id.
#[test]
fn a_waiting_request_shows_the_address_it_came_from() {
    covers!("F-HST-03");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut action = Service::connect(&t.socket());
    let at_loopback = moonlight_pairs(&t, &deck, "4711");
    let mut waiting = wait_pending(&mut action, 1).remove(0);
    assert_eq!(waiting["address"], "127.0.0.1", "{waiting}");
    let request = waiting["request"].as_str().unwrap();
    assert!(!request.is_empty() && request.len() <= MAX_PAIR_REQUEST_BYTES);
    let mut client = at_loopback;
    if let Some(lan) = lan_ip() {
        let at_lan = moonlight_pairs_at(&t, &deck, lan, "4711");
        let (replaced, _) = client.join().unwrap();
        assert!(replaced.is_err(), "{replaced:?}");
        waiting = wait_replaced(&mut action, &waiting["request"]);
        assert_eq!(waiting["address"], lan.to_string(), "{waiting}");
        client = at_lan;
    }
    let done = pin_for(&mut action, &waiting["request"], "4711");
    assert_eq!(done["cert_sha256"], json!(deck.fingerprint), "{done}");
    action.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    assert_eq!(client.join().unwrap().0, Ok(()));
}

/// A PIN typed for a request the device replaced by asking again finds
/// that request gone, and its successor still waits for its own PIN.
#[test]
fn a_pin_for_a_replaced_request_finds_it_gone() {
    covers!("F-HST-03");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut action = Service::connect(&t.socket());
    let first = moonlight_pairs(&t, &deck, "4711");
    let old = wait_pending(&mut action, 1)[0]["request"].clone();
    let second = moonlight_pairs(&t, &deck, "4711");
    let (replaced, _) = first.join().unwrap();
    assert!(replaced.is_err(), "{replaced:?}");
    let new = wait_replaced(&mut action, &old)["request"].clone();

    let gone = pin_for(&mut action, &old, "4711");
    assert_eq!(gone["error"]["code"], "no_pending", "{gone}");
    assert_eq!(gone["error"]["status"], 409);
    assert_eq!(gone["error"]["text"], "This pairing request is gone.");
    assert_eq!(wait_pending(&mut action, 1)[0]["request"], new);

    let done = pin_for(&mut action, &new, "4711");
    assert_eq!(done["cert_sha256"], json!(deck.fingerprint), "{done}");
    action.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    assert_eq!(second.join().unwrap().0, Ok(()));
}

/// Two devices: a second request while the user's waits ends both, and
/// when the second device asks again its request waits alone. The PIN the
/// user typed for their own device's request does not reach it: it keeps
/// waiting, unkeyed, and pairs only with a PIN that names it.
#[test]
fn a_pin_for_one_device_never_reaches_another() {
    covers!("F-HST-03");
    let t = TestHead::start();
    let (deck, tab) = (steamdeck(), tablet());
    let mut action = Service::connect(&t.socket());
    let user = moonlight_pairs(&t, &deck, "4711");
    let picked = wait_pending(&mut action, 1)[0]["request"].clone();
    let raced = request_pairing(&tab, LOOPBACK, t.http_port(), random::<16>());
    assert_eq!(raced.status, 400, "{}", raced.text());
    assert!(user.join().unwrap().0.is_err());
    let other = moonlight_pairs(&t, &tab, "4711");
    let waiting = wait_replaced(&mut action, &picked);
    assert_eq!(waiting["name"], "tablet", "{waiting}");

    let refused = pin_for(&mut action, &picked, "4711");
    assert_eq!(refused["error"]["code"], "no_pending", "{refused}");
    assert_eq!(wait_pending(&mut action, 1)[0], waiting);

    let done = pin_for(&mut action, &waiting["request"], "4711");
    assert_eq!(done["cert_sha256"], json!(tab.fingerprint), "{done}");
    action.devices(vec![device("0000000b", "tablet", &tab, json!("all"))]);
    assert_eq!(other.join().unwrap().0, Ok(()));
}

//! Who answers, over which connection, and what a hostile side can do.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use podstage_proto::api::DeviceRight;
use podstage_service::Shared;
use podstage_service::routes::{Answer as Served, Refusal, Reply, Req};
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::{CODES, HANDOVER, Host, REQUESTS, TAKE, all, listed, sign_in};
use crate::common::tls::{tls, tls_from};
use crate::common::{Request, post, sample, send};

const ASK: &str = "/api/v1/auth/request";
const POLL: &str = "/api/v1/auth/request/poll";

#[test]
fn test_only_a_local_caller_allows_and_only_as_a_handover() {
    covers!("F-HND-02");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    let laptop = old.device("laptop", DeviceRight::Manage);
    new.asks(&old);
    let id = old.asked()["id"].as_str().unwrap().to_owned();
    let allow = format!("{REQUESTS}/{id}/allow");
    for body in [
        json!({"handover": true}),
        json!({}),
        json!({"right": "play"}),
    ] {
        for answer in [
            send(&old.svc, &post(&allow, body.clone()).bearer(&laptop)),
            tls(old.addr(), &post(&allow, body.clone()).bearer(&laptop)),
        ] {
            answer.refused(403, "local_only");
        }
    }
    // The device sees the question, as the page says who answers it.
    let list = send(&old.svc, &Request::get(REQUESTS).bearer(&laptop));
    assert_eq!(list.json()["requests"][0]["handover"], true);
    // A local allow without the word lets nobody in, one with more is none.
    for body in [
        json!({}),
        json!({"handover": true, "right": "manage"}),
        json!({"handover": true, "sandboxes": null}),
    ] {
        old.local(&post(&allow, body)).refused(400, "invalid");
    }
    assert_eq!(new.handover()["state"], "waiting");
    old.answers(true);
    assert_eq!(new.handover()["state"], "listed");
}

/// Anybody on the network can hold the one place of a request. A device that
/// manages clears it, and who held it waits five minutes.
#[test]
fn test_a_device_that_manages_clears_the_place_of_a_request() {
    covers!("F-HND-02");
    let old = Host::new("den");
    let laptop = old.device("laptop", DeviceRight::Manage);
    let guest = old.device("guest", DeviceRight::Play);
    let stranger: SocketAddr = "127.0.0.2:0".parse().unwrap();
    let ask = || post(ASK, json!({"device": "x", "handover": true}));
    sample(&tls_from(stranger, old.addr(), &ask()), "AccessTicket");
    let tablet = || send(&old.svc, &post(ASK, json!({"device": "tablet"})));
    tablet().refused(409, "request_pending");
    let id = old.asked()["id"].as_str().unwrap().to_owned();
    let deny = || post(&format!("{REQUESTS}/{id}/deny"), json!({}));
    send(&old.svc, &deny().bearer(&guest)).refused(403, "manage_only");
    sample(&send(&old.svc, &deny().bearer(&laptop)), "Empty");
    tls_from(stranger, old.addr(), &ask()).refused(429, "too_many");
    sample(&tablet(), "AccessTicket");
}

/// One allow brings one set of codes: whoever holds the poll secret cannot
/// go on filling the devices' offers.
#[test]
fn test_codes_are_kept_once() {
    covers!("F-HND-05");
    let old = Host::new("den");
    let token = old.device("laptop", DeviceRight::Play);
    let ask = post(ASK, json!({"device": "desk", "handover": true}));
    let asked = sample(&tls(old.addr(), &ask), "AccessTicket");
    let ticket = || json!({"id": asked["id"], "poll": asked["poll"]});
    old.answers(true);
    let got = sample(&tls(old.addr(), &post(POLL, ticket())), "AccessPollState");
    let codes = |port: u16, cert: &str| {
        let mut all = ticket();
        all["port"] = json!(port);
        all["cert"] = json!(cert.repeat(32));
        all["codes"] = json!([{"id": got["devices"][0]["id"], "code": "cd".repeat(32)}]);
        tls(old.addr(), &post(CODES, all))
    };
    // A refused set leaves the place to a good one.
    codes(0, "ab").refused(400, "invalid");
    sample(&codes(47800, "ab"), "Empty");
    for (port, cert) in [(47800, "ab"), (47801, "ab"), (47800, "ef")] {
        codes(port, cert).refused(404, "not_found");
    }
    let offers = old.offers(&token);
    assert_eq!(offers.as_array().unwrap().len(), 1, "{offers}");
}

/// Given up with the list in hand, as after a "no" to it: the old host takes
/// no codes any more.
#[test]
fn test_a_list_given_up_takes_no_codes() {
    covers!("F-HND-05");
    let old = Host::new("den");
    old.device("laptop", DeviceRight::Play);
    let ask = post(ASK, json!({"device": "desk", "handover": true}));
    let asked = sample(&tls(old.addr(), &ask), "AccessTicket");
    let ticket = json!({"id": asked["id"], "poll": asked["poll"]});
    old.answers(true);
    let got = sample(
        &tls(old.addr(), &post(POLL, ticket.clone())),
        "AccessPollState",
    );
    let cancel = post("/api/v1/auth/request/cancel", ticket.clone());
    sample(&tls(old.addr(), &cancel), "Empty");
    let mut codes = ticket;
    codes["port"] = json!(47800);
    codes["cert"] = json!("ab".repeat(32));
    codes["codes"] = json!([{"id": got["devices"][0]["id"], "code": "cd".repeat(32)}]);
    tls(old.addr(), &post(CODES, codes)).refused(404, "not_found");
}

#[test]
fn test_nothing_of_a_handover_goes_over_http() {
    covers!("F-HND-02", "F-HND-03", "F-HND-05");
    crate::calls!("auth.request", "auth.request_poll", "auth.handover_codes");
    let old = Host::new("den");
    let token = old.device("laptop", DeviceRight::Play);
    let ask = json!({"device": "desk", "handover": true});
    send(&old.svc, &post(ASK, ask.clone())).refused(400, "invalid");
    old.local(&post(ASK, ask.clone())).refused(400, "invalid");
    let asked = sample(&tls(old.addr(), &post(ASK, ask)), "AccessTicket");
    let poll = json!({"id": asked["id"], "poll": asked["poll"]});
    old.answers(true);
    send(&old.svc, &post(POLL, poll.clone())).refused(400, "invalid");
    let got = sample(&tls(old.addr(), &post(POLL, poll)), "AccessPollState");
    assert_eq!(
        (&got["state"], &got["token"]),
        (&json!("allowed"), &Value::Null)
    );
    let codes = json!({
        "id": asked["id"], "poll": asked["poll"], "port": 47800, "cert": "ab".repeat(32),
        "codes": [{"id": got["devices"][0]["id"], "code": "cd".repeat(32)}],
    });
    send(&old.svc, &post(CODES, codes.clone())).refused(400, "invalid");
    assert_eq!(old.offers(&token), Value::Null);
    // Nor from another address than the question showed.
    let from: SocketAddr = "127.0.0.2:0".parse().unwrap();
    tls_from(from, old.addr(), &post(CODES, codes.clone())).refused(404, "not_found");
    assert_eq!(old.offers(&token), Value::Null);
    sample(&tls(old.addr(), &post(CODES, codes)), "Empty");
    // The address is the connection's; the codes name none.
    assert_eq!(old.offers(&token)[0]["address"], "127.0.0.1");
}

/// A podstage before the API over https, one before the handover, and what is
/// no podstage at all.
#[test]
fn test_a_host_that_knows_no_handover_is_too_old() {
    covers!("F-HND-02");
    let new = Host::new("desk");
    let start = |address: &str| new.local(&post(HANDOVER, json!({"address": address})));

    // http alone: nothing but the bootstrap is asked there.
    let (address, asked) = plain_host(
        r#"{"product":"podstage","version":"0.11.0","api":2,"auth":"invite","host":"den","client":null,"lang":null,"access_requests":true}"#,
    );
    start(&address).refused(409, "host_too_old");
    assert!(asked.load(Ordering::SeqCst) >= 1);
    let (address, _) = plain_host(r#"{"product":"other"}"#);
    start(&address).refused(409, "no_answer");

    // 0.12: https, and a refusal of the word it does not know.
    fn older(_: &Shared, _: Req) -> Served {
        Err(Refusal::new(
            podstage_proto::Code::BadJson,
            "unknown field `handover`",
        ))
    }
    let old = Host::with("den", vec![("auth.request", older)]);
    start(&old.address()).refused(409, "host_too_old");

    // Nobody there.
    let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    start(&gone.unwrap().to_string()).refused(409, "no_answer");
    for bad in ["", "den/x", "https://den", "a b", "den:0", "x@den"] {
        start(bad).refused(400, "invalid");
    }
    start(&new.address()).refused(400, "invalid");
    assert_eq!(new.handover(), json!({"state": "none"}));
}

/// A host that answers http alone, every request with `hello`; its address
/// and how many it answered.
fn plain_host(hello: &'static str) -> (String, Arc<AtomicUsize>) {
    use std::io::{Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let answered = Arc::new(AtomicUsize::new(0));
    let count = answered.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            // A TLS handshake is no request; a web server drops it.
            if buf[..n].starts_with(b"GET /api/v1/hello ") {
                count.fetch_add(1, Ordering::SeqCst);
                let length = hello.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{hello}"
                );
            } else {
                assert!(!buf[..n].starts_with(b"POST"), "sent in plain");
            }
        }
    });
    (address, answered)
}

#[test]
fn test_a_hostile_answer_of_the_other_host_takes_nothing() {
    covers!("F-HND-03", "F-HND-06");
    fn token(_: &Shared, _: Req) -> Served {
        Reply::ok(&json!({"state": "allowed", "token": "a-token"}))
    }
    fn names(_: &Shared, _: Req) -> Served {
        let bad = json!([{"id": "0a1b2c3d", "name": "de\u{202e}ck", "right": "manage"}]);
        Reply::ok(&json!({"state": "allowed", "devices": bad}))
    }
    fn many(_: &Shared, _: Req) -> Served {
        let list: Vec<Value> = (0..65)
            .map(|n| json!({"id": format!("{n:08x}"), "name": "deck", "right": "play"}))
            .collect();
        Reply::ok(&json!({"state": "allowed", "devices": list}))
    }
    fn long(_: &Shared, _: Req) -> Served {
        Reply::ok(&json!({"state": "allowed", "devices": "x".repeat(3 << 20)}))
    }
    fn unknown(_: &Shared, _: Req) -> Served {
        Reply::ok(&json!({"state": "granted"}))
    }
    for (what, poll, state) in [
        (
            "a token",
            token as podstage_service::routes::Handler,
            "expired",
        ),
        ("a bad name", names, "expired"),
        ("too many", many, "expired"),
        // No answer of the contract: it waits on, and ends by its own time.
        ("a long one", long, "waiting"),
        ("a new state", unknown, "expired"),
    ] {
        let old = Host::with("den", vec![("auth.request_poll", poll)]);
        let new = Host::new("desk");
        new.asks(&old);
        let got = new.handover();
        assert_eq!(got["state"], state, "{what}");
        assert_eq!(got["devices"], Value::Null, "{what}");
        let take = json!({"devices": [{"id": "0a1b2c3d"}]});
        new.local(&post(TAKE, take)).refused(404, "not_found");
        assert!(!new.has("handover_invites.json"));
    }
    fn check(_: &Shared, _: Req) -> Served {
        Reply::ok(&json!({"id": "0a1b2c3d", "poll": "x", "check": 4_000_000_000_u32}))
    }
    fn secret(_: &Shared, _: Req) -> Served {
        Reply::ok(&json!({"id": "0a1b2c3d", "poll": "x".repeat(129), "check": 42}))
    }
    for ticket in [check as podstage_service::routes::Handler, secret] {
        let old = Host::with("den", vec![("auth.request", ticket)]);
        let new = Host::new("desk");
        let ask = post(HANDOVER, json!({"address": old.address()}));
        new.local(&ask).refused(409, "no_answer");
        assert_eq!(new.handover(), json!({"state": "none"}));
    }
}

#[test]
fn test_what_is_taken_is_checked_and_a_failed_send_takes_it_back() {
    covers!("F-HND-04");
    fn lost(_: &Shared, _: Req) -> Served {
        Err(Refusal::new(podstage_proto::Code::Busy, "locked"))
    }
    let old = Host::with("den", vec![("auth.handover_codes", lost)]);
    let new = Host::new("desk");
    old.device("tablet", DeviceRight::Play);
    let got = listed(&old, &new);
    let id = got["devices"][0]["id"].clone();
    for body in [
        json!({"devices": []}),
        json!({"devices": [{"id": "00000000"}]}),
        json!({"devices": [{"id": id}, {"id": id}]}),
        json!({"devices": [{"id": id, "sandboxes": ["no-such"]}]}),
        // It only plays at the other host.
        json!({"devices": [{"id": id, "right": "manage"}]}),
    ] {
        new.local(&post(TAKE, body)).refused(400, "invalid");
        assert_eq!(new.open(), None);
    }
    new.local(&post(TAKE, all(&got, None)))
        .refused(409, "no_answer");
    assert_eq!(new.open(), None, "taken back");
    assert_eq!(new.handover(), got, "the list waits for another try");
}

/// The old host kept the codes and its answer got lost. The invites are taken
/// back, the list says once more that nobody answers, and a second try that
/// the list is gone; asked again, everything goes its way.
#[test]
fn test_a_lost_answer_ends_in_asking_again() {
    covers!("F-HND-04", "F-HND-05");
    fn lost(shared: &Shared, req: Req) -> Served {
        let from = req.peer.unwrap().addr.ip().to_string();
        let sent = req.json()?;
        shared.handovers.accept(&shared.ctx, &from, &sent)?;
        Err(Refusal::new(podstage_proto::Code::Internal, "lost"))
    }
    let old = Host::with("den", vec![("auth.handover_codes", lost)]);
    let new = Host::new("desk");
    let tablet = old.device("tablet", DeviceRight::Play);
    let got = listed(&old, &new);
    let take = || new.local(&post(TAKE, all(&got, None)));
    take().refused(409, "no_answer");
    assert_eq!((new.open(), &new.handover()), (None, &got));
    let dead = old.offers(&tablet)[0].clone();
    sign_in(&new, &dead).refused(403, "no_invite");
    take().refused(404, "not_found");
    assert_eq!(new.handover()["state"], "expired");
    assert_eq!(new.open(), None);
    old.advance(30);
    assert_eq!(new.asks(&old)["state"], "waiting");
}

/// The old host uses a code and then says that the takeover failed: the
/// refusal says that somebody came in.
#[test]
fn test_a_failed_take_tells_of_a_used_code() {
    covers!("F-HND-04");
    fn greedy(_: &Shared, req: Req) -> Served {
        let sent: podstage_proto::api::HandoverCodes = req.json()?;
        let code = json!({"code": sent.codes[0].code, "device": "x"});
        let at = SocketAddr::from(([127, 0, 0, 1], sent.port));
        assert_eq!(tls(at, &post("/api/v1/auth/pair", code)).status, 200);
        Err(Refusal::new(podstage_proto::Code::Busy, "locked"))
    }
    let old = Host::with("den", vec![("auth.handover_codes", greedy)]);
    let new = Host::new("desk");
    old.device("laptop", DeviceRight::Manage);
    old.device("tablet", DeviceRight::Play);
    let got = listed(&old, &new);
    new.local(&post(TAKE, all(&got, None)))
        .refused(409, "invites_used");
    assert_eq!(new.open(), None, "the others are taken back");
    assert_eq!(new.devices().len(), 1);
    // The list takes no second try: it would let the first one in twice.
    assert_eq!(new.handover()["state"], "expired");
}

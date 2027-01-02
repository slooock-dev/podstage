//! The whole way of the devices, and what each side reads on it.

use podstage_proto::api::DeviceRight;
use podstage_testkit::{covers, logs};
use serde_json::{Value, json};

use super::{
    CODES, DEVICES, DONE, HANDOVER, Host, INVITES, STATE, TAKE, all, delete, listed, plain_state,
    sign_in, taken,
};
use crate::common::invites::assert_never_logged;
use crate::common::tls::{exchange, tls};
use crate::common::{Request, post, sample};

#[test]
fn test_the_devices_of_one_podstage_sign_in_at_another() {
    covers!(
        "F-HND-02", "F-HND-03", "F-HND-04", "F-HND-05", "F-HND-06", "F-HND-10"
    );
    crate::calls!(
        "devices.handover_start",
        "devices.handover",
        "devices.handover_take",
        "devices.requests",
        "devices.allow",
    );
    logs::capture();
    let (old, new) = (Host::new("den"), Host::new("desk"));
    let laptop = old.device("laptop", DeviceRight::Manage);
    let tablet = old.device("tablet", DeviceRight::Play);
    let before = old.devices();

    let waiting = new.asks(&old);
    assert_eq!(waiting["state"], "waiting");
    assert_eq!(waiting["host"], "den");
    assert_eq!(waiting["address"], old.address());
    // The question at the old host: who asks, from where, the same number.
    let asked = old.asked();
    assert_eq!(asked["handover"], true);
    assert_eq!(asked["name"], "desk");
    assert_eq!(asked["address"], "127.0.0.1");
    assert_eq!(asked["check"], waiting["check"]);
    assert_eq!(new.handover(), waiting, "not answered yet");
    old.answers(true);

    let list = new.handover();
    assert_eq!(list["state"], "listed");
    assert_eq!(list["check"], Value::Null);
    let shown: Vec<_> = list["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["name"].as_str().unwrap(), d["right"].as_str().unwrap()))
        .collect();
    assert_eq!(shown, [("laptop", "manage"), ("tablet", "play")]);
    // Read again it is the same list: the page may be opened anew.
    assert_eq!(new.handover(), list);
    // The podstage that asked is no device of the old host.
    assert_eq!(old.devices(), before);
    assert_eq!((old.offers(&laptop), new.open()), (Value::Null, None));

    let answer = new.local(&post(TAKE, all(&list, Some(json!(["stream-a"])))));
    sample(&answer, "Empty");
    assert_eq!(new.open(), Some(2));
    assert_eq!(new.handover(), json!({"state": "none"}));

    // Each device reads its own offer at the old host and signs in with it.
    let (_, cert) = exchange(new.addr(), &Request::get("/api/v1/hello"));
    let cert = podstage_client::Fingerprint::of(&cert).to_string();
    let mut codes = Vec::new();
    for token in [&laptop, &tablet] {
        let offers = old.offers(token);
        assert_eq!(offers.as_array().unwrap().len(), 1, "{offers}");
        let offer = &offers[0];
        assert_eq!(offer["host"], "desk");
        assert_eq!(offer["address"], "127.0.0.1");
        assert_eq!(offer["port"], new.addr().port());
        assert_eq!(offer["cert"], cert.as_str());
        let signed = sample(&sign_in(&new, offer), "Token");
        let own = Request::get(STATE).bearer(signed["token"].as_str().unwrap());
        assert_eq!(tls(new.addr(), &own).status, 200);
        // Once.
        sign_in(&new, offer).refused(403, "no_invite");
        let done = post(DONE, json!({"id": offer["id"]})).bearer(token);
        sample(&tls(old.addr(), &done), "Empty");
        assert_eq!(old.offers(token), Value::Null);
        codes.push(offer["code"].as_str().unwrap().to_owned());
    }
    assert_eq!(
        new.devices(),
        [
            ("laptop".into(), "manage".into(), Value::Null),
            ("tablet".into(), "play".into(), json!(["stream-a"])),
        ]
    );
    assert_eq!(new.open(), None);
    // Nothing of it is left, and both still sign in at the old host.
    for host in [&old, &new] {
        for file in ["handover_invites.json", "handover_offers.json"] {
            assert!(!host.has(file), "{file}");
        }
    }
    assert_eq!(old.devices().len(), 2);
    assert_ne!(codes[0], codes[1]);
    assert_never_logged(&[&codes[0], &codes[1]]);
}

#[test]
fn test_a_device_that_manages_takes_over_devices_that_only_play() {
    covers!("F-HND-04");
    // The search, as a device names no address itself.
    let (old, new) = (Host::new("den"), Host::new("desk"));
    super::search::announce(&new, &[&old]);
    let phone = new.device("phone", DeviceRight::Manage);
    let laptop = old.device("laptop", DeviceRight::Manage);
    let by_phone = |req: Request| crate::common::send(&new.svc, &req.bearer(&phone));
    sample(&by_phone(Request::get(super::HOSTS)), "HandoverHosts");
    let ask = post(HANDOVER, json!({"address": old.address()}));
    sample(&by_phone(ask), "Handover");
    old.answers(true);
    let list = sample(&by_phone(Request::get(HANDOVER)), "Handover");
    assert_eq!(list["devices"][0]["right"], "play", "what it gets here");
    // Not even the local caller hands more on: it did not ask for them.
    assert_eq!(new.handover()["devices"][0]["right"], "play");
    let id = &list["devices"][0]["id"];
    let manage = post(TAKE, json!({"devices": [{"id": id, "right": "manage"}]}));
    new.local(&manage).refused(403, "local_only");
    assert_eq!(new.open(), None);
    let take = post(TAKE, all(&list, None));
    sample(&new.local(&take), "Empty");
    sign_in(&new, &old.offers(&laptop)[0]);
    let got = new.devices();
    assert_eq!(
        got.iter().find(|d| d.0 == "laptop").unwrap(),
        &("laptop".into(), "play".into(), json!([])),
        "none chosen opens none"
    );
    // A device that only plays reaches none of it.
    let guest = new.device("guest", DeviceRight::Play);
    for req in [
        Request::get(super::HOSTS),
        Request::get(HANDOVER),
        post(HANDOVER, json!({"address": old.address()})),
        delete(HANDOVER),
        post(TAKE, json!({"devices": []})),
        delete(INVITES),
    ] {
        crate::common::send(&new.svc, &req.bearer(&guest)).refused(403, "manage_only");
    }
}

#[test]
fn test_an_offer_reaches_its_device_over_tls_and_nobody_else() {
    covers!("F-HND-05");
    crate::calls!("auth.handover_done");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    let laptop = old.device("laptop", DeviceRight::Manage);
    let got = {
        // The tablet signs in once the list is out: it is no part of it.
        let got = listed(&old, &new);
        let tablet = old.device("tablet", DeviceRight::Play);
        sample(&new.local(&post(TAKE, all(&got, None))), "Empty");
        assert_eq!(old.offers(&tablet), Value::Null);
        got
    };
    assert_eq!(got["devices"].as_array().unwrap().len(), 1);
    assert_eq!(old.offers(&laptop).as_array().unwrap().len(), 1);
    // Over http neither the token nor the cookie brings it, and the state
    // others read from the same build never holds it.
    let bearer = Request::get(STATE).bearer(&laptop);
    let cookie = Request::get(STATE).header("Cookie", &format!("podstage_token={laptop}"));
    for req in [bearer, cookie] {
        assert_eq!(plain_state(&old, req)["offers"], Value::Null);
    }
    let cookie = Request::get(STATE).header("Cookie", &format!("podstage_token={laptop}"));
    tls(old.addr(), &cookie).refused(401, "unauthorized");
    let state = sample(&old.local(&Request::get(STATE)), "State");
    assert_eq!(state["offers"], Value::Null);
    // `done` is told over TLS only and by the device only.
    let id = old.offers(&laptop)[0]["id"].clone();
    let done = || post(DONE, json!({ "id": id }));
    crate::common::send(&old.svc, &done().bearer(&laptop)).refused(400, "invalid");
    old.local(&done()).refused(400, "invalid");
    tls(old.addr(), &done()).refused(401, "unauthorized");
    let tablet = old.device("deck", DeviceRight::Play);
    sample(&tls(old.addr(), &done().bearer(&tablet)), "Empty");
    assert_eq!(old.offers(&laptop).as_array().unwrap().len(), 1);
}

#[test]
fn test_open_invites_are_counted_and_withdrawn() {
    covers!("F-HND-10");
    crate::calls!("devices.handover_withdraw", "devices.list");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    let laptop = old.device("laptop", DeviceRight::Play);
    taken(&old, &new);
    assert_eq!(new.open(), Some(1));
    sample(&new.local(&delete(INVITES)), "Empty");
    assert_eq!(new.open(), None);
    assert!(!new.has("handover_invites.json"));
    sign_in(&new, &old.offers(&laptop)[0]).refused(403, "no_invite");
}

/// With one podstage nothing of it is there: no field, no file, no search.
#[test]
fn test_one_podstage_shows_nothing_of_it() {
    covers!("F-HND-08");
    let host = Host::new("desk");
    let laptop = host.device("laptop", DeviceRight::Manage);
    for answer in [
        tls(host.addr(), &Request::get(STATE).bearer(&laptop)),
        host.local(&Request::get(STATE)),
        host.local(&Request::get(DEVICES)),
        host.local(&Request::get(super::REQUESTS)),
    ] {
        let text = String::from_utf8(answer.body).unwrap();
        assert_eq!(answer.status, 200, "{text}");
        assert!(
            !text.contains("handover") && !text.contains("offers"),
            "{text}"
        );
    }
    let calls = || {
        let calls = host.world.run().calls();
        calls.iter().filter(|c| c.program == "avahi-browse").count()
    };
    assert_eq!(calls(), 0, "nothing searches by itself");
    super::search::announce(&host, &[]);
    let answer = host.local(&Request::get(super::HOSTS));
    assert_eq!(sample(&answer, "HandoverHosts"), json!({"hosts": []}));
    assert_eq!(calls(), 1, "once for the page that opened");
    assert_eq!(host.handover(), json!({"state": "none"}));
    for file in ["handover_invites.json", "handover_offers.json"] {
        assert!(!host.has(file), "{file}");
    }
    let nobody = post(
        CODES,
        json!({"id": "0a1b2c3d", "poll": "x", "port": 47800, "cert": "ab".repeat(32), "codes": []}),
    );
    tls(host.addr(), &nobody).refused(404, "not_found");
}

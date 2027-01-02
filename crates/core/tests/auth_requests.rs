//! Access requests: the pending slot, the limits per address, the clock
//! and expired records, the pickup of the token, a corrupt request store,
//! reads without a write, and no oracle for poll and cancel. The switch
//! is in `auth_switch.rs`. Time is the fake clock of `auth_support`; no
//! test sleeps.

use std::collections::BTreeSet;
use std::fs;
use std::time::{Duration, Instant};

use podstage_core::auth::devices;
use podstage_core::auth::requests::{self, AccessRequest, AccessState};
use podstage_core::auth::rights::Grant;
use podstage_core::locks;
use podstage_core::ops::devices::{self as ops, Ask};
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::DeviceRight;
use podstage_testkit::covers;

use crate::auth_support::{A, B, T0, World, ask, poll, refused, token};

#[test]
fn test_one_pending_slot_and_the_address_limits() {
    covers!("F-AUT-04", "T-AUT-06");
    let w = World::new();
    let t = ask(&w, " tablet ", A);
    assert!((10..=99).contains(&t.check), "{}", t.check);
    assert_eq!(
        requests::pending(&w.ctx),
        [AccessRequest {
            id: t.id.clone(),
            name: "tablet".into(),
            address: A.into(),
            created: T0,
            check: t.check,
            handover: false,
        }]
    );
    // One pending slot: the host never answers a request it cannot tell
    // apart from another.
    assert_eq!(refused(&w, "steamdeck", B), Code::RequestPending);

    // 30 s after an accepted ask the address may ask again.
    requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();
    assert!(requests::pending(&w.ctx).is_empty());
    let other = ask(&w, "steamdeck", B);
    requests::cancel(&w.ctx, &other.id, other.poll.as_str()).unwrap();
    w.advance(29);
    assert_eq!(refused(&w, "tablet", A), Code::TooMany);
    w.advance(1);
    let t = ask(&w, "tablet", A);

    // A denied address waits out the request lifetime, 300 s.
    ops::deny(&w.ctx, Caller::Local, &t.id).unwrap();
    assert!(matches!(poll(&w, &t), AccessState::Denied));
    assert!(matches!(poll(&w, &t), AccessState::Unknown));
    w.advance(299);
    assert_eq!(refused(&w, "tablet", A), Code::TooMany);
    w.advance(1);
    let t = ask(&w, "tablet", A);

    // Deny all ends the request but does not block the address longer
    // than its ask did.
    assert_eq!(requests::hold(&w.ctx).unwrap().deny_all(&w.ctx).unwrap(), 1);
    assert!(matches!(poll(&w, &t), AccessState::Denied));
    w.advance(30);
    let t = ask(&w, "tablet", A);

    // A request lives 300 s; the slot is free after it.
    w.advance(299);
    assert!(matches!(poll(&w, &t), AccessState::Pending));
    w.advance(1);
    assert!(requests::pending(&w.ctx).is_empty());
    assert!(matches!(poll(&w, &t), AccessState::Expired));
    assert!(matches!(poll(&w, &t), AccessState::Unknown));
    let t = ask(&w, "steamdeck", B);
    requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();

    // Check numbers 10 to 99, drawn anew per request.
    let checks: BTreeSet<u8> = (0..40)
        .map(|i| {
            let t = ask(&w, "tablet", &format!("192.168.2.{i}"));
            requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();
            t.check
        })
        .collect();
    assert!(checks.iter().all(|c| (10..=99).contains(c)), "{checks:?}");
    assert!(checks.len() > 1, "{checks:?}");
}

#[test]
fn test_a_clock_set_back_past_a_lifetime_ends_the_deadline() {
    covers!("F-AUT-04");
    let w = World::new();
    w.advance(1000);
    let denied = ask(&w, "tablet", A);
    requests::deny(&w.ctx, &denied.id).unwrap();
    let waiting = ask(&w, "steamdeck", B);
    assert_eq!(refused(&w, "tablet", A), Code::TooMany);

    // Back by 1000 s: every deadline lies further ahead than its own
    // lifetime and counts as passed. The waiting request has expired and
    // the address limits are lifted.
    w.clock.set_wall(T0);
    assert!(requests::pending(&w.ctx).is_empty());
    assert!(matches!(poll(&w, &waiting), AccessState::Expired));
    let t = ask(&w, "tablet", A);

    // New deadlines count from the new time.
    w.advance(29);
    assert_eq!(refused(&w, "steamdeck", A), Code::TooMany);
    w.advance(270);
    assert!(matches!(poll(&w, &t), AccessState::Pending));
    w.advance(1);
    assert!(matches!(poll(&w, &t), AccessState::Expired));
}

#[test]
fn test_a_smaller_jump_back_lengthens_a_deadline_within_bounds() {
    covers!("F-AUT-04");
    let w = World::new();
    // The 30 s limit of an ask, set back 299 s at its 29th second, holds
    // 300 s from the jump, 329 s in all: limits share the bound of 300 s.
    let t = ask(&w, "tablet", A);
    requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();
    w.advance(29);
    w.clock.set_wall(T0 - 270);
    w.advance(299);
    assert_eq!(refused(&w, "tablet", A), Code::TooMany);
    w.advance(1);
    let t = ask(&w, "tablet", A);

    // A request set back 280 s at its 290th second lives 580 s, less
    // than twice its 300 s.
    w.advance(290);
    w.clock.set_wall(T0 + 40);
    w.advance(289);
    assert!(matches!(poll(&w, &t), AccessState::Pending));
    w.advance(1);
    assert!(matches!(poll(&w, &t), AccessState::Expired));
}

#[test]
fn test_token_minted_once() {
    covers!("R-AUT-08", "F-AUT-04", "T-AUT-06");
    let w = World::new();
    let t = ops::ask(&w.ctx, "tablet", A).unwrap();
    assert!(matches!(
        ops::poll(&w.ctx, &t.id, t.poll.as_str()).unwrap(),
        AccessState::Pending
    ));
    // A device of the same name signs in meanwhile: the name is made
    // unique at the pickup.
    w.sign_in("tablet");
    w.advance(5);
    ops::allow(&w.ctx, Caller::Local, &t.id, Ask::default()).unwrap();
    assert!(requests::pending(&w.ctx).is_empty());
    let minted = token(ops::poll(&w.ctx, &t.id, t.poll.as_str()).unwrap());
    let device = devices::verify(&w.ctx, &minted).unwrap().unwrap();
    assert_eq!((device.name.as_str(), device.created), ("tablet 2", T0 + 5));

    // Once: the next poll knows nothing, and no file holds the token.
    assert!(matches!(poll(&w, &t), AccessState::Unknown));
    for name in ["devices.json", "requests.json", "invite.json"] {
        assert!(!w.raw(name).contains(&minted), "{name}");
    }
    let e = ops::allow(&w.ctx, Caller::Local, &t.id, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::NotFound);

    // A late allow leaves 15 s for the pickup.
    w.advance(30);
    let t = ask(&w, "steamdeck", B);
    w.advance(299);
    requests::allow(&w.ctx, &t.id, Grant::of(DeviceRight::Play)).unwrap();
    w.advance(14);
    token(poll(&w, &t));
    w.advance(30);
    let t = ask(&w, "steamdeck", B);
    w.advance(299);
    requests::allow(&w.ctx, &t.id, Grant::of(DeviceRight::Play)).unwrap();
    w.advance(15);
    assert!(matches!(poll(&w, &t), AccessState::Expired));
}

#[test]
fn test_an_allow_survives_a_corrupt_device_store() {
    covers!("T-AUT-06", "R-AUT-03");
    let w = World::new();
    w.sign_in("steamdeck");
    let good = w.raw("devices.json");
    let t = ask(&w, "tablet", A);
    requests::allow(&w.ctx, &t.id, Grant::of(DeviceRight::Play)).unwrap();
    w.put("devices.json", "{\"schema\":1,");
    let e = requests::poll(&w.ctx, &t.id, t.poll.as_str()).unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid);
    assert_eq!(w.raw("devices.json"), "{\"schema\":1,");
    w.put("devices.json", &good);
    let minted = token(poll(&w, &t));
    assert_eq!(
        devices::verify(&w.ctx, &minted).unwrap().unwrap().name,
        "tablet"
    );
}

#[test]
fn test_corrupt_request_store_is_empty() {
    covers!("T-AUT-07", "R-AUT-03");
    let w = World::new();
    let corrupt = [
        "{",
        "[]",
        "",
        "{\"schema\":2,\"requests\":[],\"last\":{}}",
        "{\"schema\":1,\"requests\":[],\"last\":{},\"more\":1}",
        "{\"schema\":1,\"requests\":[],\"last\":{\"192.0.2.60\":true}}",
    ];
    for text in corrupt {
        w.put("requests.json", text);
        assert!(requests::pending(&w.ctx).is_empty(), "{text}");
        assert!(matches!(
            requests::poll(&w.ctx, "0a1b2c3d", "secret").unwrap(),
            AccessState::Unknown
        ));
        requests::cancel(&w.ctx, "0a1b2c3d", "secret").unwrap();
        // Reads never write: the file stays as it is until a change.
        assert_eq!(w.raw("requests.json"), text);
        // The next change replaces it; the address limit it held is gone.
        let t = ask(&w, "tablet", A);
        assert_eq!(w.json("requests.json")["requests"][0]["id"], t.id.as_str());
        requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();
    }
}

#[test]
fn test_pending_requests_read_without_writing() {
    covers!("T-AUT-07", "R-AUT-01");
    let w = World::new();
    let t = ask(&w, "tablet", A);
    let before = w.raw("requests.json");
    let stamp = fs::metadata(w.file("requests.json"))
        .unwrap()
        .modified()
        .unwrap();

    // With the store lock held here, none of these waits for it.
    let held = locks::file_lock(&w.file("auth.lock"), Duration::ZERO).unwrap();
    let started = Instant::now();
    assert_eq!(requests::pending(&w.ctx).len(), 1);
    assert!(matches!(poll(&w, &t), AccessState::Pending));
    assert!(matches!(
        requests::poll(&w.ctx, &t.id, "wrong").unwrap(),
        AccessState::Unknown
    ));
    requests::cancel(&w.ctx, &t.id, "wrong").unwrap();
    assert_eq!(refused(&w, "steamdeck", B), Code::RequestPending);
    assert_eq!(refused(&w, "steamdeck", A), Code::TooMany);
    let listed = ops::requests(&w.ctx, Caller::Local).unwrap();
    assert!(listed.enabled);
    assert_eq!(listed.requests.len(), 1);
    // An expired request is left out, not removed.
    w.advance(300);
    assert!(requests::pending(&w.ctx).is_empty());
    assert!(started.elapsed() < Duration::from_secs(1));
    drop(held);
    assert_eq!(w.raw("requests.json"), before);
    let after = fs::metadata(w.file("requests.json"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(after, stamp);

    // The next change drops it.
    let t2 = ask(&w, "steamdeck", B);
    let stored = &w.json("requests.json")["requests"];
    assert_eq!(stored.as_array().unwrap().len(), 1);
    assert_eq!(stored[0]["id"], t2.id.as_str());
}

#[test]
fn test_an_expired_record_is_gone_after_the_next_write() {
    covers!("F-AUT-04");
    let w = World::new();
    let t = ask(&w, "tablet", A);
    w.advance(300);
    // A write that changes nothing else drops it: here a deny of an
    // unknown id. A jump back into its lifetime brings nothing back.
    let e = ops::deny(&w.ctx, Caller::Local, "ffffffff").unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert_eq!(w.json("requests.json")["requests"], serde_json::json!([]));
    assert_eq!(w.json("requests.json")["last"], serde_json::json!({}));
    w.clock.set_wall(T0 + 10);
    assert!(requests::pending(&w.ctx).is_empty());
    assert!(matches!(poll(&w, &t), AccessState::Unknown));

    // The same for a deny of all that denies nothing.
    let t = ask(&w, "tablet", A);
    w.advance(300);
    assert_eq!(requests::hold(&w.ctx).unwrap().deny_all(&w.ctx).unwrap(), 0);
    assert_eq!(w.json("requests.json")["requests"], serde_json::json!([]));
    w.clock.set_wall(T0 + 20);
    assert!(requests::pending(&w.ctx).is_empty());
    assert!(matches!(poll(&w, &t), AccessState::Unknown));
}

#[test]
fn test_request_address_is_the_given_key() {
    covers!("R-AUT-09");
    let w = World::new();
    // The address is an opaque key, stored and shown as given.
    let v6 = "fe80::1%eth0";
    let t = ask(&w, "tablet", v6);
    assert_eq!(requests::pending(&w.ctx)[0].address, v6);
    requests::deny(&w.ctx, &t.id).unwrap();
    assert_eq!(refused(&w, "tablet", v6), Code::TooMany);
    // A name is never an address.
    let t = ask(&w, v6, B);
    assert_eq!(requests::pending(&w.ctx)[0].address, B);
    requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();

    // An address is cut to 64 bytes: two that share them share a limit.
    let long = "a".repeat(64);
    let t = ask(&w, "tablet", &format!("{long}1"));
    assert_eq!(requests::pending(&w.ctx)[0].address, long);
    requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();
    assert_eq!(refused(&w, "tablet", &format!("{long}2")), Code::TooMany);

    // At most 64 addresses are kept; a new one drops the one whose limit
    // ends first.
    w.advance(300);
    for i in 0..64 {
        let t = ask(&w, "tablet", &format!("198.51.100.{i}"));
        requests::deny(&w.ctx, &t.id).unwrap();
        w.advance(4);
    }
    assert_eq!(
        w.json("requests.json")["last"].as_object().unwrap().len(),
        64
    );
    let t = ask(&w, "tablet", "203.0.113.1");
    requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();
    assert_eq!(
        w.json("requests.json")["last"].as_object().unwrap().len(),
        64
    );
    let t = ask(&w, "tablet", "198.51.100.0");
    requests::cancel(&w.ctx, &t.id, t.poll.as_str()).unwrap();
    assert_eq!(refused(&w, "tablet", "198.51.100.1"), Code::TooMany);
}

#[test]
fn test_no_oracle_for_poll_and_cancel() {
    covers!("R-AUT-10");
    let w = World::new();
    let t = ask(&w, "tablet", A);
    let secret = t.poll.as_str();
    let upper = secret.to_uppercase();
    let wrong = [
        (t.id.as_str(), "wrong"),
        (t.id.as_str(), ""),
        (t.id.as_str(), upper.as_str()),
        ("ffffffff", secret),
        ("", secret),
        ("../../x", secret),
    ];
    for (id, poll_secret) in wrong {
        let state = ops::poll(&w.ctx, id, poll_secret).unwrap();
        assert!(matches!(state, AccessState::Unknown), "{id} {state:?}");
        ops::cancel(&w.ctx, id, poll_secret).unwrap();
    }
    assert_eq!(requests::pending(&w.ctx).len(), 1, "nothing removed");
    ops::cancel(&w.ctx, &t.id, secret).unwrap();
    assert!(requests::pending(&w.ctx).is_empty());
    assert!(matches!(poll(&w, &t), AccessState::Unknown));
    ops::cancel(&w.ctx, &t.id, secret).unwrap();

    // A request picked up reads as unknown.
    w.advance(30);
    let t = ask(&w, "tablet", A);
    requests::allow(&w.ctx, &t.id, Grant::of(DeviceRight::Play)).unwrap();
    token(poll(&w, &t));
    assert!(matches!(poll(&w, &t), AccessState::Unknown));
}

#[test]
fn test_the_auth_store_lock_has_its_place_in_the_order() {
    covers!("R-LCK-03");
    let w = World::new();
    let (ctx, prefix) = (w.ctx.clone(), w.dir.path().join("prefix"));
    let caught = std::thread::spawn(move || {
        let _prefix = podstage_core::prefix::lock::take(&ctx, &prefix).unwrap();
        let _ = requests::hold(&ctx);
    })
    .join()
    .unwrap_err();
    let said = caught.downcast::<String>().unwrap();
    assert!(
        said.contains("lock order: a wait for the AuthStore lock while Prefix is held"),
        "{said}"
    );
}

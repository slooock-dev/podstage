//! The offers the old host keeps for its devices.

use podstage_core::auth::requests::AccessState;
use podstage_core::auth::{devices, invite};
use podstage_core::ops::devices as device_ops;
use podstage_core::ops::handover as ops;
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::{DeviceRight, HandoverCodes};
use podstage_testkit::covers;

use super::{CERT, INVITES, OFFERS, OTHER_CERT, TTL, as_device, code, device, handed, mode, sent};
use crate::auth_support::{
    A, B, T0, World, ask, assert_no_secret, assert_no_secret_logged, capture_logs, poll,
};

#[test]
fn test_each_device_gets_its_own_code_until_it_is_done() {
    covers!("F-HND-05", "F-HND-06");
    capture_logs();
    let w = World::new();
    let laptop = as_device(&device(&w, "laptop", DeviceRight::Manage));
    let tablet = as_device(&device(&w, "tablet", DeviceRight::Play));
    let (ticket, list, giving) = handed(&w);
    ops::accept(&w.ctx, &giving, A, &sent(&ticket, &list, CERT)).unwrap();
    assert_eq!(mode(&w.file(OFFERS)), 0o600);
    assert!(!w.file(INVITES).exists());

    for (caller, n) in [(&laptop, 1), (&tablet, 2)] {
        let own = ops::offers(&w.ctx, caller);
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].code, code(n), "its own, not the other's");
        assert_eq!(own[0].host, "desk", "the name the question showed");
        assert_eq!((&*own[0].address, own[0].port), (A, 47800));
        assert_eq!(own[0].cert, CERT);
    }
    let stranger = podstage_testkit::device();
    assert!(ops::offers(&w.ctx, &stranger).is_empty());
    assert!(ops::offers(&w.ctx, &Caller::Local).is_empty());

    // Nobody ends another device's offer.
    let of_laptop = ops::offers(&w.ctx, &laptop)[0].id.clone();
    ops::done(&w.ctx, &tablet, &of_laptop).unwrap();
    ops::done(&w.ctx, &tablet, "00000000").unwrap();
    assert_eq!(ops::offers(&w.ctx, &laptop).len(), 1);
    ops::done(&w.ctx, &laptop, &of_laptop).unwrap();
    assert!(ops::offers(&w.ctx, &laptop).is_empty());
    let of_tablet = ops::offers(&w.ctx, &tablet)[0].id.clone();
    ops::done(&w.ctx, &tablet, &of_tablet).unwrap();
    assert!(!w.file(OFFERS).exists(), "gone with the last one");
    ops::done(&w.ctx, &Caller::Local, &of_tablet).unwrap_err();
    assert_no_secret_logged(&[&code(1), &code(2), ticket.poll.as_str()]);
}

#[test]
fn test_codes_are_taken_from_the_podstage_that_was_allowed_only() {
    covers!("F-HND-05", "F-HND-06");
    capture_logs();
    let w = World::new();
    device(&w, "laptop", DeviceRight::Play);
    device(&w, "tablet", DeviceRight::Play);
    let (ticket, list, giving) = handed(&w);
    let good = sent(&ticket, &list, CERT);
    let with = |change: fn(&mut HandoverCodes)| {
        let mut bad = good.clone();
        change(&mut bad);
        bad
    };
    for (what, address, bad, refusal) in [
        ("another address", B, good.clone(), Code::NotFound),
        (
            "a wrong secret",
            A,
            with(|s| s.poll = code(9)),
            Code::NotFound,
        ),
        (
            "another request",
            A,
            with(|s| s.id = "00000000".into()),
            Code::NotFound,
        ),
        ("no port", A, with(|s| s.port = 0), Code::Invalid),
        (
            "a short certificate",
            A,
            with(|s| s.cert = "ab".into()),
            Code::Invalid,
        ),
        (
            "an upper case certificate",
            A,
            with(|s| s.cert = s.cert.to_uppercase()),
            Code::Invalid,
        ),
        (
            "an unknown device",
            A,
            with(|s| s.codes[1].id = "00000000".into()),
            Code::Invalid,
        ),
        (
            "a device twice",
            A,
            with(|s| s.codes[1].id = s.codes[0].id.clone()),
            Code::Invalid,
        ),
        (
            "a six-character code",
            A,
            with(|s| s.codes[1].code = "ABC234".into()),
            Code::Invalid,
        ),
        (
            "a code of other characters",
            A,
            with(|s| s.codes[1].code = "g".repeat(64)),
            Code::Invalid,
        ),
        (
            "too many",
            A,
            with(|s| s.codes = vec![s.codes[0].clone(); 65]),
            Code::Invalid,
        ),
    ] {
        let e = ops::accept(&w.ctx, &giving, address, &bad).unwrap_err();
        assert_eq!(e.code, refusal, "{what}");
        assert_no_secret(&e, &[&code(1), &code(2), ticket.poll.as_str()]);
        assert!(!w.file(OFFERS).exists(), "{what}: all or nothing");
    }
    // Sent twice, as after an answer that got lost: replaced.
    ops::accept(&w.ctx, &giving, A, &good).unwrap();
    ops::accept(&w.ctx, &giving, A, &good).unwrap();
    assert_eq!(w.json(OFFERS)["entries"].as_array().unwrap().len(), 2);
}

#[test]
fn test_an_offer_goes_with_its_device() {
    covers!("F-HND-05");
    let w = World::new();
    let laptop = device(&w, "laptop", DeviceRight::Play);
    let (tablet, token) = w.sign_in("tablet");
    let deck = device(&w, "deck", DeviceRight::Play);
    let (ticket, list, giving) = handed(&w);
    // Removed before the codes came.
    devices::revoke(&w.ctx, &deck.id).unwrap();
    ops::accept(&w.ctx, &giving, A, &sent(&ticket, &list, CERT)).unwrap();
    assert!(!w.raw(OFFERS).contains(&code(3)));
    // Removed before it picked its code up.
    device_ops::revoke(&w.ctx, Caller::Local, laptop.id.as_str()).unwrap();
    assert!(!w.raw(OFFERS).contains(&code(1)));
    assert!(ops::offers(&w.ctx, &as_device(&laptop)).is_empty());
    assert_eq!(ops::offers(&w.ctx, &as_device(&tablet)).len(), 1);
    // Signed out by itself.
    devices::sign_out(&w.ctx, &token).unwrap();
    assert!(!w.file(OFFERS).exists());
}

/// The code of a device that managed still lets one in that manages, so it
/// goes when the device may do less here.
#[test]
fn test_a_device_that_may_do_less_loses_its_offer() {
    covers!("F-HND-05");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a"]);
    let laptop = device(&w, "laptop", DeviceRight::Manage);
    let tablet = device(&w, "tablet", DeviceRight::Manage);
    let (ticket, list, giving) = handed(&w);
    ops::accept(&w.ctx, &giving, A, &sent(&ticket, &list, CERT)).unwrap();
    let left = |d: &devices::Device| ops::offers(&w.ctx, &as_device(d)).len();
    devices::set_right(&w.ctx, laptop.id.as_str(), DeviceRight::Play).unwrap();
    assert_eq!((left(&laptop), left(&tablet)), (0, 1));
    assert!(!w.raw(OFFERS).contains(&code(1)));
    devices::set_right(&w.ctx, tablet.id.as_str(), DeviceRight::Manage).unwrap();
    assert_eq!(left(&tablet), 1, "nothing changed");
}

/// The other podstage goes by the list, so a code for a device that manages
/// comes for one that only plays by then.
#[test]
fn test_a_device_lowered_before_the_codes_come_gets_no_offer() {
    covers!("F-HND-05");
    let w = World::new();
    let laptop = device(&w, "laptop", DeviceRight::Manage);
    let tablet = device(&w, "tablet", DeviceRight::Play);
    let (ticket, list, giving) = handed(&w);
    devices::set_right(&w.ctx, laptop.id.as_str(), DeviceRight::Play).unwrap();
    ops::accept(&w.ctx, &giving, A, &sent(&ticket, &list, CERT)).unwrap();
    let left = |d: &devices::Device| ops::offers(&w.ctx, &as_device(d)).len();
    assert_eq!((left(&laptop), left(&tablet)), (0, 1));
    assert!(!w.raw(OFFERS).contains(&code(1)));
}

#[test]
fn test_an_offer_ends_after_thirty_days_and_when_the_clock_jumps() {
    covers!("F-HND-05");
    let w = World::new();
    let laptop = as_device(&device(&w, "laptop", DeviceRight::Play));
    let give = || {
        let (ticket, list, giving) = handed(&w);
        ops::accept(&w.ctx, &giving, A, &sent(&ticket, &list, CERT)).unwrap();
    };
    give();
    w.advance(TTL - 1);
    ops::sweep(&w.ctx).unwrap();
    assert_eq!(ops::offers(&w.ctx, &laptop).len(), 1);
    w.advance(1);
    assert!(ops::offers(&w.ctx, &laptop).is_empty());
    // No readable code outlives its end.
    assert!(w.raw(OFFERS).contains(&code(1)));
    ops::sweep(&w.ctx).unwrap();
    assert!(!w.file(OFFERS).exists());

    give();
    w.clock.set_wall(T0);
    assert!(ops::offers(&w.ctx, &laptop).is_empty());
}

#[test]
fn test_a_device_holds_sixteen_offers_at_most() {
    covers!("F-HND-05");
    let w = World::new();
    let laptop = as_device(&device(&w, "laptop", DeviceRight::Play));
    for n in 0..17 {
        let (ticket, list, giving) = handed(&w);
        let cert = format!("{n:02x}").repeat(32);
        ops::accept(&w.ctx, &giving, A, &sent(&ticket, &list, &cert)).unwrap();
        w.advance(30);
    }
    let own = ops::offers(&w.ctx, &laptop);
    assert_eq!(own.len(), 16);
    assert!(own.iter().all(|o| o.cert != "00".repeat(32)), "the oldest");
    // The same podstage again brings no second one.
    let (ticket, list, giving) = handed(&w);
    let cert = "10".repeat(32);
    ops::accept(&w.ctx, &giving, A, &sent(&ticket, &list, &cert)).unwrap();
    assert_eq!(ops::offers(&w.ctx, &laptop).len(), 16);
}

#[test]
fn test_a_file_that_does_not_read_offers_nothing() {
    covers!("F-HND-05");
    let w = World::new();
    let laptop = device(&w, "laptop", DeviceRight::Play);
    let deck = device(&w, "deck", DeviceRight::Play);
    for bad in ["{", r#"{"schema": 2, "entries": []}"#] {
        w.put(OFFERS, bad);
        assert!(ops::offers(&w.ctx, &as_device(&laptop)).is_empty());
        ops::done(&w.ctx, &as_device(&laptop), "00000000").unwrap();
        ops::sweep(&w.ctx).unwrap();
        assert!(!w.file(OFFERS).exists());
    }
    w.put(OFFERS, "{");
    devices::revoke(&w.ctx, &deck.id).unwrap();
    assert!(!w.file(OFFERS).exists());
}

#[test]
fn test_without_a_handover_there_is_nothing_of_it() {
    covers!("F-HND-08");
    let w = World::new();
    // Nothing is made for a look, not even the store's folder.
    ops::sweep(&w.ctx).unwrap();
    assert_eq!(ops::open(&w.ctx), 0);
    assert!(ops::offers(&w.ctx, &podstage_testkit::device()).is_empty());
    assert!(!w.web().exists());

    super::sandboxes(&w.ctx, &["stream-a", "stream-b"]);
    let laptop = device(&w, "laptop", DeviceRight::Manage);
    device(&w, "deck", DeviceRight::Play);
    let t = ask(&w, "tablet", B);
    device_ops::allow(&w.ctx, Caller::Local, &t.id, device_ops::Ask::default()).unwrap();
    assert!(matches!(poll(&w, &t), AccessState::Allowed { .. }));
    invite::create(
        &w.ctx,
        None,
        podstage_core::auth::rights::Grant::of(DeviceRight::Play),
    )
    .unwrap();
    devices::rename_sandbox(
        &w.ctx,
        &podstage_testkit::sid("stream-a"),
        &podstage_testkit::sid("den"),
    )
    .unwrap();
    devices::revoke(&w.ctx, &laptop.id).unwrap();
    ops::sweep(&w.ctx).unwrap();
    for name in [INVITES, OFFERS] {
        assert!(!w.file(name).exists(), "{name}");
    }
    for name in ["devices.json", "requests.json"] {
        assert!(!w.raw(name).contains("handover"), "{name}");
    }
    let _ = OTHER_CERT;
}

//! The question at the old host and what its answer gives.

use podstage_core::auth::requests::AccessState;
use podstage_core::auth::rights::Grant;
use podstage_core::auth::{devices, requests};
use podstage_core::ops::devices::{self as device_ops, Ask};
use podstage_core::ops::handover as ops;
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::{DeviceRight, HandedDevice};
use podstage_testkit::covers;

use super::{as_device, device, handed};
use crate::auth_support::{A, B, World, ask, assert_no_secret_logged, capture_logs, poll};

#[test]
fn test_only_the_host_itself_allows_another_podstage() {
    covers!("F-HND-02");
    let w = World::new();
    let laptop = device(&w, "laptop", DeviceRight::Manage);
    let t = ops::ask(&w.ctx, "desk", A).unwrap();
    let waiting = requests::pending(&w.ctx);
    assert_eq!(waiting.len(), 1);
    assert!(waiting[0].handover);
    assert_eq!(
        (&*waiting[0].name, &*waiting[0].address, waiting[0].check),
        ("desk", A, t.check)
    );

    // A device that manages does not allow it, by no way in.
    let by = as_device(&laptop);
    for refused in [
        ops::hand_over(&w.ctx, &by, &t.id),
        device_ops::allow(&w.ctx, by.clone(), &t.id, Ask::default()),
    ] {
        assert_eq!(refused.unwrap_err().code, Code::LocalOnly);
    }
    assert!(matches!(poll(&w, &t), AccessState::Pending));

    // The allow of a device is no answer to it either, whoever sends it: a
    // surface that does not know the difference lets nobody in.
    let e = device_ops::allow(&w.ctx, Caller::Local, &t.id, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert!(e.extra["fields"]["handover"].is_string(), "{e:?}");
    let e = requests::allow(&w.ctx, &t.id, Grant::of(DeviceRight::Play)).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert!(matches!(poll(&w, &t), AccessState::Pending));

    ops::hand_over(&w.ctx, &Caller::Local, &t.id).unwrap();
    assert!(matches!(poll(&w, &t), AccessState::HandedOver { .. }));
}

/// A deny hands nothing out: a managing device clears the one place of a
/// request, and who asked waits like after any deny.
#[test]
fn test_a_device_that_manages_denies_another_podstage() {
    covers!("F-HND-02");
    let w = World::new();
    let laptop = as_device(&device(&w, "laptop", DeviceRight::Manage));
    let t = ops::ask(&w.ctx, "desk", A).unwrap();
    device_ops::deny(&w.ctx, laptop, &t.id).unwrap();
    assert!(matches!(poll(&w, &t), AccessState::Denied));
    let again = ops::ask(&w.ctx, "desk", A).unwrap_err();
    assert_eq!(again.code, Code::TooMany);
    ask(&w, "tablet", B);
}

#[test]
fn test_a_device_that_asks_is_not_answered_as_a_podstage() {
    covers!("F-HND-02");
    let w = World::new();
    let t = ask(&w, "tablet", A);
    assert!(!requests::pending(&w.ctx)[0].handover);
    // An ordinary request is stored as 0.12 reads it.
    assert!(!w.raw("requests.json").contains("handover"));
    let e = ops::hand_over(&w.ctx, &Caller::Local, &t.id).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    // It still waits, and a managing device answers it as before.
    let laptop = device(&w, "laptop", DeviceRight::Manage);
    device_ops::allow(&w.ctx, as_device(&laptop), &t.id, Ask::default()).unwrap();
    assert!(matches!(poll(&w, &t), AccessState::Allowed { .. }));
}

#[test]
fn test_the_guards_of_access_requests_hold() {
    covers!("F-HND-02");
    let w = World::new();
    let t = ops::ask(&w.ctx, "desk", A).unwrap();
    let code = |r: podstage_core::error::Result<_>| match r {
        Ok(_) => panic!("asked"),
        Err(podstage_core::error::Error { code, .. }) => code,
    };
    // One waits, of either kind.
    assert_eq!(code(ops::ask(&w.ctx, "den", B)), Code::RequestPending);
    assert_eq!(
        code(requests::ask(&w.ctx, "tablet", B)),
        Code::RequestPending
    );
    assert_eq!(code(ops::ask(&w.ctx, "desk", A)), Code::TooMany);
    device_ops::deny(&w.ctx, Caller::Local, &t.id).unwrap();
    assert!(matches!(poll(&w, &t), AccessState::Denied));
    w.advance(299);
    assert_eq!(code(ops::ask(&w.ctx, "desk", A)), Code::TooMany);
    w.advance(1);
    // Five minutes, then it is gone.
    let t = ops::ask(&w.ctx, "desk", A).unwrap();
    w.advance(300);
    assert!(matches!(poll(&w, &t), AccessState::Expired));
    assert_eq!(
        ops::hand_over(&w.ctx, &Caller::Local, &t.id)
            .unwrap_err()
            .code,
        Code::NotFound
    );
    // Off is off.
    w.set_access_requests(false);
    assert_eq!(code(ops::ask(&w.ctx, "desk", B)), Code::RequestsOff);
}

#[test]
fn test_the_answer_is_the_devices_once_and_no_token() {
    covers!("F-HND-03");
    capture_logs();
    let w = World::new();
    let laptop = device(&w, "laptop", DeviceRight::Manage);
    let tablet = device(&w, "tablet", DeviceRight::Play);
    let cert = "-----BEGIN CERTIFICATE-----\nQUJD\n-----END CERTIFICATE-----\n";
    devices::add_moonlight(&w.ctx, "phone", cert).unwrap();
    let before = w.raw("devices.json");
    let (ticket, list, giving) = handed(&w);

    let shown: Vec<_> = list.iter().map(|d| (&*d.name, d.right)).collect();
    assert_eq!(
        shown,
        [
            ("laptop", DeviceRight::Manage),
            ("tablet", DeviceRight::Play)
        ],
        "a Moonlight is paired by its certificate and is not in it"
    );
    // The ids are drawn for this handover.
    for id in [laptop.id.as_str(), tablet.id.as_str()] {
        assert!(list.iter().all(|d| d.id != id));
    }
    assert_ne!(list[0].id, list[1].id);
    assert!(matches!(poll(&w, &ticket), AccessState::Unknown), "once");
    // The podstage that asked is no device here.
    assert_eq!(w.raw("devices.json"), before);
    assert!(!w.raw("requests.json").contains("desk"));

    let secret = ticket.poll.as_str();
    assert!(giving.proven(&ticket.id, secret));
    assert!(!giving.proven(&ticket.id, "x"));
    assert!(!giving.proven("00000000", secret));
    assert!(!format!("{giving:?}").contains(secret));
    assert_no_secret_logged(&[secret]);
}

#[test]
fn test_what_a_managing_device_leaves_open_takes_an_allowed_handover_with_it() {
    covers!("F-HND-02");
    let w = World::new();
    let laptop = device(&w, "laptop", DeviceRight::Manage);
    let t = ops::ask(&w.ctx, "desk", A).unwrap();
    ops::hand_over(&w.ctx, &Caller::Local, &t.id).unwrap();
    devices::revoke(&w.ctx, &laptop.id).unwrap();
    assert!(matches!(poll(&w, &t), AccessState::Denied));
}

#[test]
fn test_of_more_than_the_limit_those_seen_last_are_given() {
    covers!("F-HND-03");
    let w = World::new();
    let first = device(&w, "device 0", DeviceRight::Play);
    for n in 1..66 {
        w.advance(1);
        device(&w, &format!("device {n}"), DeviceRight::Play);
    }
    w.advance(1);
    devices::touch(&w.ctx, &first.id).unwrap();
    let (_, list, _) = handed(&w);
    assert_eq!(list.len(), 64);
    let has = |name: &str| list.iter().any(|d| d.name == name);
    assert!(has("device 0"), "seen last");
    assert!(!has("device 1") && !has("device 2"));
}

#[test]
fn test_a_hostile_list_is_refused_whole() {
    covers!("F-HND-03");
    let one = |id: &str, name: &str| HandedDevice {
        id: id.into(),
        name: name.into(),
        right: DeviceRight::Play,
    };
    let good = one("0a1b2c3d", "tablet");
    assert_eq!(
        ops::checked(vec![good.clone(), one("1a1b2c3d", " deck ")]).unwrap(),
        [good.clone(), one("1a1b2c3d", "deck")]
    );
    assert!(ops::checked(vec![]).unwrap().is_empty());
    let long = "x".repeat(41);
    for bad in [
        one("", "deck"),
        one("../../etc", "deck"),
        one("0A1B2C3E", "deck"),
        one(&"0".repeat(9), "deck"),
        // An id twice.
        one("0a1b2c3d", "deck"),
        one("1a1b2c3d", ""),
        one("1a1b2c3d", &long),
        one("1a1b2c3d", "de\u{202e}ck"),
        one("1a1b2c3d", "de\nck"),
    ] {
        let e = ops::checked(vec![good.clone(), bad.clone()]).unwrap_err();
        assert_eq!(e.code, Code::NoAnswer, "{bad:?}");
    }
    let many = |n: u32| (0..n).map(|i| one(&format!("{i:08x}"), "deck")).collect();
    assert_eq!(ops::checked(many(64)).unwrap().len(), 64);
    ops::checked(many(65)).unwrap_err();
}

#[test]
fn test_a_host_name_fits_a_request() {
    covers!("F-HND-02");
    assert_eq!(ops::asking_name("desk"), "desk");
    assert_eq!(ops::asking_name(&"d".repeat(63)), "d".repeat(40));
    let w = World::new();
    ops::ask(&w.ctx, &ops::asking_name(&"d".repeat(63)), A).unwrap();
    assert_eq!(ops::host_name(&"d".repeat(63)).unwrap(), "d".repeat(40));
    for bad in ["", "  ", "de\nsk", "de\u{202e}sk"] {
        assert_eq!(ops::host_name(bad), None, "{bad:?}");
    }
}

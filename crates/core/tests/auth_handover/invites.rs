//! The invites of the new host.

use podstage_core::auth::handover::invites as store;
use podstage_core::auth::rights::{Grant, Sandboxes};
use podstage_core::auth::{devices, invite};
use podstage_core::ops::devices::{self as device_ops, Ask};
use podstage_core::ops::handover::{self as ops, Pick};
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::{DeviceRight, HandedDevice};
use podstage_testkit::{covers, sid};

use super::{CERT, INVITES, OFFERS, OTHER_CERT, TTL, as_device, code, device, mode, only};
use crate::auth_support::{
    T0, World, assert_no_secret_logged, capture_logs, other_code, sha256_hex,
};

fn listed() -> Vec<HandedDevice> {
    let one = |id: &str, name: &str, right| HandedDevice {
        id: id.into(),
        name: name.into(),
        right,
    };
    vec![
        one("0a1b2c3d", "laptop", DeviceRight::Manage),
        one("1a1b2c3d", "tablet", DeviceRight::Play),
    ]
}

/// A device that only plays here.
fn pick(id: &str, sandboxes: Option<Sandboxes>) -> Pick {
    let right = None;
    Pick {
        id: id.into(),
        ask: Ask { right, sandboxes },
    }
}

/// A device that manages here as well.
fn managing(id: &str, sandboxes: Option<Sandboxes>) -> Pick {
    let right = Some(DeviceRight::Manage);
    Pick {
        id: id.into(),
        ask: Ask { right, sandboxes },
    }
}

fn cert(hex: &str) -> [u8; 32] {
    ops::certificate(hex).unwrap()
}

/// The codes of the laptop, which will manage, and the tablet.
fn take(w: &World) -> (String, String) {
    let picks = vec![
        managing("0a1b2c3d", None),
        pick("1a1b2c3d", Some(only(&["stream-a"]))),
    ];
    let made = ops::take(&w.ctx, &Caller::Local, &cert(CERT), &listed(), picks).unwrap();
    assert_eq!(made.len(), 2);
    (made[0].as_str().to_owned(), made[1].as_str().to_owned())
}

/// The device that signed in with `code`.
fn signed_in(w: &World, code: &str) -> devices::Device {
    let token = invite::redeem(&w.ctx, code, "whatever it says").unwrap();
    devices::verify(&w.ctx, token.as_str()).unwrap().unwrap()
}

fn refused(w: &World, code: &str) -> Code {
    invite::redeem(&w.ctx, code, "tablet").unwrap_err().code
}

#[test]
fn test_a_code_lets_its_device_in_once() {
    covers!("F-HND-04", "F-HND-06");
    capture_logs();
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a", "stream-b"]);
    let (laptop, tablet) = take(&w);
    for code in [&laptop, &tablet] {
        assert_eq!(code.len(), 64, "256 bits");
        assert!(!w.raw(INVITES).contains(code.as_str()), "stored as a hash");
        assert!(w.raw(INVITES).contains(&sha256_hex(code)));
    }
    assert_ne!(laptop, tablet);
    assert_eq!(mode(&w.file(INVITES)), 0o600);
    assert_eq!(ops::open(&w.ctx), 2);

    let got = signed_in(&w, &tablet);
    assert_eq!(got.name, "tablet", "the name it was taken over with");
    assert_eq!(got.right, DeviceRight::Play);
    assert_eq!(got.sandboxes, only(&["stream-a"]));
    assert_eq!(refused(&w, &tablet), Code::NoInvite, "used");
    assert_eq!(ops::open(&w.ctx), 1);
    let got = signed_in(&w, &laptop);
    assert_eq!(got.right, DeviceRight::Manage);
    assert!(got.sandboxes.is_all());
    assert!(!w.file(INVITES).exists(), "gone with the last one");
    assert!(!w.file(OFFERS).exists());
    assert_no_secret_logged(&[&laptop, &tablet]);
}

#[test]
fn test_a_device_that_manages_there_only_plays_here_unless_asked_for() {
    covers!("F-HND-04");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a"]);
    let play = Some(DeviceRight::Play);
    for (right, sandboxes, opens) in [
        (None, None, only(&[])),
        (play, None, only(&[])),
        (None, Some(only(&["stream-a"])), only(&["stream-a"])),
        (None, Some(Sandboxes::All), Sandboxes::All),
    ] {
        let picks = vec![Pick {
            id: "0a1b2c3d".into(),
            ask: Ask { right, sandboxes },
        }];
        let made = ops::take(&w.ctx, &Caller::Local, &cert(CERT), &listed(), picks).unwrap();
        let got = signed_in(&w, made[0].as_str());
        assert_eq!((got.right, got.sandboxes), (DeviceRight::Play, opens));
    }
}

#[test]
fn test_the_right_to_manage_is_the_local_callers_to_hand_on() {
    covers!("F-HND-04");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a"]);
    let phone = device(&w, "phone", DeviceRight::Manage);
    let take = |pick: Pick| {
        let phone = as_device(&phone);
        ops::take(&w.ctx, &phone, &cert(CERT), &listed(), vec![pick])
    };
    let e = take(managing("0a1b2c3d", None)).unwrap_err();
    assert_eq!(e.code, Code::LocalOnly);
    assert!(!w.file(INVITES).exists());
    let made = take(pick("0a1b2c3d", None)).unwrap();
    assert_eq!(signed_in(&w, made[0].as_str()).right, DeviceRight::Play);
    // One that lost the right in the meantime takes nobody over.
    devices::set_right(&w.ctx, phone.id.as_str(), DeviceRight::Play).unwrap();
    let e = take(pick("1a1b2c3d", None)).unwrap_err();
    assert_eq!(e.code, Code::ManageOnly);
    assert!(!w.file(INVITES).exists());
}

#[test]
fn test_a_wrong_long_code_leaves_the_live_invite_alone() {
    covers!("F-HND-04");
    let w = World::new();
    let live = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    for n in 0..9 {
        assert_eq!(refused(&w, &code(n)), Code::NoInvite);
    }
    assert_eq!(w.tries(), 0);
    assert_eq!(refused(&w, &other_code(live.code.as_str())), Code::BadCode);
    assert_eq!(w.tries(), 1);
    // Nor does a six-character code look at the long ones.
    super::sandboxes(&w.ctx, &["stream-a"]);
    let (laptop, _) = take(&w);
    assert_eq!(refused(&w, &laptop[..6]), Code::BadCode);
    assert_eq!(w.tries(), 2);
    invite::redeem(&w.ctx, live.code.as_str(), "deck").unwrap();
    assert_eq!(ops::open(&w.ctx), 2);
}

#[test]
fn test_a_code_ends_after_thirty_days_and_when_the_clock_jumps() {
    covers!("F-HND-04");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a"]);
    let (laptop, tablet) = take(&w);
    w.advance(TTL - 1);
    signed_in(&w, &laptop);
    w.advance(1);
    assert_eq!(ops::open(&w.ctx), 0);
    assert_eq!(refused(&w, &tablet), Code::NoInvite);
    // The file still holds it until something looks after it.
    assert!(w.file(INVITES).exists());
    ops::sweep(&w.ctx).unwrap();
    assert!(!w.file(INVITES).exists());

    // Back: the end lies further ahead than its lifetime.
    let (laptop, _) = take(&w);
    w.clock.set_wall(T0);
    assert_eq!(ops::open(&w.ctx), 0);
    assert_eq!(refused(&w, &laptop), Code::NoInvite);
}

#[test]
fn test_the_codes_end_with_a_device_that_managed() {
    covers!("F-HND-10");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a"]);
    let phone = device(&w, "phone", DeviceRight::Manage);
    let (_, tablet) = take(&w);
    devices::set_right(&w.ctx, phone.id.as_str(), DeviceRight::Play).unwrap();
    assert!(!w.file(INVITES).exists());
    assert_eq!(refused(&w, &tablet), Code::NoInvite);

    let phone = devices::set_right(&w.ctx, phone.id.as_str(), DeviceRight::Manage).unwrap();
    let (_, tablet) = take(&w);
    device_ops::revoke(&w.ctx, Caller::Local, phone.id.as_str()).unwrap();
    assert_eq!(refused(&w, &tablet), Code::NoInvite);

    // One that only plays takes nothing with it.
    let deck = device(&w, "deck", DeviceRight::Play);
    let (_, tablet) = take(&w);
    device_ops::revoke(&w.ctx, Caller::Local, deck.id.as_str()).unwrap();
    signed_in(&w, &tablet);
}

#[test]
fn test_the_lists_follow_a_rename_and_a_removal() {
    covers!("F-HND-10");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a", "stream-b"]);
    let (_, first) = take(&w);
    devices::rename_sandbox(&w.ctx, &sid("stream-a"), &sid("living-room")).unwrap();
    assert_eq!(signed_in(&w, &first).sandboxes, only(&["living-room"]));

    super::sandboxes(&w.ctx, &["stream-a"]);
    let (_, second) = take(&w);
    devices::drop_sandbox(&w.ctx, &sid("stream-a")).unwrap();
    assert_eq!(
        signed_in(&w, &second).sandboxes,
        only(&[]),
        "a list left empty opens none"
    );
}

#[test]
fn test_what_is_taken_over_is_checked() {
    covers!("F-HND-04");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a"]);
    let twice = vec![pick("1a1b2c3d", None), pick("1a1b2c3d", None)];
    for picks in [
        vec![],
        vec![pick("00000000", None)],
        twice,
        vec![pick("1a1b2c3d", Some(only(&["no-such"])))],
        // A list limits nothing for a device that manages.
        vec![managing("0a1b2c3d", Some(only(&["stream-a"])))],
        // It only plays there.
        vec![managing("1a1b2c3d", None)],
    ] {
        let e = ops::take(&w.ctx, &Caller::Local, &cert(CERT), &listed(), picks).unwrap_err();
        assert_eq!(e.code, Code::Invalid);
        assert!(!w.file(INVITES).exists());
    }
    ops::certificate("AB").unwrap_err();
    ops::certificate(&CERT.to_uppercase()).unwrap_err();
}

#[test]
fn test_taking_over_again_replaces_and_the_number_is_bounded() {
    covers!("F-HND-10");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a"]);
    let (_, first) = take(&w);
    let (_, second) = take(&w);
    assert_eq!(ops::open(&w.ctx), 2, "the same devices of the same host");
    assert_eq!(refused(&w, &first), Code::NoInvite);
    // The tablet of another podstage is another device.
    let made = ops::take(
        &w.ctx,
        &Caller::Local,
        &cert(OTHER_CERT),
        &listed(),
        vec![pick("1a1b2c3d", None)],
    )
    .unwrap();
    assert_eq!(ops::open(&w.ctx), 3);
    assert_eq!(signed_in(&w, &second).name, "tablet");
    assert_eq!(signed_in(&w, made[0].as_str()).name, "tablet 2");

    let many = |n: usize| -> Vec<store::Wanted> {
        (0..n)
            .map(|i| store::Wanted {
                name: format!("device {i}"),
                grant: Grant::of(DeviceRight::Play),
            })
            .collect()
    };
    let before = w.raw(INVITES);
    let e = store::create(&w.ctx, &cert(OTHER_CERT), many(64)).unwrap_err();
    assert_eq!(e.code, Code::TooMany);
    assert_eq!(w.raw(INVITES), before);
    let made = store::create(&w.ctx, &cert(OTHER_CERT), many(63)).unwrap();
    assert_eq!(ops::open(&w.ctx), 64);

    // Back out of a send that failed, then out of all.
    // One of them signed a device in before.
    invite::redeem(&w.ctx, made[0].as_str(), "device 0").unwrap();
    assert_eq!(ops::undo(&w.ctx, &made).unwrap(), 1, "used by then");
    assert_eq!(ops::open(&w.ctx), 1);
    ops::withdraw(&w.ctx).unwrap();
    assert_eq!(ops::open(&w.ctx), 0);
    assert!(!w.file(INVITES).exists());
}

#[test]
fn test_a_file_that_does_not_read_lets_nobody_in() {
    covers!("F-HND-04");
    let w = World::new();
    super::sandboxes(&w.ctx, &["stream-a"]);
    let (laptop, _) = take(&w);
    let good = w.raw(INVITES);
    for bad in [
        "{",
        "[]",
        r#"{"schema": 2, "entries": []}"#,
        &good.replace("\"schema\":1", "\"schema\":1,\"more\":1"),
    ] {
        w.put(INVITES, bad);
        assert_eq!(refused(&w, &laptop), Code::NoInvite, "{bad}");
        assert_eq!(ops::open(&w.ctx), 0);
    }
    ops::sweep(&w.ctx).unwrap();
    assert!(!w.file(INVITES).exists());
    take(&w);
    assert_eq!(ops::open(&w.ctx), 2);
}

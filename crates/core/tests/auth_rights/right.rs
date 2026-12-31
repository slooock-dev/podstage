//! The right of a web device: a new one plays, the local caller alone
//! raises one to manage, the register spells it only for a device that
//! plays, and what such a device paired is bound to it.

use podstage_core::auth::devices::{self, Change, Device};
use podstage_core::auth::rights::{self, Grant, Sandboxes};
use podstage_core::auth::{invite, requests};
use podstage_core::ops::devices::{self as ops, Ask};
use podstage_core::run::{Caller, Ctx};
use podstage_proto::Code;
use podstage_proto::api::DeviceRight::{self, Manage, Play};
use podstage_testkit::covers;
use serde_json::json;

use super::{
    AuthWorld, CERT_A, CERT_B, SHA_A, SHA_B, T0, as_device, local_only, only, sandboxes,
    sha256_hex, sid,
};
use crate::auth_support::{ask, poll, token};

/// A device that manages, as the host's owner made it.
fn manager(w: &AuthWorld, name: &str) -> Device {
    let (device, _) = w.sign_in(name);
    ops::set_right(&w.ctx, device.id.as_str(), Manage).unwrap()
}

fn wants(right: DeviceRight) -> Ask {
    Ask {
        right: Some(right),
        sandboxes: None,
    }
}

/// A certificate paired by `by`, as `ops::pair_moonlight` adds it: with
/// the sandboxes its pairer opens then.
fn paired(ctx: &Ctx, name: &str, cert: &str, by: &Device) -> Device {
    let grant = || rights::of(ctx, &as_device(by));
    devices::add_moonlight_if(ctx, name, cert, Some(&by.id), grant, |_| Ok(())).unwrap()
}

fn right_of(w: &AuthWorld, d: &Device) -> DeviceRight {
    devices::find(&w.ctx, &d.id).unwrap().unwrap().right
}

#[test]
fn test_a_new_device_plays() {
    covers!("F-DEV-13", "F-DEV-15");
    let w = AuthWorld::new();
    let (invited, _) = w.sign_in("tablet");
    assert_eq!(invited.right, Play);
    let t = ask(&w, "phone", "192.0.2.10");
    ops::allow(&w.ctx, Caller::Local, &t.id, Ask::default()).unwrap();
    let asked = token(poll(&w, &t));
    assert_eq!(
        devices::verify(&w.ctx, &asked).unwrap().unwrap().right,
        Play
    );
    let stored = w.json("devices.json");
    for device in stored["devices"].as_array().unwrap() {
        assert_eq!(device["right"], "play", "{device}");
    }
    // The host's owner grants manage: with the allow, the invite, or later.
    let t = ask(&w, "deck", "192.0.2.11");
    ops::allow(&w.ctx, Caller::Local, &t.id, wants(Manage)).unwrap();
    let asked = token(poll(&w, &t));
    assert_eq!(
        devices::verify(&w.ctx, &asked).unwrap().unwrap().right,
        Manage
    );
    let inv = ops::invite(&w.ctx, Caller::Local, false, wants(Manage)).unwrap();
    let redeemed = ops::pair(&w.ctx, inv.code.as_str(), "laptop").unwrap();
    let laptop = devices::verify(&w.ctx, redeemed.as_str()).unwrap().unwrap();
    assert_eq!(laptop.right, Manage);
    let raised = ops::set_right(&w.ctx, "tablet", Manage).unwrap();
    assert_eq!((raised.id, raised.right), (invited.id, Manage));
}

#[test]
fn test_no_device_raises_one() {
    covers!("F-DEV-15");
    let w = AuthWorld::new();
    let deck = manager(&w, "deck");
    let (tablet, _) = w.sign_in("tablet");
    let me = || as_device(&deck);
    let raise = |right| Change {
        right: Some(right),
        ..Change::default()
    };
    let before = w.raw("devices.json");

    // Another device, its own record, an unknown id: the same refusal
    // before anything is looked up, and no other field of it is written.
    for id in [tablet.id.as_str(), deck.id.as_str(), "ffffffff"] {
        local_only(ops::patch(&w.ctx, me(), id, raise(Manage)).unwrap_err());
        let more = Change {
            name: Some("renamed"),
            sandboxes: Some(Sandboxes::Only(Vec::new())),
            ..raise(Manage)
        };
        local_only(ops::patch(&w.ctx, me(), id, more).unwrap_err());
    }
    assert_eq!(w.raw("devices.json"), before);

    // An invite, plain or as a second sign-in of the device itself.
    local_only(ops::invite(&w.ctx, me(), false, wants(Manage)).unwrap_err());
    for right in [None, Some(Play), Some(Manage)] {
        local_only(
            ops::invite(
                &w.ctx,
                me(),
                true,
                Ask {
                    right,
                    sandboxes: None,
                },
            )
            .unwrap_err(),
        );
    }
    assert!(!w.file("invite.json").exists());

    // A request: refused it waits on, and the device's own allow plays.
    let t = ask(&w, "phone", "192.0.2.10");
    local_only(ops::allow(&w.ctx, me(), &t.id, wants(Manage)).unwrap_err());
    assert_eq!(requests::pending(&w.ctx).len(), 1);
    ops::allow(&w.ctx, me(), &t.id, Ask::default()).unwrap();
    // A second allow of the answered request changes nothing.
    let e = ops::allow(&w.ctx, Caller::Local, &t.id, wants(Manage)).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    let phone = token(poll(&w, &t));
    let phone = devices::verify(&w.ctx, &phone).unwrap().unwrap();
    assert_eq!(phone.right, Play);
    let inv = ops::invite(&w.ctx, me(), false, wants(Play)).unwrap();
    let laptop = ops::pair(&w.ctx, inv.code.as_str(), "laptop").unwrap();
    let laptop = devices::verify(&w.ctx, laptop.as_str()).unwrap().unwrap();
    assert_eq!(laptop.right, Play);

    // Lowering is open to it, itself last: then it is one that plays.
    ops::set_right(&w.ctx, "tablet", Manage).unwrap();
    let low = ops::patch(&w.ctx, me(), tablet.id.as_str(), raise(Play)).unwrap();
    assert_eq!(low.right, Play);
    ops::patch(&w.ctx, me(), deck.id.as_str(), raise(Play)).unwrap();
    assert_eq!(right_of(&w, &deck), Play);
    local_only(ops::patch(&w.ctx, me(), deck.id.as_str(), raise(Manage)).unwrap_err());
}

#[test]
fn test_a_moonlight_device_never_manages() {
    covers!("F-DEV-02", "F-DEV-13");
    let w = AuthWorld::new();
    let deck = devices::add_moonlight(&w.ctx, "deck", CERT_A).unwrap();
    assert_eq!(deck.right, Play);
    let before = w.raw("devices.json");
    assert!(!before.contains("right"), "{before}");
    let e = ops::set_right(&w.ctx, "deck", Manage).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    ops::set_right(&w.ctx, "deck", Play).unwrap();
    assert_eq!(w.raw("devices.json"), before);
    // A record that says otherwise is no register.
    let mut store = w.json("devices.json");
    store["devices"][0]["right"] = json!("manage");
    w.put("devices.json", &store.to_string());
    assert_eq!(devices::list(&w.ctx).unwrap_err().code, Code::StoreInvalid);
}

#[test]
fn test_a_register_without_players_is_the_one_of_011() {
    covers!("F-DEV-01", "F-DEV-13");
    let w = AuthWorld::new();
    let secret = "t".repeat(43);
    // The file as 0.11 writes it, byte for byte.
    let old = format!(
        "{{\"schema\":1,\"devices\":[{{\"id\":\"0a1b2c3d\",\"name\":\"steamdeck\",\"created\":{T0},\
         \"hashes\":[\"{}\"],\"kind\":\"web\",\"sandboxes\":\"all\"}}]}}",
        sha256_hex(&secret)
    );
    w.put("devices.json", &old);
    let deck = devices::verify(&w.ctx, &secret).unwrap().unwrap();
    assert_eq!(deck.right, Manage, "a device of 0.11 keeps what it could");
    devices::rename(&w.ctx, &deck.id, "tablet").unwrap();
    devices::rename(&w.ctx, &deck.id, "steamdeck").unwrap();
    assert_eq!(w.raw("devices.json"), old);
    // Lowered and raised again the field is gone.
    ops::set_right(&w.ctx, "steamdeck", Play).unwrap();
    assert_eq!(w.json("devices.json")["devices"][0]["right"], "play");
    ops::set_right(&w.ctx, "steamdeck", Manage).unwrap();
    assert_eq!(w.raw("devices.json"), old);
}

#[test]
fn test_what_a_device_of_play_paired_goes_with_it() {
    covers!("F-DEV-09", "F-DEV-17");
    let w = AuthWorld::new();
    let gone = |w: &AuthWorld| devices::by_cert(&w.ctx, SHA_A).unwrap().is_none();
    let other = |w: &AuthWorld| devices::by_cert(&w.ctx, SHA_B).unwrap().is_some();
    devices::add_moonlight(&w.ctx, "tv", CERT_B).unwrap();

    let (tablet, _) = w.sign_in("tablet");
    paired(&w.ctx, "tablet moonlight", CERT_A, &tablet);
    ops::revoke(&w.ctx, Caller::Local, "tablet").unwrap();
    assert!(gone(&w) && other(&w), "revoked by name");

    let (tablet, _) = w.sign_in("tablet");
    paired(&w.ctx, "tablet moonlight", CERT_A, &tablet);
    ops::revoke(&w.ctx, Caller::Local, tablet.id.as_str()).unwrap();
    assert!(gone(&w) && other(&w), "revoked by id");

    let (tablet, secret) = w.sign_in("tablet");
    paired(&w.ctx, "tablet moonlight", CERT_A, &tablet);
    ops::logout(&w.ctx, as_device(&tablet), &secret).unwrap();
    assert!(gone(&w) && other(&w), "signed out");

    // A device that manages paired for the host: its pairings stay.
    let deck = manager(&w, "deck");
    paired(&w.ctx, "deck moonlight", CERT_A, &deck);
    ops::revoke(&w.ctx, Caller::Local, "deck").unwrap();
    assert!(!gone(&w) && other(&w));
}

#[test]
fn test_what_a_device_of_play_paired_opens_no_more_than_it() {
    covers!("F-DEV-03", "F-DEV-17");
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a", "stream-b"]);
    let (tablet, _) = w.sign_in("tablet");
    let theirs = paired(&w.ctx, "tablet moonlight", CERT_A, &tablet);
    let set = |d: &Device, to: Sandboxes| ops::set_sandboxes(&w.ctx, d.id.as_str(), to).unwrap();
    let opens = |want: Sandboxes| {
        let listed = devices::list(&w.ctx).unwrap();
        assert_eq!(listed[1].sandboxes, want, "in the list");
        let head = devices::moonlight(&w.ctx).unwrap().remove(0).0;
        assert_eq!(head.sandboxes, want, "for the head");
        let by_cert = devices::by_cert(&w.ctx, SHA_A).unwrap().unwrap();
        assert_eq!(by_cert.sandboxes, want, "by certificate");
        for name in ["stream-a", "stream-b"] {
            let may = rights::may_open(&w.ctx, &as_device(&theirs), &sid(name)).unwrap();
            assert_eq!(may, want.allows(&sid(name)), "{name}");
        }
    };
    opens(Sandboxes::All);
    set(&tablet, only(&["stream-a"]));
    opens(only(&["stream-a"]));
    // Its own list, too wide or set anew, changes nothing about that.
    let answer = set(&theirs, only(&["stream-a", "stream-b"]));
    assert_eq!(answer.sandboxes, only(&["stream-a"]));
    opens(only(&["stream-a"]));
    set(&theirs, only(&["stream-b"]));
    opens(only(&[]));
    set(&tablet, Sandboxes::All);
    opens(only(&["stream-b"]));
    // Once its pairer manages, it is bound no longer.
    set(&tablet, only(&["stream-a"]));
    ops::set_right(&w.ctx, "tablet", Manage).unwrap();
    opens(only(&["stream-b"]));
}

#[test]
fn test_an_answer_without_a_right_plays() {
    covers!("F-AUT-01", "F-AUT-03", "F-DEV-13");
    // An invite and an allowed request left by 0.11 name no right.
    let w = AuthWorld::new();
    let inv = invite::create(&w.ctx, None, Grant::of(Play)).unwrap();
    assert!(!w.raw("invite.json").contains("right"));
    let device = ops::pair(&w.ctx, inv.code.as_str(), "tablet").unwrap();
    let device = devices::verify(&w.ctx, device.as_str()).unwrap().unwrap();
    assert_eq!(device.right, Play);
    let t = ask(&w, "phone", "192.0.2.10");
    requests::allow(&w.ctx, &t.id, Grant::of(Play)).unwrap();
    assert!(!w.raw("requests.json").contains("right"));
    let device = devices::verify(&w.ctx, &token(poll(&w, &t)))
        .unwrap()
        .unwrap();
    assert_eq!(device.right, Play);
}

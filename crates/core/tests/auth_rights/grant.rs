//! The sandboxes chosen where a device is let in: with its allow or its
//! invite, by the host or by a device that manages, and followed until the
//! device picks its token up.

use podstage_core::auth::devices::{self, Device};
use podstage_core::auth::rights::{self, Sandboxes};
use podstage_core::auth::{invite, requests};
use podstage_core::error::Error;
use podstage_core::ops::devices::{self as ops, Ask};
use podstage_core::ops::{sandboxes as sandbox_ops, settings};
use podstage_core::run::{Caller, Ctx};
use podstage_core::sandbox;
use podstage_proto::Code;
use podstage_proto::api::DeviceRight::{Manage, Play};
use podstage_proto::api::SandboxNew;
use podstage_testkit::{Lines, covers};
use serde_json::json;

use super::sandbox_world::world;
use super::{AuthWorld, as_device, only, rights_of, sandboxes, sid};
use crate::auth_support::{ask, poll, switch_patch, token};

fn to(sandboxes: Sandboxes) -> Ask {
    Ask {
        right: None,
        sandboxes: Some(sandboxes),
    }
}

/// The device an invite with `ask` signs in.
fn invited(ctx: &Ctx, by: Caller, ask: Ask, name: &str) -> Device {
    let inv = ops::invite(ctx, by, false, ask).unwrap();
    let token = ops::pair(ctx, inv.code.as_str(), name).unwrap();
    devices::verify(ctx, token.as_str()).unwrap().unwrap()
}

fn bad_list(e: &Error) {
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(e.extra["fields"].get("sandboxes").is_some(), "{e:?}");
}

#[test]
fn test_a_new_device_opens_the_sandboxes_it_was_given() {
    covers!("F-DEV-18");
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a", "stream-b"]);
    let (deck, _) = w.sign_in("deck");
    ops::set_right(&w.ctx, "deck", Manage).unwrap();
    // One address asks once in a while, so each round asks from its own.
    for (by, address) in [
        (Caller::Local, "192.0.2.10"),
        (as_device(&deck), "192.0.2.11"),
    ] {
        let tablet = invited(&w.ctx, by.clone(), to(only(&["stream-b"])), "tablet");
        assert_eq!(
            (tablet.right, &tablet.sandboxes),
            (Play, &only(&["stream-b"]))
        );
        let may = |name| rights::may_open(&w.ctx, &as_device(&tablet), &sid(name)).unwrap();
        assert!(may("stream-b") && !may("stream-a"));

        let t = ask(&w, "phone", address);
        ops::allow(&w.ctx, by.clone(), &t.id, to(only(&["stream-a"]))).unwrap();
        let phone = devices::verify(&w.ctx, &token(poll(&w, &t)))
            .unwrap()
            .unwrap();
        assert_eq!((phone.right, phone.sandboxes), (Play, only(&["stream-a"])));

        // All is its own answer, and what a request without the field gets
        // from a caller that opens every sandbox.
        for ask in [to(Sandboxes::All), Ask::default()] {
            let all = invited(&w.ctx, by.clone(), ask, "laptop");
            assert_eq!(all.sandboxes, Sandboxes::All);
        }
        for d in ["tablet", "phone", "laptop", "laptop 2"] {
            ops::revoke(&w.ctx, Caller::Local, d).unwrap();
        }
    }
}

#[test]
fn test_a_choice_that_fits_nothing_lets_nobody_in() {
    covers!("F-DEV-18");
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a"]);
    let t = ask(&w, "phone", "192.0.2.10");
    let manage = Ask {
        right: Some(Manage),
        sandboxes: Some(only(&["stream-a"])),
    };
    // A name that is no sandbox; a list beside manage, which limits nothing.
    for wrong in [to(only(&["stream-a", "stream-c"])), manage] {
        bad_list(&ops::invite(&w.ctx, Caller::Local, false, wrong.clone()).unwrap_err());
        bad_list(&ops::allow(&w.ctx, Caller::Local, &t.id, wrong).unwrap_err());
    }
    assert!(!w.file("invite.json").exists());
    assert_eq!(requests::pending(&w.ctx).len(), 1, "the request waits on");
    ops::allow(&w.ctx, Caller::Local, &t.id, to(only(&["stream-a"]))).unwrap();
}

/// A device that was not picked up yet follows its sandboxes like one that
/// was: renamed, removed, and none that is new under an old name.
#[test]
fn test_a_choice_follows_its_sandboxes_until_it_is_used() {
    covers!("F-DEV-04", "F-DEV-18");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
    let ctx = &w.ctx;
    settings::patch(ctx, Caller::Local, switch_patch(true)).unwrap();
    let request = requests::ask(ctx, "phone", "192.0.2.10").unwrap();
    ops::allow(ctx, Caller::Local, &request.id, to(only(&["stream-b"]))).unwrap();
    let inv = ops::invite(
        ctx,
        Caller::Local,
        false,
        to(only(&["stream-a", "stream-b"])),
    )
    .unwrap();

    w.idle();
    sandbox::rename(ctx, &sid("stream-b"), &sid("stream-c")).unwrap();
    w.idle();
    sandbox::delete(ctx, &sid("stream-a"), false, &Lines::default()).unwrap();
    let new = serde_json::from_value::<SandboxNew>(json!({ "name": "stream-b" })).unwrap();
    sandbox_ops::add(ctx, Caller::Local, new).unwrap();

    let tablet = invite::redeem(ctx, inv.code.as_str(), "tablet").unwrap();
    let tablet = devices::verify(ctx, tablet.as_str()).unwrap().unwrap();
    assert_eq!(rights_of(ctx, &tablet), only(&["stream-c"]));
    w.idle();
    sandbox::delete(ctx, &sid("stream-c"), false, &Lines::default()).unwrap();
    let state = requests::poll(ctx, &request.id, request.poll.as_str()).unwrap();
    let phone = devices::verify(ctx, &token(state)).unwrap().unwrap();
    assert_eq!(phone.sandboxes, only(&[]), "emptied, never every sandbox");
    w.fake.finish();
}

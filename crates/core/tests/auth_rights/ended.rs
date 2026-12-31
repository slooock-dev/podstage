//! What a device that manages leaves open ends with its right: the live
//! invite and an allowed request nobody picked up. Neither names its
//! giver, so one of the host ends with it.

use std::os::unix::fs::symlink;

use podstage_core::auth::devices::{self, Change, Device};
use podstage_core::auth::requests::{AccessState, AccessTicket};
use podstage_core::auth::rights::Sandboxes;
use podstage_core::ops::devices::{self as ops, Ask};
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::DeviceRight::{Manage, Play};
use podstage_testkit::covers;

use super::{AuthWorld, CERT_A, SHA_A, as_device, only, sandboxes};
use crate::auth_support::{ask, poll, token};

/// A world of two sandboxes and `deck`, which manages, with its token.
fn world() -> (AuthWorld, Device, String) {
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a", "stream-b"]);
    let (_, secret) = w.sign_in("deck");
    let deck = ops::set_right(&w.ctx, "deck", Manage).unwrap();
    (w, deck, secret)
}

/// A code and an allowed request, both made by `by`.
fn open(w: &AuthWorld, by: &Caller) -> (String, AccessTicket) {
    let t = ask(w, "phone", "192.0.2.10");
    ops::allow(&w.ctx, by.clone(), &t.id, Ask::default()).unwrap();
    let inv = ops::invite(&w.ctx, by.clone(), false, Ask::default()).unwrap();
    (inv.code.as_str().to_owned(), t)
}

fn change(
    right: Option<podstage_proto::api::DeviceRight>,
    to: Option<Sandboxes>,
) -> Change<'static> {
    Change {
        right,
        sandboxes: to,
        ..Change::default()
    }
}

type Way = (&'static str, fn(&AuthWorld, &Device, &str));

/// Every way a device that manages goes or gets less.
const LESS: &[Way] = &[
    ("removed by name", |w, _, _| {
        ops::revoke(&w.ctx, Caller::Local, "deck").unwrap();
    }),
    ("removed by itself", |w, d, _| {
        ops::revoke(&w.ctx, as_device(d), d.id.as_str()).unwrap();
    }),
    ("signed out", |w, d, secret| {
        ops::logout(&w.ctx, as_device(d), secret).unwrap();
    }),
    ("lowered", |w, _, _| {
        ops::set_right(&w.ctx, "deck", Play).unwrap();
    }),
    ("lowered with a list", |w, d, _| {
        let less = change(Some(Play), Some(only(&["stream-a"])));
        ops::patch(&w.ctx, Caller::Local, d.id.as_str(), less).unwrap();
    }),
    ("narrowed from every sandbox", |w, _, _| {
        ops::set_sandboxes(&w.ctx, "deck", only(&["stream-a", "stream-b"])).unwrap();
    }),
];

#[test]
fn test_what_a_managing_device_left_open_ends_with_its_right() {
    covers!("F-DEV-15");
    for by_host in [false, true] {
        for (way, less) in LESS {
            let (w, deck, secret) = world();
            let by = if by_host {
                Caller::Local
            } else {
                as_device(&deck)
            };
            let (code, t) = open(&w, &by);
            less(&w, &deck, &secret);
            let e = ops::pair(&w.ctx, &code, "deck").unwrap_err();
            assert_eq!(e.code, Code::NoInvite, "{way}: {e}");
            let state = poll(&w, &t);
            assert!(matches!(state, AccessState::Denied), "{way}: {state:?}");
            let left = devices::list(&w.ctx).unwrap();
            assert!(left.iter().all(|d| d.id == deck.id), "{way}: {left:?}");
        }
    }
    // A name less in a list that stays one.
    let (w, deck, _) = world();
    ops::set_sandboxes(&w.ctx, "deck", only(&["stream-a", "stream-b"])).unwrap();
    let (code, t) = open(&w, &as_device(&deck));
    ops::set_sandboxes(&w.ctx, "deck", only(&["stream-b"])).unwrap();
    assert_eq!(
        ops::pair(&w.ctx, &code, "deck").unwrap_err().code,
        Code::NoInvite
    );
    assert!(matches!(poll(&w, &t), AccessState::Denied));
}

/// Nobody loses a code for a change that takes no managing device anything.
#[test]
fn test_other_changes_leave_an_invite_and_an_allow_alone() {
    covers!("F-DEV-15");
    let (w, deck, _) = world();
    let (tablet, _) = w.sign_in("tablet");
    w.sign_in("tv");
    let (code, t) = open(&w, &as_device(&deck));
    ops::set_sandboxes(&w.ctx, "tablet", only(&["stream-a"])).unwrap();
    devices::rename(&w.ctx, &deck.id, "console").unwrap();
    ops::set_right(&w.ctx, "console", Manage).unwrap();
    ops::set_sandboxes(&w.ctx, "console", Sandboxes::All).unwrap();
    ops::set_right(&w.ctx, "tv", Manage).unwrap();
    ops::revoke(&w.ctx, as_device(&deck), tablet.id.as_str()).unwrap();
    token(poll(&w, &t));
    ops::pair(&w.ctx, &code, "laptop").unwrap();
}

/// A request of the device that was let through before it went, and does
/// its work after.
#[test]
fn test_a_request_on_its_way_opens_nothing_for_a_gone_device() {
    covers!("F-DEV-15");
    for (lowered, want) in [(false, Code::Unauthorized), (true, Code::ManageOnly)] {
        let (w, deck, _) = world();
        let t = ask(&w, "phone", "192.0.2.10");
        if lowered {
            ops::set_right(&w.ctx, "deck", Play).unwrap();
        } else {
            ops::revoke(&w.ctx, Caller::Local, "deck").unwrap();
        }
        let named = || Ask {
            right: None,
            sandboxes: Some(only(&["stream-a"])),
        };
        let e = ops::invite(&w.ctx, as_device(&deck), false, named()).unwrap_err();
        assert_eq!(e.code, want, "{e}");
        assert!(!w.file("invite.json").exists());
        let e = ops::allow(&w.ctx, as_device(&deck), &t.id, named()).unwrap_err();
        assert_eq!(e.code, want, "{e}");
        assert!(matches!(poll(&w, &t), AccessState::Pending), "waits on");
    }
    // A pairing waits for the PIN up to a minute.
    let (w, deck, _) = world();
    ops::revoke(&w.ctx, Caller::Local, "deck").unwrap();
    let all = || Ok(Sandboxes::All);
    let by = Some(&deck.id);
    let e = devices::add_moonlight_if(&w.ctx, "tv", CERT_A, by, all, |_| Ok(())).unwrap_err();
    assert_eq!(e.code, Code::Unauthorized, "{e}");
    assert!(devices::by_cert(&w.ctx, SHA_A).unwrap().is_none());
}

/// A request file that cannot be read may hold an allow: it goes, and
/// never keeps the device.
#[test]
fn test_a_request_file_that_cannot_be_read_goes_with_the_device() {
    covers!("F-DEV-15");
    let (w, _, _) = world();
    let file = w.file("requests.json");
    symlink("requests.json", &file).unwrap();
    ops::revoke(&w.ctx, Caller::Local, "deck").unwrap();
    assert!(devices::list(&w.ctx).unwrap().is_empty());
    assert!(file.symlink_metadata().is_err());
    // One that is no store of requests lets nobody in.
    let (w, _, _) = world();
    w.put("requests.json", "{");
    ops::set_right(&w.ctx, "deck", Play).unwrap();
    assert_eq!(devices::list(&w.ctx).unwrap()[0].right, Play);
}

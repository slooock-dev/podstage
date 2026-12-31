//! Invites: the code, its tries and its life, the device name rules,
//! and link invites, which add a token to a device that only plays.

use podstage_core::auth::rights::Grant;
use podstage_core::auth::{devices, invite};
use podstage_core::ops::devices as ops;
use podstage_proto::api::DeviceRight;
use podstage_proto::{Code, DeviceId};
use podstage_testkit::covers;

use crate::auth_support::{T0, World, other_code, sha256_hex};

const ALPHABET: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";

#[test]
fn test_invite_tries_are_global() {
    covers!("R-AUT-05", "F-AUT-01", "T-AUT-03");
    let w = World::new();
    for _ in 0..50 {
        let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
        let code = inv.code.as_str();
        assert_eq!(code.len(), 6);
        assert!(code.chars().all(|c| ALPHABET.contains(c)), "{code}");
        assert_eq!(inv.expires, T0 + 900);
        assert_eq!(inv.device, None);
    }

    // Four wrong tries leave the invite usable; the live code spends none.
    let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let code = inv.code.as_str();
    for n in 1..=4 {
        let e = invite::redeem(&w.ctx, &other_code(code), "steamdeck").unwrap_err();
        assert_eq!(e.code, Code::BadCode);
        assert_eq!(w.tries(), n);
    }
    let spaced = format!("{}-{} {}", &code[..2], &code[2..4], &code[4..]).to_lowercase();
    invite::redeem(&w.ctx, &spaced, "steamdeck").unwrap();
    // Success deletes it.
    assert!(!w.file("invite.json").exists());
    assert_eq!(
        invite::redeem(&w.ctx, code, "tablet").unwrap_err().code,
        Code::NoInvite
    );

    // The fifth wrong try deletes it; the right code finds nothing then.
    let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    for _ in 0..5 {
        let e = invite::redeem(&w.ctx, "", "tablet").unwrap_err();
        assert_eq!(e.code, Code::BadCode);
    }
    assert!(!w.file("invite.json").exists());
    let e = invite::redeem(&w.ctx, inv.code.as_str(), "tablet").unwrap_err();
    assert_eq!(e.code, Code::NoInvite);

    // A new invite replaces the live one: the old code is a wrong try
    // against the new one, which starts with no tries.
    let old = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let e = invite::redeem(&w.ctx, &other_code(old.code.as_str()), "tablet").unwrap_err();
    assert_eq!(e.code, Code::BadCode);
    let new = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    assert_eq!(w.tries(), 0);
    if new.code.as_str() != old.code.as_str() {
        let e = invite::redeem(&w.ctx, old.code.as_str(), "tablet").unwrap_err();
        assert_eq!(e.code, Code::BadCode);
        assert_eq!(w.tries(), 1);
    }
    invite::redeem(&w.ctx, new.code.as_str(), "tablet").unwrap();

    // 900 s of life by the clock; a clock set back until the deadline
    // lies more than 900 s ahead ends it.
    let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    w.advance(899);
    let e = invite::redeem(&w.ctx, &other_code(inv.code.as_str()), "tablet").unwrap_err();
    assert_eq!(e.code, Code::BadCode, "still live at 899 s");
    w.advance(1);
    let e = invite::redeem(&w.ctx, inv.code.as_str(), "tablet").unwrap_err();
    assert_eq!(e.code, Code::NoInvite);
    assert!(!w.file("invite.json").exists());
    let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    w.clock.set_wall(T0);
    let e = invite::redeem(&w.ctx, inv.code.as_str(), "tablet").unwrap_err();
    assert_eq!(e.code, Code::NoInvite);

    // An invite file that does not read is no invite, and is removed.
    let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    w.put("invite.json", "{\"schema\":1,");
    let e = invite::redeem(&w.ctx, inv.code.as_str(), "tablet").unwrap_err();
    assert_eq!(e.code, Code::NoInvite);
    assert!(!w.file("invite.json").exists());
}

#[test]
fn test_bad_device_name_spends_no_try() {
    covers!("R-AUT-06", "F-AUT-03", "T-AUT-03");
    let w = World::new();
    let (deck, _) = w.sign_in("steamdeck");
    let bad = [
        String::new(),
        "   ".to_owned(),
        "x".repeat(41),
        "tab\u{7}let".to_owned(),
        "tab\u{202e}let".to_owned(),
        "tab\u{200b}let".to_owned(),
        "\u{e000}".to_owned(),
        "tab\u{378}let".to_owned(),
    ];
    let mut per_kind = Vec::new();
    for link in [None, Some(&deck.id)] {
        let inv = invite::create(&w.ctx, link, Grant::of(DeviceRight::Play)).unwrap();
        let mut details = Vec::new();
        for name in &bad {
            let e = invite::redeem(&w.ctx, inv.code.as_str(), name).unwrap_err();
            assert_eq!(e.code, Code::BadDevice, "{name:?}");
            assert_eq!(w.tries(), 0, "{name:?}");
            details.push(e.detail);
        }
        // Also with a wrong code: the name is refused before the code.
        let e = invite::redeem(&w.ctx, &other_code(inv.code.as_str()), "").unwrap_err();
        assert_eq!(e.code, Code::BadDevice);
        assert_eq!(w.tries(), 0);
        invite::redeem(&w.ctx, inv.code.as_str(), "  tablet\u{1c}  ").unwrap();
        per_kind.push(details);
    }
    // The refusals read the same for both kinds: the answer must not tell
    // which kind is live.
    assert_eq!(per_kind[0], per_kind[1]);

    // Stripped, 40 characters at most, unique case-blind by suffix.
    let names: Vec<String> = devices::list(&w.ctx)
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert_eq!(names, ["steamdeck", "tablet"]);
    let forty = "a".repeat(40);
    assert_eq!(w.sign_in(&forty).0.name, forty);
    assert_eq!(w.sign_in("Tablet").0.name, "Tablet 2");
    assert_eq!(w.sign_in("TABLET").0.name, "TABLET 3");
    let spaced = format!("{} bb", "a".repeat(37));
    assert_eq!(w.sign_in(&spaced).0.name, spaced);
    assert_eq!(w.sign_in(&spaced).0.name, format!("{} 2", "a".repeat(37)));
    assert_eq!(w.sign_in("STRASSE").0.name, "STRASSE");
    assert_eq!(w.sign_in("straße").0.name, "straße 2");
}

#[test]
fn test_link_invite_takes_the_device_from_the_caller() {
    covers!("R-AUT-07", "F-AUT-02", "T-AUT-05");
    let w = World::new();
    let (deck, first) = w.sign_in("steamdeck");
    let inv = invite::create(&w.ctx, Some(&deck.id), Grant::of(DeviceRight::Play)).unwrap();
    assert_eq!(inv.device.as_deref(), Some("steamdeck"));
    let second = invite::redeem(&w.ctx, inv.code.as_str(), "tablet")
        .unwrap()
        .into_string();
    assert_eq!(devices::list(&w.ctx).unwrap(), std::slice::from_ref(&deck));
    assert_eq!(
        devices::verify(&w.ctx, &second).unwrap().as_ref(),
        Some(&deck)
    );
    assert_eq!(
        devices::verify(&w.ctx, &first).unwrap().as_ref(),
        Some(&deck)
    );

    // A device that manages takes no second sign-in: whoever redeemed the
    // code would manage without the host.
    let inv = invite::create(&w.ctx, Some(&deck.id), Grant::of(DeviceRight::Play)).unwrap();
    devices::set_right(&w.ctx, deck.id.as_str(), DeviceRight::Manage).unwrap();
    let e = invite::redeem(&w.ctx, inv.code.as_str(), "tablet").unwrap_err();
    assert_eq!(e.code, Code::NoInvite);
    assert!(!w.file("invite.json").exists());
    devices::set_right(&w.ctx, deck.id.as_str(), DeviceRight::Play).unwrap();

    // The link invite of a revoked device is spent at its redeem.
    let inv = invite::create(&w.ctx, Some(&deck.id), Grant::of(DeviceRight::Play)).unwrap();
    devices::revoke(&w.ctx, &deck.id).unwrap();
    let e = invite::redeem(&w.ctx, inv.code.as_str(), "tablet").unwrap_err();
    assert_eq!(e.code, Code::NoInvite);
    assert!(!w.file("invite.json").exists());
    assert!(devices::list(&w.ctx).unwrap().is_empty());
    let e = invite::create(&w.ctx, Some(&deck.id), Grant::of(DeviceRight::Play)).unwrap_err();
    assert_eq!(e.code, Code::BadDevice);

    // A store of one device with one token loads and takes a link.
    let token = "ab".repeat(32);
    w.put(
        "devices.json",
        &format!(
            "{{\"schema\":1,\"devices\":[{{\"id\":\"0a1b2c3d\",\"name\":\"tablet\",\
             \"created\":{T0},\"hashes\":[\"{}\"],\"right\":\"play\"}}]}}",
            sha256_hex(&token)
        ),
    );
    let id = DeviceId::parse("0a1b2c3d").unwrap();
    assert_eq!(devices::verify(&w.ctx, &token).unwrap().unwrap().id, id);
    let inv = invite::create(&w.ctx, Some(&id), Grant::of(DeviceRight::Play)).unwrap();
    let linked = ops::pair(&w.ctx, inv.code.as_str(), "steamdeck").unwrap();
    assert_eq!(
        devices::verify(&w.ctx, linked.as_str())
            .unwrap()
            .unwrap()
            .id,
        id
    );
    assert_eq!(devices::verify(&w.ctx, &token).unwrap().unwrap().id, id);
}

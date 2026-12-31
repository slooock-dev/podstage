//! Pairing a Moonlight by its PIN through the head, and what it refuses.
//! The head is the testkit's fake on a real socket, podman the fake table.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use podstage_core::auth::devices::{self, Device};
use podstage_core::auth::rights::Sandboxes;
use podstage_core::error::Result;
use podstage_core::ops::devices::{pair_moonlight, pending};
use podstage_core::run::{Caller, Ctx};
use podstage_core::session::{apps, headlink};
use podstage_proto::Code;
use podstage_proto::api::DeviceKind;
use podstage_proto::host::{CONTRACT, HeadDevice, HostCode, Pending, PermittedApps};
use podstage_testkit::fake_head::{FakeHead, Options, Pair, waiting};
use podstage_testkit::{covers, session_scene as scene};

use self::scene::*;

use crate::headlink::support::*;

/// A scene with a proven head that pairs certificate A for `name`.
fn paired_head(base: u16, name: &str) -> (Scene, FakeHead) {
    let s = scene(base);
    proven(&s);
    head_runs(&s);
    let head = FakeHead::start(Options::new(&s.ctx.paths.head_socket(), CONTRACT));
    head.pair_with(Pair::Done {
        cert: CERT_A.to_owned(),
        sha: SHA_A.to_owned(),
        name: name.to_owned(),
    });
    head.pending_with(tablet_waits());
    (s, head)
}

/// The one request [`paired_head`] has waiting.
const REQUEST: &str = "r1";

fn tablet_waits() -> Vec<Pending> {
    vec![waiting(REQUEST, "tablet", "192.168.1.50")]
}

fn pair(ctx: &Ctx, pin: &str) -> Result<Device> {
    pair_moonlight(ctx, Caller::Local, REQUEST, pin, None)
}

fn refused(ctx: &Ctx, pin: &str) -> Code {
    pair(ctx, pin).unwrap_err().code
}

#[test]
fn test_pair_stores_cert_and_all_and_pushes() {
    covers!("F-BKD-04", "F-DEV-10");
    let (s, head) = paired_head(38000, "steamdeck");
    let device = pair(&s.ctx, "0042").unwrap();
    assert_eq!(device.name, "steamdeck");
    assert_eq!(device.kind, DeviceKind::Moonlight);
    assert_eq!(device.sandboxes, Sandboxes::All);
    assert_eq!(
        devices::by_cert(&s.ctx, SHA_A).unwrap(),
        Some(device.clone())
    );
    // The list follows the PIN on the same connection.
    assert_eq!(head.requests(), ["hello", "pair.pin", "devices.set"]);
    let sent = head.devices_sets().pop().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0].id, sent[0].cert_sha256.as_str()),
        (&device.id, SHA_A)
    );
    // A signed-in device with every sandbox pairs as the host does.
    let other = {
        head.pending_with(tablet_waits());
        pair_moonlight(
            &s.ctx,
            Caller::Device(device.id.clone()),
            REQUEST,
            "0042",
            None,
        )
        .unwrap()
    };
    assert_eq!(other.id, device.id);
}

#[test]
fn test_wrong_pin_adds_nothing() {
    covers!("F-BKD-04");
    let (s, head) = paired_head(38100, "steamdeck");
    head.pair_with(Pair::Fails(HostCode::PairFailed));
    assert_eq!(refused(&s.ctx, "1234"), Code::PairFailed);
    assert_eq!(devices::list(&s.ctx).unwrap(), []);
    assert!(head.devices_sets().is_empty());
    // A certificate that does not read pairs nothing either.
    head.pair_with(Pair::Done {
        cert: "no certificate".to_owned(),
        sha: SHA_A.to_owned(),
        name: "steamdeck".to_owned(),
    });
    head.pending_with(tablet_waits());
    assert_eq!(refused(&s.ctx, "1234"), Code::PairFailed);
    assert_eq!(devices::list(&s.ctx).unwrap(), []);
}

#[test]
fn test_no_pending_answers_no_pending() {
    covers!("F-BKD-04");
    // Nothing waits, also what the head answers for an expired request.
    let (s, head) = paired_head(38200, "steamdeck");
    head.pair_with(Pair::Fails(HostCode::NoPending));
    assert_eq!(refused(&s.ctx, "1234"), Code::NoPending);
    assert_eq!(devices::list(&s.ctx).unwrap(), []);
    assert!(head.devices_sets().is_empty());
}

#[test]
fn test_a_second_pin_during_a_handshake_pairs_nothing() {
    covers!("F-BKD-04", "F-HST-03");
    let (s, head) = paired_head(38300, "steamdeck");
    head.hold_pairing();
    let ctx = Arc::new(s.ctx.clone());
    let first = {
        let ctx = ctx.clone();
        thread::spawn(move || pair(&ctx, "1111"))
    };
    assert!(head.wait_handshake(Duration::from_secs(10)));
    assert_eq!(refused(&ctx, "2222"), Code::NoPending);
    assert_eq!(devices::list(&ctx).unwrap(), []);
    head.release_pairing();
    first.join().unwrap().unwrap();
    assert_eq!(devices::list(&ctx).unwrap().len(), 1);
}

#[test]
fn test_head_down_answers_host_offline() {
    covers!("F-BKD-04");
    let s = scene(38400);
    proven(&s);
    assert_eq!(refused(&s.ctx, "1234"), Code::HostOffline);
    assert_eq!(
        pending(&s.ctx, Caller::Local).unwrap_err().code,
        Code::HostOffline
    );
    // A listener that is not proven gets no PIN.
    let head = FakeHead::start(Options::new(&s.ctx.paths.head_socket(), CONTRACT));
    assert_eq!(refused(&s.ctx, "1234"), Code::HostOffline);
    assert_eq!(head.requests(), ["hello"]);
    // A head of another contract major.
    drop(head);
    head_runs(&s);
    let _old = FakeHead::start(Options::new(&s.ctx.paths.head_socket(), CONTRACT + 1));
    assert_eq!(refused(&s.ctx, "1234"), Code::ImageMissing);
    assert_eq!(devices::list(&s.ctx).unwrap(), []);
}

#[test]
fn test_pin_must_be_four_digits() {
    covers!("F-BKD-04");
    let (s, head) = paired_head(38500, "steamdeck");
    for pin in [
        "", "123", "12345", "12a4", " 1234", "1234\n", "١٢٣٤", "-123",
    ] {
        let e = pair(&s.ctx, pin).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{pin:?}");
    }
    assert!(head.requests().is_empty());
}

#[test]
fn test_pairing_twice_is_one_device() {
    covers!("F-BKD-04", "F-DEV-10");
    let (s, head) = paired_head(38600, "steamdeck");
    let first = pair(&s.ctx, "1234").unwrap();
    devices::set_sandboxes(&s.ctx, "steamdeck", Sandboxes::Only(Vec::new())).unwrap();
    head.pending_with(tablet_waits());
    let again = pair(&s.ctx, "5678").unwrap();
    // Pairing again never widens what the device may open.
    assert_eq!(again.id, first.id);
    assert_eq!(again.sandboxes, Sandboxes::Only(Vec::new()));
    assert_eq!(devices::list(&s.ctx).unwrap().len(), 1);
    assert_eq!(head.devices_sets().len(), 2);
}

#[test]
fn test_client_name_is_made_a_device_name() {
    covers!("F-BKD-04");
    let (s, head) = paired_head(38700, "");
    assert_eq!(pair(&s.ctx, "1234").unwrap().name, "Moonlight");
    head.pair_with(Pair::Done {
        cert: CERT_B.to_owned(),
        sha: SHA_B.to_owned(),
        name: format!("tab\u{202e}let {}", "x".repeat(80)),
    });
    head.pending_with(tablet_waits());
    let name = pair(&s.ctx, "1234").unwrap().name;
    assert!(name.starts_with("tablet x"), "{name}");
    assert_eq!(name.chars().count(), 40);
}

/// Stores Moonlight devices until the list has no room for a certificate
/// of `size` base64 characters more.
fn fill(ctx: &Ctx, size: usize) {
    let mut n = 0;
    loop {
        let device = devices::add_moonlight(ctx, "tablet", &cert_of(n, size)).unwrap();
        if !headlink::devices_fit(&served(ctx)) {
            devices::revoke(ctx, &device.id).unwrap();
            return;
        }
        n += 1;
        assert!(n < 200, "no limit");
    }
}

fn served(ctx: &Ctx) -> Vec<HeadDevice> {
    podstage_core::ops::host::payload(ctx).unwrap().0
}

/// A PEM block of `size` characters of base64, another for each `n`.
fn cert_of(n: u32, size: usize) -> String {
    let lead: String = format!("{n:08}")
        .chars()
        .map(|c| char::from(b'A' + (c as u8 - b'0')))
        .collect();
    format!(
        "-----BEGIN CERTIFICATE-----\n{lead}{}\n-----END CERTIFICATE-----\n",
        "A".repeat(size - lead.len())
    )
}

#[test]
fn test_a_full_list_refuses_before_the_pin_goes_out() {
    covers!("F-DEV-10");
    let (s, head) = paired_head(38800, "steamdeck");
    fill(&s.ctx, 12 * 1024);
    fill(&s.ctx, 1024);
    let before = devices::list(&s.ctx).unwrap();
    assert_eq!(refused(&s.ctx, "1234"), Code::TooMany);
    // No PIN reached the head: Moonlight never ends as paired.
    assert!(head.requests().is_empty(), "{:?}", head.requests());
    assert_eq!(devices::list(&s.ctx).unwrap(), before);
}

#[test]
fn test_a_certificate_past_the_limit_is_not_stored() {
    covers!("F-DEV-10");
    let (s, head) = paired_head(38850, "steamdeck");
    fill(&s.ctx, 4 * 1024);
    let last = devices::list(&s.ctx).unwrap().pop().unwrap();
    devices::revoke(&s.ctx, &last.id).unwrap();
    let before = devices::list(&s.ctx).unwrap();
    // Room for the reserve, none for this certificate.
    head.pair_with(Pair::Done {
        cert: cert_of(999, 12 * 1024),
        sha: SHA_A.to_owned(),
        name: "tablet".to_owned(),
    });
    assert_eq!(refused(&s.ctx, "1234"), Code::TooMany);
    assert_eq!(head.requests(), ["hello", "pair.pin"]);
    assert_eq!(devices::list(&s.ctx).unwrap(), before);
}

#[test]
fn test_a_device_pairs_no_more_than_it_opens() {
    covers!("F-DEV-10", "F-DEV-03");
    let (s, head) = paired_head(38950, "steamdeck");
    s.w.config(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 52400\n",
    );
    let caller = devices::add_moonlight(&s.ctx, "tablet", CERT_B).unwrap();
    let only = Sandboxes::Only(vec![sid("stream-b")]);
    devices::set_sandboxes(&s.ctx, "tablet", only.clone()).unwrap();
    let device = pair_moonlight(
        &s.ctx,
        Caller::Device(caller.id.clone()),
        REQUEST,
        "1234",
        None,
    )
    .unwrap();
    assert_eq!(device.sandboxes, only);
    // The certificate names the device that paired it.
    assert_eq!(
        devices::paired_by(&s.ctx, SHA_A).unwrap(),
        Some(caller.id.clone())
    );
    let sent = head.devices_sets().pop().unwrap();
    let new = sent.iter().find(|d| d.id == device.id).unwrap();
    assert_eq!(
        new.apps,
        PermittedApps::Only(vec![apps::app_id(&sid("stream-b"))])
    );
    // The local caller pairs with the default, as the host's owner.
    devices::revoke(&s.ctx, &device.id).unwrap();
    head.pending_with(tablet_waits());
    assert_eq!(pair(&s.ctx, "1234").unwrap().sandboxes, Sandboxes::All);
    assert_eq!(devices::paired_by(&s.ctx, SHA_A).unwrap(), None);
    assert_eq!(devices::paired_by(&s.ctx, SHA_B).unwrap(), None);
    assert_eq!(devices::paired_by(&s.ctx, "not a hash").unwrap(), None);
}

#[test]
fn test_a_pairing_opens_the_sandboxes_it_names() {
    covers!("F-DEV-10", "F-DEV-18");
    let (s, head) = paired_head(38970, "steamdeck");
    s.w.config(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 52400\n",
    );
    let named = |name: &str| Some(Sandboxes::Only(vec![sid(name)]));
    let go = |to| pair_moonlight(&s.ctx, Caller::Local, REQUEST, "1234", to);
    // No sandbox of that name: the PIN goes nowhere.
    let e = go(named("stream-c")).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert!(e.extra.contains_key("fields"), "{e:?}");
    assert!(head.requests().is_empty(), "{:?}", head.requests());
    let device = go(named("stream-b")).unwrap();
    assert_eq!(Some(device.sandboxes), named("stream-b"));
    let sent = head.devices_sets().pop().unwrap();
    assert_eq!(
        sent[0].apps,
        PermittedApps::Only(vec![apps::app_id(&sid("stream-b"))])
    );
    // Paired again, the certificate keeps its device and its sandboxes.
    head.pending_with(tablet_waits());
    let again = go(named("stream-a")).unwrap();
    assert_eq!(again.id, device.id);
    assert_eq!(Some(again.sandboxes), named("stream-b"));
}

#[test]
fn test_removed_moonlight_device_leaves_the_pushed_list() {
    covers!("F-BKD-04", "F-DEV-09");
    let (s, head) = paired_head(38900, "steamdeck");
    let device = pair(&s.ctx, "1234").unwrap();
    devices::revoke(&s.ctx, &device.id).unwrap();
    assert!(
        podstage_core::ops::host::payload(&s.ctx)
            .unwrap()
            .0
            .is_empty()
    );
    head.pair_with(Pair::Done {
        cert: CERT_B.to_owned(),
        sha: SHA_B.to_owned(),
        name: "tablet".to_owned(),
    });
    head.pending_with(tablet_waits());
    pair(&s.ctx, "1234").unwrap();
    let sent = head.devices_sets().pop().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].cert_sha256, SHA_B);
}

#[test]
fn test_pending_lists_what_waits() {
    covers!("F-BKD-04");
    let (s, head) = paired_head(39000, "steamdeck");
    head.pending_with(Vec::new());
    assert!(pending(&s.ctx, Caller::Local).unwrap().pending.is_empty());
    // The client chooses the name; an IPv4-mapped address is shown as IPv4.
    head.pending_with(vec![
        waiting("r1", "tab\u{202e}let\u{1b}[2J", "::ffff:192.168.1.50"),
        waiting("r2", "", "fd00::50"),
    ]);
    let list = pending(&s.ctx, Caller::Local).unwrap().pending;
    let shown: Vec<_> = list
        .iter()
        .map(|p| {
            (
                p.request.as_str(),
                p.name.as_str(),
                p.address.as_str(),
                p.since,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("r1", "tablet[2J", "192.168.1.50", 1_797_490_000),
            ("r2", "", "fd00::50", 1_797_490_000),
        ]
    );
}

#[test]
fn test_the_pin_goes_to_the_named_request_alone() {
    covers!("F-BKD-04", "F-HST-03");
    let (s, head) = paired_head(39100, "steamdeck");
    head.pending_with(vec![
        waiting("r1", "tablet", "192.168.1.50"),
        waiting("r2", "tablet", "192.0.2.66"),
    ]);
    pair_moonlight(&s.ctx, Caller::Local, "r2", "1234", None).unwrap();
    assert_eq!(head.pins(), [("r2".to_owned(), "1234".to_owned())]);
    // The other one still waits.
    let list = pending(&s.ctx, Caller::Local).unwrap().pending;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].request, "r1");
}

#[test]
fn test_a_request_that_is_gone_pairs_nothing() {
    covers!("F-BKD-04", "F-HST-03");
    // Another one waits: the PIN never falls back to it.
    let (s, head) = paired_head(39200, "steamdeck");
    let gone = pair_moonlight(&s.ctx, Caller::Local, "r0", "1234", None).unwrap_err();
    assert_eq!(gone.code, Code::NoPending);
    assert!(devices::list(&s.ctx).unwrap().is_empty());
    assert_eq!(pending(&s.ctx, Caller::Local).unwrap().pending.len(), 1);
    // A finished request is gone too.
    pair(&s.ctx, "1234").unwrap();
    assert_eq!(refused(&s.ctx, "1234"), Code::NoPending);
    assert_eq!(head.devices_sets().len(), 1);
}

#[test]
fn test_a_request_id_is_checked_before_the_pin_goes_out() {
    covers!("F-BKD-04");
    let (s, head) = paired_head(39300, "steamdeck");
    for request in ["", &"r".repeat(65)] {
        let e = pair_moonlight(&s.ctx, Caller::Local, request, "1234", None).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{request:?}");
    }
    assert!(head.requests().is_empty());
}

#[test]
fn test_a_head_of_the_contract_before_gets_no_pin() {
    covers!("F-BKD-04", "R-HST-01");
    let s = scene(39400);
    proven(&s);
    head_runs(&s);
    let old = FakeHead::start(Options::new(&s.ctx.paths.head_socket(), CONTRACT - 1));
    assert_eq!(refused(&s.ctx, "1234"), Code::ImageMissing);
    assert_eq!(
        pending(&s.ctx, Caller::Local).unwrap_err().code,
        Code::ImageMissing
    );
    assert_eq!(old.requests(), ["hello", "hello"]);
}

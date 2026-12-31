//! The device register of 0.11 and the rights it carries: Moonlight
//! devices keyed by their certificate, which sandboxes a caller may open,
//! the lists following a sandbox rename or delete, `last_seen`, a 0.10.5
//! register, and the host paths a device reads but never changes. podman
//! never runs: a scripted runner answers where a sandbox op asks.

#[path = "auth_rights/ended.rs"]
mod ended;
#[path = "auth_rights/grant.rs"]
mod grant;
#[path = "auth_rights/lists.rs"]
mod lists;
#[path = "auth_rights/right.rs"]
mod right;

use std::fs;
use std::time::Duration;

use podstage_core::auth::devices::{self, Change, Device};
use podstage_core::auth::invite;
use podstage_core::auth::rights::{self, Grant, Sandboxes};
use podstage_core::error::Error;
use podstage_core::locks;
use podstage_core::ops::devices as device_ops;
use podstage_core::ops::sandboxes as sandbox_ops;
use podstage_core::ops::settings::{self, SettingsPatch};
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::{DeviceKind, DeviceRight, HomeRootMove, SandboxNew, SandboxPatch};
use podstage_proto::{Code, DeviceId, Sid};
use podstage_testkit::{Lines, covers, fake_run, sid};
use serde_json::json;

use crate::auth_support::{T0, World as AuthWorld, sha256_hex};
use crate::fixtures;
use crate::sandbox_world;
use crate::sandbox_world::world;

/// Two certificates: PEM text and the SHA-256 of its DER bytes, the
/// fingerprint the head keys a client by.
const CERT_A: &str = "-----BEGIN CERTIFICATE-----\n\
                      cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBhIAAB/v8=\n\
                      -----END CERTIFICATE-----\n";
const SHA_A: &str = "5d820f7ceaf51724ebf17d8812173a4187bfbb514d76b9c909042e5a3152864f";
const CERT_B: &str = "-----BEGIN CERTIFICATE-----\n\
                      cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBiIBAgMA==\n\
                      -----END CERTIFICATE-----\n";
const SHA_B: &str = "a7cc6292167fd5c4bf88131f7011266f2fa7fbb8294de8796fc35d1c2168af92";

fn only(names: &[&str]) -> Sandboxes {
    Sandboxes::Only(names.iter().map(|n| sid(n)).collect())
}

fn as_device(d: &Device) -> Caller {
    Caller::Device(d.id.clone())
}

/// Writes a config of the sandboxes `names`.
fn sandboxes(ctx: &Ctx, names: &[&str]) {
    let mut text = String::from("schema = 1\n");
    for (i, name) in names.iter().enumerate() {
        let base = 47989 + 300 * i;
        text.push_str(&format!(
            "[[sandbox]]\nname = {name:?}\nport_base = {base}\n"
        ));
    }
    fs::create_dir_all(&ctx.paths.config_dir).unwrap();
    fs::write(ctx.paths.config_file(), text).unwrap();
}

/// A web device named `name`, signed in through an invite.
fn sign_in(ctx: &Ctx, name: &str) -> (Device, String) {
    let inv = invite::create(ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let token = invite::redeem(ctx, inv.code.as_str(), name)
        .unwrap()
        .into_string();
    (devices::verify(ctx, &token).unwrap().unwrap(), token)
}

fn rights_of(ctx: &Ctx, d: &Device) -> Sandboxes {
    devices::find(ctx, &d.id).unwrap().unwrap().sandboxes
}

#[test]
fn test_may_open() {
    covers!("F-DEV-03");
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a", "stream-b", "stream-c"]);
    let (all, _) = w.sign_in("steamdeck");
    let (listed, _) = w.sign_in("tablet");
    assert_eq!(
        all.sandboxes,
        Sandboxes::All,
        "a new device opens every sandbox"
    );
    devices::set_sandboxes(&w.ctx, listed.id.as_str(), only(&["stream-a", "stream-c"])).unwrap();
    let unknown = podstage_testkit::device();
    let open = |caller: &Caller, name: &str| rights::may_open(&w.ctx, caller, &sid(name)).unwrap();
    for name in ["stream-a", "stream-b", "stream-c", "not-configured"] {
        assert!(open(&Caller::Local, name), "local: {name}");
        assert!(open(&as_device(&all), name), "all: {name}");
        assert!(!open(&unknown, name), "unknown device: {name}");
    }
    // The runtime session is no sandbox to play in.
    let runtime = |caller: &Caller| rights::may_open(&w.ctx, caller, &Sid::RUNTIME).unwrap();
    let (manages, _) = w.sign_in("laptop");
    devices::set_right(&w.ctx, "laptop", DeviceRight::Manage).unwrap();
    assert!(runtime(&Caller::Local));
    assert!(runtime(&as_device(&manages)));
    assert!(!runtime(&as_device(&all)), "a device that only plays");
    assert!(open(&as_device(&listed), "stream-a"));
    assert!(open(&as_device(&listed), "stream-c"));
    assert!(!open(&as_device(&listed), "stream-b"), "not listed");
    assert!(
        !runtime(&as_device(&listed)),
        "a list never opens the runtime session"
    );
    let e = rights::require(&w.ctx, &as_device(&listed), &sid("stream-b")).unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    assert!(e.extra.is_empty(), "no extra: {e:?}");

    // A register that cannot be read is its error, never all or none.
    w.put("devices.json", "{");
    let e = rights::may_open(&w.ctx, &as_device(&all), &sid("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid);
    assert!(
        open(&Caller::Local, "stream-a"),
        "the local caller reads no register"
    );
}

#[test]
fn test_set_sandboxes_names_configured_sandboxes_only() {
    covers!("F-DEV-03");
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a", "stream-b"]);
    let (deck, _) = w.sign_in("steamdeck");
    let before = w.raw("devices.json");
    // A name that is no sandbox could open one created later under it.
    let e = devices::set_sandboxes(&w.ctx, deck.id.as_str(), only(&["stream-a", "stream-c"]))
        .unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert!(e.detail.contains("stream-c"), "{e}");
    assert_eq!(w.raw("devices.json"), before);
    // Repeats drop; an empty list opens none; by name as by id.
    let set = devices::set_sandboxes(&w.ctx, "steamdeck", only(&["stream-b", "stream-b"])).unwrap();
    assert_eq!(set.sandboxes, only(&["stream-b"]));
    let set = devices::set_sandboxes(&w.ctx, deck.id.as_str(), only(&[])).unwrap();
    assert_eq!(set.sandboxes, only(&[]));
    assert!(!rights::may_open(&w.ctx, &as_device(&deck), &sid("stream-b")).unwrap());
    let set = devices::set_sandboxes(&w.ctx, deck.id.as_str(), Sandboxes::All).unwrap();
    assert_eq!(set.sandboxes, Sandboxes::All);
    // A key that names no device, a path among them, is not found.
    for key in ["../steamdeck", "ffffffff", "", "stream-a/../x"] {
        let e = devices::set_sandboxes(&w.ctx, key, Sandboxes::All).unwrap_err();
        assert_eq!(e.code, Code::NotFound, "{key:?}");
    }
    // Name and rights in one write; a refused name writes neither.
    let id = deck.id.as_str();
    let e = device_ops::patch(
        &w.ctx,
        Caller::Local,
        id,
        Change {
            name: Some("a\u{0}b"),
            sandboxes: Some(only(&[])),
            ..Change::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.code, Code::BadDevice);
    assert_eq!(rights_of(&w.ctx, &deck), Sandboxes::All);
    let e = device_ops::patch(
        &w.ctx,
        Caller::Local,
        "../x",
        Change {
            sandboxes: Some(only(&[])),
            ..Change::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    let done = device_ops::patch(
        &w.ctx,
        Caller::Local,
        id,
        Change {
            name: Some("tablet"),
            sandboxes: Some(only(&["stream-a"])),
            ..Change::default()
        },
    )
    .unwrap();
    assert_eq!(
        (done.name.as_str(), done.sandboxes),
        ("tablet", only(&["stream-a"]))
    );
}

#[test]
fn test_a_device_edits_its_own_rights() {
    covers!("F-DEV-03");
    // A managing device changes the sandboxes of every device, its own
    // included; the service lets no other get here.
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a", "stream-b"]);
    let (deck, _) = w.sign_in("steamdeck");
    let (tablet, _) = w.sign_in("tablet");
    devices::set_sandboxes(&w.ctx, deck.id.as_str(), only(&["stream-a"])).unwrap();
    let me = as_device(&deck);
    assert!(!rights::may_open(&w.ctx, &me, &sid("stream-b")).unwrap());
    device_ops::patch(
        &w.ctx,
        me.clone(),
        deck.id.as_str(),
        Change {
            sandboxes: Some(Sandboxes::All),
            ..Change::default()
        },
    )
    .unwrap();
    assert!(rights::may_open(&w.ctx, &me, &sid("stream-b")).unwrap());
    device_ops::patch(
        &w.ctx,
        me,
        tablet.id.as_str(),
        Change {
            sandboxes: Some(only(&[])),
            ..Change::default()
        },
    )
    .unwrap();
    assert_eq!(rights_of(&w.ctx, &tablet), only(&[]));
}

#[test]
fn test_moonlight_device_keeps_cert_and_kind() {
    covers!("F-DEV-02", "F-DEV-01");
    let w = AuthWorld::new();
    let (web, _) = w.sign_in("tablet");
    let deck = devices::add_moonlight(&w.ctx, "steamdeck", CERT_A).unwrap();
    assert_eq!(
        (deck.kind, deck.created, deck.last_seen, &deck.sandboxes),
        (DeviceKind::Moonlight, T0, None, &Sandboxes::All)
    );
    assert_eq!(web.kind, DeviceKind::Web);
    assert_eq!(devices::list(&w.ctx).unwrap(), [web.clone(), deck.clone()]);
    let stored = w.json("devices.json");
    let record = &stored["devices"][1];
    assert_eq!(record["kind"], "moonlight");
    assert_eq!(record["cert"], CERT_A);
    assert_eq!(record["cert_sha256"], SHA_A);
    assert_eq!(record["hashes"], json!([]));
    assert_eq!(record["sandboxes"], "all");
    // The head's list: certificate and fingerprint, web devices left out.
    assert_eq!(
        devices::moonlight(&w.ctx).unwrap(),
        [(deck.clone(), CERT_A.to_owned(), SHA_A.to_owned())]
    );
    for key in [SHA_A.to_owned(), SHA_A.to_uppercase()] {
        assert_eq!(devices::by_cert(&w.ctx, &key).unwrap(), Some(deck.clone()));
    }
    for key in [SHA_B, "", "not hex", &SHA_A[..63]] {
        assert_eq!(devices::by_cert(&w.ctx, key).unwrap(), None, "{key:?}");
    }
    // Rights and name change as for a web device; the certificate stays.
    devices::rename(&w.ctx, &deck.id, "steamdeck 2").unwrap();
    assert_eq!(w.json("devices.json")["devices"][1]["cert"], CERT_A);

    // A name is display text: a slash stays text, NUL, a format character
    // and 41 characters are refused, the register unchanged.
    let before = w.raw("devices.json");
    for bad in ["a\u{0}b", "a\u{202e}b", &"x".repeat(41), " "] {
        let e = devices::add_moonlight(&w.ctx, bad, CERT_B).unwrap_err();
        assert_eq!(e.code, Code::BadDevice, "{bad:?}");
    }
    for bad in [
        "",
        "no pem",
        "-----BEGIN CERTIFICATE-----\n#%\n-----END CERTIFICATE-----\n",
    ] {
        let e = devices::add_moonlight(&w.ctx, "tablet", bad).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{bad:?}");
    }
    assert_eq!(w.raw("devices.json"), before);
    let slash = devices::add_moonlight(&w.ctx, "../etc/passwd", CERT_B).unwrap();
    assert_eq!(slash.name, "../etc/passwd");
    assert!(
        fs::read_dir(w.web()).unwrap().count() <= 3,
        "a name makes no file"
    );
}

#[test]
fn test_same_cert_is_one_device() {
    covers!("F-DEV-02");
    let w = AuthWorld::new();
    let first = devices::add_moonlight(&w.ctx, "steamdeck", CERT_A).unwrap();
    let before = w.raw("devices.json");
    // The same DER bytes in other line breaks and another name.
    let rewrapped = "junk before\n-----BEGIN CERTIFICATE-----\r\ncG9kc3RhZ2UgdGVzdCBj\r\n\
                     ZXJ0aWZpY2F0ZSBhIAAB/v8=\r\n-----END CERTIFICATE-----\r\n";
    let again = devices::add_moonlight(&w.ctx, "tablet", rewrapped).unwrap();
    assert_eq!(again, first);
    assert_eq!(
        w.raw("devices.json"),
        before,
        "pairing again writes nothing"
    );
    let other = devices::add_moonlight(&w.ctx, "steamdeck", CERT_B).unwrap();
    assert_ne!(other.id, first.id);
    assert_eq!(other.name, "steamdeck 2");
    // A register holding one certificate twice is no register.
    let mut store = w.json("devices.json");
    store["devices"][1]["cert_sha256"] = json!(SHA_A);
    w.put("devices.json", &store.to_string());
    assert_eq!(devices::list(&w.ctx).unwrap_err().code, Code::StoreInvalid);
}

#[test]
fn test_revoke_drops_token_and_cert() {
    covers!("F-DEV-09", "F-DEV-03");
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a"]);
    let (web, token) = w.sign_in("tablet");
    let deck = devices::add_moonlight(&w.ctx, "steamdeck", CERT_A).unwrap();
    devices::revoke(&w.ctx, &deck.id).unwrap();
    assert_eq!(devices::by_cert(&w.ctx, SHA_A).unwrap(), None);
    let raw = w.raw("devices.json");
    assert!(
        !raw.contains("cG9kc3RhZ2Ug") && !raw.contains(SHA_A),
        "{raw}"
    );
    assert!(devices::moonlight(&w.ctx).unwrap().is_empty());
    // A stolen token of a revoked device names no device and opens
    // nothing, even under an id that once held every sandbox.
    devices::revoke_by_id_or_name(&w.ctx, "tablet").unwrap();
    assert_eq!(devices::verify(&w.ctx, &token).unwrap(), None);
    assert!(!w.raw("devices.json").contains(&sha256_hex(&token)));
    assert!(!rights::may_open(&w.ctx, &as_device(&web), &sid("stream-a")).unwrap());
    // Paired again, the certificate is a new device.
    let back = devices::add_moonlight(&w.ctx, "steamdeck", CERT_A).unwrap();
    assert_ne!(back.id, deck.id);
}

#[test]
fn test_register_of_0105_reads_as_web_and_all() {
    covers!("F-DEV-01");
    let w = AuthWorld::new();
    sandboxes(&w.ctx, &["stream-a"]);
    let token = "t".repeat(43);
    let old = json!({
        "schema": 1,
        "devices": [{
            "id": "0a1b2c3d",
            "name": "steamdeck",
            "created": T0 - 100,
            "hashes": [sha256_hex(&token)],
        }],
    });
    w.put("devices.json", &old.to_string());
    let found = devices::verify(&w.ctx, &token).unwrap().unwrap();
    assert_eq!(
        (found.kind, found.last_seen, &found.sandboxes),
        (DeviceKind::Web, None, &Sandboxes::All)
    );
    assert!(rights::may_open(&w.ctx, &as_device(&found), &sid("stream-a")).unwrap());
    // The first write keeps the token and spells the defaults out.
    devices::rename(&w.ctx, &found.id, "tablet").unwrap();
    let stored = w.json("devices.json");
    let record = &stored["devices"][0];
    assert_eq!(record["hashes"], json!([sha256_hex(&token)]));
    assert_eq!(
        (&record["kind"], &record["sandboxes"]),
        (&json!("web"), &json!("all"))
    );
    assert!(record.get("cert").is_none() && record.get("last_seen").is_none());
    // A web record that holds a certificate is no register.
    let mut bad = old.clone();
    bad["devices"][0]["cert"] = json!(CERT_A);
    w.put("devices.json", &bad.to_string());
    assert_eq!(devices::list(&w.ctx).unwrap_err().code, Code::StoreInvalid);
    bad["devices"][0]["sandboxes"] = json!("some");
    w.put("devices.json", &bad.to_string());
    assert_eq!(devices::list(&w.ctx).unwrap_err().code, Code::StoreInvalid);
}

#[test]
fn test_touch_writes_at_most_once_a_minute() {
    covers!("F-DEV-08");
    let w = AuthWorld::new();
    let (deck, _) = w.sign_in("steamdeck");
    let seen = || devices::find(&w.ctx, &deck.id).unwrap().unwrap().last_seen;
    devices::touch(&w.ctx, &deck.id).unwrap();
    assert_eq!(seen(), Some(T0));
    let written = w.raw("devices.json");
    w.advance(59);
    devices::touch(&w.ctx, &deck.id).unwrap();
    assert_eq!(
        w.raw("devices.json"),
        written,
        "within the minute nothing is written"
    );
    w.advance(1);
    devices::touch(&w.ctx, &deck.id).unwrap();
    assert_eq!(seen(), Some(T0 + 60));
    // A clock set back writes at once.
    w.clock.set_wall(T0 - 3600);
    devices::touch(&w.ctx, &deck.id).unwrap();
    assert_eq!(seen(), Some(T0 - 3600));
    // An unknown id writes nothing, and nor does a call while another
    // writer holds the store lock: it never waits for it.
    let written = w.raw("devices.json");
    devices::touch(&w.ctx, &DeviceId::parse("0a1b2c3d").unwrap()).unwrap();
    assert_eq!(w.raw("devices.json"), written);
    w.advance(120);
    let held = locks::file_lock(&w.file("auth.lock"), Duration::ZERO).unwrap();
    let started = std::time::Instant::now();
    devices::touch(&w.ctx, &deck.id).unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(w.raw("devices.json"), written);
    drop(held);
    devices::touch(&w.ctx, &deck.id).unwrap();
    assert_eq!(seen(), Some(T0 - 3600 + 120));
}

fn local_only(e: Error) {
    assert_eq!(e.code, Code::LocalOnly, "{e}");
}

#[test]
fn test_device_cannot_change_host_path_settings() {
    covers!("F-DEV-07");
    let w = world();
    w.config(
        "[app]\ngame_dirs = [\"/srv/games\"]\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nextra_mounts = [\"/srv/games\"]\n",
    );
    let ctx = &w.ctx;
    let (deck, _) = sign_in(ctx, "steamdeck");
    let me = || as_device(&deck);
    let before = w.file_text();

    // Settings: the game folders, whole or one at a time; the other
    // fields of a refused patch go nowhere either.
    let mut patch = SettingsPatch::default();
    patch.app.game_dirs = Some(vec!["~".to_owned()]);
    patch.host.max_sessions = Some(3);
    local_only(settings::patch(ctx, me(), patch).unwrap_err());
    let mut same = SettingsPatch::default();
    same.app.game_dirs = Some(vec!["/srv/games".to_owned()]);
    local_only(settings::patch(ctx, me(), same).unwrap_err());
    local_only(settings::add_game_dir(ctx, me(), "~/").unwrap_err());
    local_only(settings::add_game_dir(ctx, me(), "relative").unwrap_err());
    local_only(settings::remove_game_dir(ctx, me(), "/srv/games").unwrap_err());

    // The sandbox root, its check and its move.
    let root = HomeRootMove {
        path: "~/elsewhere".into(),
    };
    local_only(sandbox_ops::check_move_root(ctx, me(), &root).unwrap_err());
    local_only(sandbox_ops::move_root(ctx, me(), root, &Lines::default()).unwrap_err());

    // A sandbox's extra_mounts: any value in a patch, an entry in a new
    // sandbox; the rest of the patch goes nowhere either.
    for mounts in [vec!["/".to_owned()], vec!["~:rw".to_owned()], Vec::new()] {
        let p = SandboxPatch {
            extra_mounts: Some(mounts),
            fec_percent: Some(5),
            ..SandboxPatch::default()
        };
        local_only(sandbox_ops::patch(ctx, me(), &sid("stream-a"), p).unwrap_err());
    }
    let new = json!({"name": "stream-b", "extra_mounts": ["~:rw"]});
    let new: SandboxNew = serde_json::from_value(new).unwrap();
    local_only(sandbox_ops::add(ctx, me(), new).unwrap_err());

    // library_rw mounts the host libraries plain rw in place of overlay
    // lowerdirs: any value in a patch, true in a new sandbox.
    for rw in [true, false] {
        let p = SandboxPatch {
            library_rw: Some(rw),
            fec_percent: Some(5),
            ..SandboxPatch::default()
        };
        local_only(sandbox_ops::patch(ctx, me(), &sid("stream-a"), p).unwrap_err());
    }
    let new = json!({"name": "stream-b", "library_rw": true});
    let new: SandboxNew = serde_json::from_value(new).unwrap();
    local_only(sandbox_ops::add(ctx, me(), new).unwrap_err());

    assert_eq!(w.file_text(), before);
    assert!(!ctx.paths.home.as_ref().unwrap().join("elsewhere").exists());
    // Nothing asked podman: every refusal came before a look.
    w.fake.finish();

    // With the defaults of both a device still adds a sandbox.
    let new = json!({"name": "stream-b", "extra_mounts": [], "library_rw": false});
    let new: SandboxNew = serde_json::from_value(new).unwrap();
    let added = sandbox_ops::add(ctx, me(), new).unwrap();
    assert!(added.extra_mounts.is_empty());
    assert!(!added.library_rw);

    // A local caller switches library_rw.
    w.fake.expect(fixtures::PS, fake_run::ran(0, "[]"));
    let p = SandboxPatch {
        library_rw: Some(true),
        ..SandboxPatch::default()
    };
    let row = sandbox_ops::patch(ctx, Caller::Local, &sid("stream-a"), p).unwrap();
    assert!(row.library_rw);
    w.fake.finish();
}

#[test]
fn test_device_reads_host_path_settings() {
    covers!("F-DEV-07");
    let w = world();
    w.config(
        "[app]\ngame_dirs = [\"/srv/games\"]\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nextra_mounts = [\"/srv/games:rw\"]\n",
    );
    let (deck, _) = sign_in(&w.ctx, "steamdeck");
    let me = as_device(&deck);
    let read = settings::get(&w.ctx, me.clone()).unwrap();
    assert_eq!(read.app.game_dirs, ["/srv/games"]);
    assert_eq!(read.sandbox_root, w.homes());
    w.fake.expect(fixtures::PS, fake_run::ran(0, "[]"));
    let rows = sandbox_ops::list(&w.ctx, me).unwrap();
    assert_eq!(rows.sandboxes[0].extra_mounts, ["/srv/games:rw"]);
}

#[test]
fn test_local_caller_changes_host_path_settings() {
    covers!("F-DEV-07");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let ctx = &w.ctx;
    let mut patch = SettingsPatch::default();
    patch.app.game_dirs = Some(vec!["/srv/games".to_owned()]);
    settings::patch(ctx, Caller::Local, patch).unwrap();
    settings::add_game_dir(ctx, Caller::Local, "~/Games").unwrap();
    settings::remove_game_dir(ctx, Caller::Local, "/srv/games").unwrap();
    assert_eq!(w.cfg().app.game_dirs, ["~/Games"]);

    w.fake.expect(fixtures::PS, fake_run::ran(0, "[]"));
    let p = SandboxPatch {
        extra_mounts: Some(vec!["/srv/games".to_owned()]),
        ..SandboxPatch::default()
    };
    let row = sandbox_ops::patch(ctx, Caller::Local, &sid("stream-a"), p).unwrap();
    assert_eq!(row.extra_mounts, ["/srv/games"]);

    let root = HomeRootMove {
        path: "~/sandboxes".into(),
    };
    w.idle();
    sandbox_ops::check_move_root(ctx, Caller::Local, &root).unwrap();
    w.idle();
    let moved = sandbox_ops::move_root(ctx, Caller::Local, root, &Lines::default()).unwrap();
    assert_eq!(moved.path, w.user().join("sandboxes").to_str().unwrap());
    w.fake.finish();
}

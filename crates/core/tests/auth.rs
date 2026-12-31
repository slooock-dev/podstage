//! The device store: hashes only, the token check, a corrupt store,
//! sign-out, the rules per caller, secrets kept out of errors and logs,
//! and two processes editing under one lock (the second one re-runs this
//! test binary as `auth::auth_helper_process`). Invites are in
//! `auth_invites.rs`, access requests in `auth_requests.rs`.

use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::auth::devices::Change;
use podstage_core::auth::rights::Grant;
use podstage_core::auth::{devices, invite, requests};
use podstage_core::error::Error;
use podstage_core::locks;
use podstage_core::ops::devices::{self as ops, Ask};
use podstage_core::paths::Paths;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::DeviceRight;
use podstage_proto::{Code, DeviceId};
use podstage_testkit::covers;

use crate::auth_support::{
    T0, World, assert_no_check, assert_no_secret, capture_logs, other_code, sha256_hex,
};

const HELPER_ENV: &str = "PODSTAGE_TEST_AUTH_HELPER";

#[test]
fn test_store_holds_hashes_only() {
    covers!("R-AUT-01");
    let w = World::new();
    // A looser folder from elsewhere is tightened at the first write.
    fs::create_dir_all(w.ctx.paths.state_dir()).unwrap();
    fs::DirBuilder::new().mode(0o755).create(w.web()).unwrap();

    let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let code = inv.code.as_str().to_owned();
    let stored = w.raw("invite.json");
    assert!(!stored.contains(&code), "{stored}");
    assert_eq!(w.json("invite.json")["hash"], sha256_hex(&code));

    let token = invite::redeem(&w.ctx, &code, "steamdeck")
        .unwrap()
        .into_string();
    assert_eq!(token.len(), 64, "256 bits as hex");
    let stored = w.raw("devices.json");
    assert!(!stored.contains(&token), "{stored}");
    assert!(stored.contains(&sha256_hex(&token)), "{stored}");

    let ticket = requests::ask(&w.ctx, "tablet", "192.0.2.60").unwrap();
    let poll = ticket.poll.as_str().to_owned();
    assert_eq!(poll.len(), 64);
    let stored = w.raw("requests.json");
    assert!(!stored.contains(&poll), "{stored}");
    assert!(stored.contains(&sha256_hex(&poll)), "{stored}");

    let _again = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&w.web()), 0o700);
    for name in ["devices.json", "invite.json", "requests.json"] {
        assert_eq!(mode(&w.file(name)), 0o600, "{name}");
    }
    let mut names: Vec<String> = fs::read_dir(w.web())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["auth.lock", "devices.json", "invite.json", "requests.json"]
    );

    // Reads take no lock: with the store lock held here, a reader that
    // waited for it would wait out 5 s and fail busy.
    let held = locks::file_lock(&w.file("auth.lock"), Duration::ZERO).unwrap();
    let t = Instant::now();
    assert!(devices::verify(&w.ctx, &token).unwrap().is_some());
    assert_eq!(devices::list(&w.ctx).unwrap().len(), 1);
    assert_eq!(requests::pending(&w.ctx).len(), 1);
    assert!(matches!(
        requests::poll(&w.ctx, &ticket.id, &poll).unwrap(),
        requests::AccessState::Pending
    ));
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    drop(held);
}

#[test]
fn test_token_check_compares_every_hash() {
    covers!("R-AUT-02", "F-AUT-05");
    let w = World::new();
    let signed: Vec<_> = (0..5).map(|i| w.sign_in(&format!("tablet {i}"))).collect();
    let (third, _) = &signed[3];
    let link = invite::create(&w.ctx, Some(&third.id), Grant::of(DeviceRight::Play)).unwrap();
    let linked = invite::redeem(&w.ctx, link.code.as_str(), "tablet")
        .unwrap()
        .into_string();

    for (device, token) in &signed {
        assert_eq!(
            devices::verify(&w.ctx, token).unwrap().as_ref(),
            Some(device)
        );
    }
    assert_eq!(
        devices::verify(&w.ctx, &linked).unwrap().as_ref(),
        Some(third)
    );

    let (_, token) = &signed[4];
    let mut last_changed = token.clone();
    let end = if token.ends_with('0') { "1" } else { "0" };
    last_changed.replace_range(63.., end);
    let near_misses = [
        last_changed,
        token[..63].to_owned(),
        format!("{token}0"),
        token.to_uppercase(),
        sha256_hex(token),
        String::new(),
    ];
    for miss in &near_misses {
        assert_eq!(devices::verify(&w.ctx, miss).unwrap(), None, "{miss}");
    }
}

#[test]
fn test_corrupt_device_store_refuses() {
    covers!("R-AUT-03", "T-AUT-04");
    let w = World::new();
    let (device, token) = w.sign_in("steamdeck");
    let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let good = w.raw("devices.json");
    let schema_two = good.replacen("\"schema\":1", "\"schema\":2", 1);
    let bool_for_int = good.replacen(&format!("\"created\":{T0}"), "\"created\":true", 1);
    assert_ne!(bool_for_int, good);
    let dup = format!(
        "{{\"schema\":1,\"devices\":[{d},{d}]}}",
        d = w.json("devices.json")["devices"][0]
    );
    let corrupt = [
        "{\"schema\":1,\"devices\":[".to_owned(),
        "{\"schema\":1,\"devices\":{}}".to_owned(),
        "{\"schema\":1,\"devices\":[],\"extra\":1}".to_owned(),
        "[]".to_owned(),
        String::new(),
        schema_two,
        bool_for_int,
        dup,
    ];
    for text in &corrupt {
        w.put("devices.json", text);
        let check = |r: Result<(), Error>, what: &str| {
            let e = r.expect_err(what);
            assert_eq!(e.code, Code::StoreInvalid, "{what} on {text:?}: {e}");
            assert_no_secret(&e, &[&token, inv.code.as_str()]);
        };
        check(devices::verify(&w.ctx, &token).map(drop), "verify");
        check(devices::list(&w.ctx).map(drop), "list");
        check(ops::list(&w.ctx, Caller::Local).map(drop), "ops list");
        check(
            invite::redeem(&w.ctx, inv.code.as_str(), "tablet").map(drop),
            "redeem",
        );
        check(devices::revoke(&w.ctx, &device.id), "revoke");
        check(
            devices::rename(&w.ctx, &device.id, "tablet").map(drop),
            "rename",
        );
        check(devices::sign_out(&w.ctx, &token), "sign out");
        check(
            invite::create(&w.ctx, Some(&device.id), Grant::of(DeviceRight::Play)).map(drop),
            "link invite",
        );
        // Never overwritten, and the invite spent no try.
        assert_eq!(&w.raw("devices.json"), text);
        assert_eq!(w.tries(), 0);
    }
    // A store that cannot be read at all is an error too, never "empty".
    fs::remove_file(w.file("devices.json")).unwrap();
    fs::create_dir(w.file("devices.json")).unwrap();
    let e = devices::verify(&w.ctx, &token).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    assert_no_secret(&e, &[&token]);
    fs::remove_dir(w.file("devices.json")).unwrap();

    // Repaired, the same token and the untouched invite work.
    w.put("devices.json", &good);
    assert_eq!(devices::verify(&w.ctx, &token).unwrap(), Some(device));
    invite::redeem(&w.ctx, inv.code.as_str(), "tablet").unwrap();
}

#[test]
fn test_sign_out_ends_one_token_and_the_device_with_its_last() {
    covers!("F-AUT-02", "F-AUT-05", "T-AUT-05");
    let w = World::new();
    let (deck, first) = w.sign_in("steamdeck");
    let inv = invite::create(&w.ctx, Some(&deck.id), Grant::of(DeviceRight::Play)).unwrap();
    let client = invite::redeem(&w.ctx, inv.code.as_str(), "x")
        .unwrap()
        .into_string();

    // Logout keeps the linked client.
    ops::logout(&w.ctx, Caller::Device(deck.id.clone()), &first).unwrap();
    assert_eq!(devices::verify(&w.ctx, &first).unwrap(), None);
    assert_eq!(
        devices::verify(&w.ctx, &client).unwrap().as_ref(),
        Some(&deck)
    );
    ops::logout(&w.ctx, Caller::Device(deck.id.clone()), &client).unwrap();
    assert!(devices::list(&w.ctx).unwrap().is_empty());

    // Revoke ends every token of the device, at the next check.
    let (tablet, one) = w.sign_in("tablet");
    let inv = invite::create(&w.ctx, Some(&tablet.id), Grant::of(DeviceRight::Play)).unwrap();
    let two = ops::pair(&w.ctx, inv.code.as_str(), "x").unwrap();
    ops::revoke(&w.ctx, Caller::Local, tablet.id.as_str()).unwrap();
    assert_eq!(devices::verify(&w.ctx, &one).unwrap(), None);
    assert_eq!(devices::verify(&w.ctx, two.as_str()).unwrap(), None);
}

#[test]
fn test_device_management_by_caller() {
    covers!("F-AUT-05", "F-AUT-03");
    let w = World::new();
    let (deck, _) = w.sign_in("steamdeck");
    w.advance(10);
    let (tablet, tablet_token) = w.sign_in("tablet");
    assert_eq!((deck.created, tablet.created), (T0, T0 + 10));
    let me = || Caller::Device(deck.id.clone());

    let listed = ops::list(&w.ctx, Caller::Local).unwrap();
    assert_eq!(listed.devices, [deck.clone(), tablet.clone()]);
    assert_eq!(listed.current, None);
    assert_eq!(
        ops::list(&w.ctx, me()).unwrap().current,
        Some(deck.id.clone())
    );

    // A device caller renames any device, as the local caller does; a name
    // is made unique, the device's own name aside.
    let renamed = ops::patch(
        &w.ctx,
        me(),
        tablet.id.as_str(),
        Change {
            name: Some("Podstage"),
            ..Change::default()
        },
    )
    .unwrap();
    assert_eq!(
        (renamed.name.as_str(), renamed.created),
        ("Podstage", T0 + 10)
    );
    let renamed = ops::patch(
        &w.ctx,
        Caller::Local,
        deck.id.as_str(),
        Change {
            name: Some("PODSTAGE"),
            ..Change::default()
        },
    )
    .unwrap();
    assert_eq!(renamed.name, "PODSTAGE 2");
    let renamed = ops::patch(
        &w.ctx,
        me(),
        deck.id.as_str(),
        Change {
            name: Some("podstage 2"),
            ..Change::default()
        },
    )
    .unwrap();
    assert_eq!((renamed.name.as_str(), renamed.created), ("podstage 2", T0));
    let e = ops::patch(
        &w.ctx,
        me(),
        deck.id.as_str(),
        Change {
            name: Some("a\u{0}"),
            ..Change::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.code, Code::BadDevice);
    for caller in [me(), Caller::Local] {
        let e = ops::patch(
            &w.ctx,
            caller,
            "ffffffff",
            Change {
                name: Some("deck"),
                ..Change::default()
            },
        )
        .unwrap_err();
        assert_eq!(e.code, Code::NotFound);
    }

    // A device revokes any device by id; a name or an unknown id is not
    // found.
    for target in ["Podstage", "ffffffff", "not an id", ""] {
        let e = ops::revoke(&w.ctx, me(), target).unwrap_err();
        assert_eq!(e.code, Code::NotFound, "{target}");
    }
    ops::revoke(&w.ctx, me(), tablet.id.as_str()).unwrap();
    assert_eq!(devices::verify(&w.ctx, &tablet_token).unwrap(), None);

    // The local caller also by name; an id wins over an equal name.
    let (tablet, _) = w.sign_in("tablet");
    let (named_like_id, own_token) = w.sign_in(tablet.id.as_str());
    ops::revoke(&w.ctx, Caller::Local, tablet.id.as_str()).unwrap();
    let left: Vec<DeviceId> = devices::list(&w.ctx)
        .unwrap()
        .into_iter()
        .map(|d| d.id)
        .collect();
    assert_eq!(left, [deck.id.clone(), named_like_id.id.clone()]);
    ops::revoke(&w.ctx, Caller::Local, "podstage 2").unwrap();
    let e = ops::revoke(&w.ctx, Caller::Local, "podstage 2").unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert_eq!(
        devices::list(&w.ctx).unwrap(),
        std::slice::from_ref(&named_like_id)
    );

    // A device revokes itself.
    let own = Caller::Device(named_like_id.id.clone());
    ops::revoke(&w.ctx, own, named_like_id.id.as_str()).unwrap();
    assert_eq!(devices::verify(&w.ctx, &own_token).unwrap(), None);
    assert!(devices::list(&w.ctx).unwrap().is_empty());
}

#[test]
fn test_revoke_by_name_looks_the_name_up_under_the_lock() {
    covers!("F-AUT-05");
    let w = World::new();
    let (first, _) = w.sign_in("tablet");
    w.sign_in("steamdeck");

    // The local caller revokes "tablet" while this test holds the lock and
    // gives the name to the other device before letting go: the device
    // that holds the name when the lock is taken goes.
    let held = locks::file_lock(&w.file("auth.lock"), Duration::ZERO).unwrap();
    thread::scope(|s| {
        let revoke = s.spawn(|| ops::revoke(&w.ctx, Caller::Local, "tablet"));
        thread::sleep(Duration::from_millis(300));
        let mut store = w.json("devices.json");
        store["devices"][0]["name"] = "steamdeck".into();
        store["devices"][1]["name"] = "tablet".into();
        w.put("devices.json", &store.to_string());
        drop(held);
        revoke.join().unwrap().unwrap();
    });
    let left = devices::list(&w.ctx).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(
        (&left[0].id, left[0].name.as_str()),
        (&first.id, "steamdeck")
    );
}

#[test]
fn test_a_local_caller_has_no_sign_in_to_link_or_end() {
    covers!("F-AUT-02", "F-AUT-05");
    let w = World::new();
    let (deck, token) = w.sign_in("steamdeck");
    let before = w.raw("devices.json");

    let e = ops::invite(&w.ctx, Caller::Local, true, Ask::default()).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert!(!w.file("invite.json").exists());
    let e = ops::logout(&w.ctx, Caller::Local, &token).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert_no_secret(&e, &[&token]);
    assert_eq!(w.raw("devices.json"), before);
    assert_eq!(
        devices::verify(&w.ctx, &token).unwrap().as_ref(),
        Some(&deck)
    );

    // A plain invite needs no sign-in.
    assert_eq!(
        ops::invite(&w.ctx, Caller::Local, false, Ask::default())
            .unwrap()
            .device,
        None
    );
}

#[test]
fn test_secrets_never_reach_an_error_or_a_log() {
    covers!("R-AUT-08");
    capture_logs();
    let (errors, check) = refusals();
    // The check number against a second run that drew another: see
    // `assert_no_check`.
    let (others, other) = loop {
        let run = refusals();
        if run.1 != check {
            break run;
        }
    };
    assert_eq!(errors.len(), 17);
    for (a, b) in errors.iter().zip(&others) {
        assert_no_check(a, check, b, other);
    }
}

/// Every refusal a secret or the check number could reach, in a new
/// store, and the check number of its ticket. Fails when a secret reaches
/// an error, a log line or a `{:?}`.
fn refusals() -> (Vec<Error>, u8) {
    let w = World::new();
    let (deck, token) = w.sign_in("steamdeck");
    let inv = invite::create(&w.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let code = inv.code.as_str().to_owned();
    let wrong = other_code(&code);
    let mut errors = vec![
        invite::redeem(&w.ctx, &wrong, "tablet").unwrap_err(),
        invite::redeem(&w.ctx, &code, "").unwrap_err(),
        ops::logout(&w.ctx, Caller::Local, &token).unwrap_err(),
        ops::patch(
            &w.ctx,
            Caller::Device(deck.id.clone()),
            deck.id.as_str(),
            Change {
                name: Some(&token),
                ..Change::default()
            },
        )
        .unwrap_err(),
    ];

    let ticket = requests::ask(&w.ctx, "tablet", "192.0.2.60").unwrap();
    let poll = ticket.poll.as_str().to_owned();
    assert_eq!(
        format!("{ticket:?}"),
        format!(
            "AccessTicket {{ id: {:?}, poll: Secret(..), .. }}",
            ticket.id
        )
    );
    assert_eq!(
        format!(
            "{:?}",
            ops::requests(&w.ctx, Caller::Local).unwrap().requests
        ),
        format!(
            "[AccessRequest {{ id: {:?}, name: \"tablet\", address: \"192.0.2.60\", \
             created: {T0}, .. }}]",
            ticket.id
        )
    );
    errors.push(requests::ask(&w.ctx, "tablet", "192.0.2.61").unwrap_err());
    errors.push(requests::ask(&w.ctx, "tablet", "192.0.2.60").unwrap_err());
    errors.push(requests::ask(&w.ctx, "", "192.0.2.62").unwrap_err());
    requests::allow(&w.ctx, &ticket.id, Grant::of(DeviceRight::Play)).unwrap();
    let good = w.raw("devices.json");
    w.put("devices.json", "{");
    errors.push(requests::poll(&w.ctx, &ticket.id, &poll).unwrap_err());
    errors.push(devices::verify(&w.ctx, &token).unwrap_err());
    errors.push(invite::redeem(&w.ctx, &code, "tablet").unwrap_err());
    w.put("devices.json", &good);
    w.set_access_requests(false);
    errors.push(requests::ask(&w.ctx, "tablet", "192.0.2.63").unwrap_err());
    for _ in 0..5 {
        errors.push(invite::redeem(&w.ctx, &wrong, "tablet").unwrap_err());
    }
    errors.push(invite::redeem(&w.ctx, &code, "tablet").unwrap_err());
    let picked = requests::poll(&w.ctx, &ticket.id, &poll).unwrap();
    let requests::AccessState::Allowed { token: minted } = picked else {
        panic!("{picked:?}");
    };
    assert_eq!(format!("{minted:?}"), "Secret(..)");
    assert!(!format!("{inv:?}").contains(&code));

    let secrets = [
        token.as_str(),
        code.as_str(),
        wrong.as_str(),
        poll.as_str(),
        minted.as_str(),
    ];
    for e in &errors {
        assert_no_secret(e, &secrets);
    }
    (errors.iter().map(|e| w.scrub(e)).collect(), ticket.check)
}

/// Edits the store in a second process, once the `go` file exists; run
/// only that way, a no-op without its variable. Spec lines: data root,
/// role, go file, then the device ids of the `service` role. `cli` signs
/// in 20 devices through invites; `service` renames the first half of
/// its ids and revokes the second half.
#[test]
#[ignore = "a helper process of the auth tests"]
fn auth_helper_process() {
    let Some(spec) = std::env::var_os(HELPER_ENV) else {
        return;
    };
    let spec = spec.into_string().unwrap();
    let lines: Vec<&str> = spec.lines().collect();
    let [root, role, go, ids @ ..] = &lines[..] else {
        panic!("bad helper spec {spec:?}");
    };
    let ctx = Ctx::system(Paths::under(Path::new(root)));
    let deadline = podstage_testkit::wait::deadline();
    while !Path::new(go).exists() {
        assert!(Instant::now() < deadline, "never started");
        thread::sleep(Duration::from_millis(5));
    }
    match *role {
        "cli" => {
            for i in 0..20 {
                let inv = invite::create(&ctx, None, Grant::of(DeviceRight::Play)).unwrap();
                invite::redeem(&ctx, inv.code.as_str(), &format!("steamdeck {i:02}")).unwrap();
            }
        }
        "service" => {
            let half = ids.len() / 2;
            for (i, id) in ids.iter().enumerate() {
                let id = DeviceId::parse(id).unwrap();
                if i < half {
                    devices::rename(&ctx, &id, &format!("renamed {i:02}")).unwrap();
                } else {
                    devices::revoke(&ctx, &id).unwrap();
                }
            }
        }
        other => panic!("bad role {other}"),
    }
}

fn helper(root: &Path, role: &str, go: &Path, ids: &[String]) -> Child {
    let mut spec = format!("{}\n{role}\n{}", root.display(), go.display());
    for id in ids {
        spec.push('\n');
        spec.push_str(id);
    }
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "auth::auth_helper_process",
            "--include-ignored",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(HELPER_ENV, spec)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn test_cli_and_service_edit_under_one_lock() {
    covers!("R-AUT-01", "F-AUT-05");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ctx = Ctx::system(Paths::under(root));
    let mut seeded = Vec::new();
    for i in 0..20 {
        let inv = invite::create(&ctx, None, Grant::of(DeviceRight::Play)).unwrap();
        let token = invite::redeem(&ctx, inv.code.as_str(), &format!("tablet {i:02}")).unwrap();
        seeded.push(devices::verify(&ctx, token.as_str()).unwrap().unwrap().id);
    }
    let lock = ctx.paths.state_dir().join("web").join("auth.lock");
    let inode = fs::metadata(&lock).unwrap().ino();
    let ids: Vec<String> = seeded.iter().map(|d| d.to_string()).collect();
    let go = root.join("go");
    let children = [
        helper(root, "cli", &go, &[]),
        helper(root, "service", &go, &ids),
    ];
    fs::write(&go, "go").unwrap();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }

    let mut names: Vec<String> = devices::list(&ctx)
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    names.sort();
    let mut want: Vec<String> = (0..10).map(|i| format!("renamed {i:02}")).collect();
    want.extend((0..20).map(|i| format!("steamdeck {i:02}")));
    assert_eq!(names, want);
    assert_eq!(fs::metadata(&lock).unwrap().ino(), inode, "lock replaced");
}

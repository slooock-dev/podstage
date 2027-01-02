//! Sandboxes through `ops`: request checks, patch, list rows, sizes, the
//! failed rename, the root move's path rules and the adoption reach of a
//! device. podman never runs: a scripted runner answers in its place;
//! `du` runs for real in the size test.

use std::fs::{self, File};
use std::os::unix::fs::symlink;

use podstage_core::ops::sandboxes as ops;
use podstage_core::run::{Caller, Ctx, Outcome};
use podstage_core::sandbox::{self, overlay};
use podstage_proto::Code;
use podstage_proto::api::{
    AdoptCheck, HomeRootMove, LoginState, SandboxNew, SandboxPatch, SandboxRename, Surface,
};
use podstage_testkit::fake_run::ran;
use podstage_testkit::{Lines, covers, device, fields, sid};
use serde_json::json;

use crate::fixtures;
use crate::sandbox_world::{put, tree, world};
use crate::steam_fixture::{ID_A, login_file, loginusers, user};

fn new(value: serde_json::Value) -> SandboxNew {
    serde_json::from_value(value).unwrap()
}

#[test]
fn test_add_checks_every_field_and_writes_nothing_on_a_refusal() {
    covers!("R-SBX-01", "F-SBX-01");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let before = w.file_text();
    // One message per bad field, all at once.
    let e = sandbox::add(
        &w.ctx,
        &new(json!({
            "name": "-bad",
            "resolution": "huge",
            "preview_interval_s": 301,
            "apps": [480, 0],
            "extra_mounts": ["relative/path"],
            "fec_percent": 101,
            "keyboard_layout": "us;rm",
            "keyboard_variant": "x".repeat(65),
            "disconnect_grace_min": 0,
            "port_base": 80,
        })),
    )
    .unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert_eq!(
        fields(&e),
        [
            "apps",
            "disconnect_grace_min",
            "extra_mounts",
            "fec_percent",
            "keyboard_layout",
            "keyboard_variant",
            "name",
            "port_base",
            "preview_interval_s",
            "resolution",
        ]
    );
    assert_eq!(w.file_text(), before);
    // Unknown fields and a missing name do not decode.
    assert!(serde_json::from_value::<SandboxNew>(json!({"name": "x", "backend": "a"})).is_err());
    assert!(serde_json::from_value::<SandboxNew>(json!({"resolution": "deck"})).is_err());
    // Taken and reserved names; a folder of another sandbox.
    for (name, why) in [
        ("stream-a", "taken"),
        ("adoptable", "reserved"),
        ("adopt-check", "reserved"),
        ("_runtime", "reserved"),
    ] {
        let e = sandbox::add(&w.ctx, &new(json!({"name": name}))).unwrap_err();
        assert_eq!(
            (e.code, fields(&e)),
            (Code::Invalid, vec!["name".to_owned()]),
            "{why}"
        );
    }
    let e = sandbox::add(
        &w.ctx,
        &new(json!({"name": "stream-b", "dynamic_resolution": true, "resolution": "ask"})),
    )
    .unwrap_err();
    assert_eq!(fields(&e), ["dynamic_resolution"]);
    let e = sandbox::add(
        &w.ctx,
        &new(json!({"name": "stream-b", "steam": false, "surface": "bigpicture"})),
    )
    .unwrap_err();
    assert_eq!(fields(&e), ["surface"]);
    assert_eq!(w.file_text(), before);

    // Every setting lands; the row is complete.
    let row = ops::add(
        &w.ctx,
        Caller::Local,
        new(json!({
            "name": "stream-b",
            "resolution": "2560x1600@90",
            "dynamic_resolution": false,
            "port_base": 52000,
            "apps": [480],
            "preview_interval_s": 0,
            "extra_mounts": ["/srv/games", "~/Games:rw"],
            "library_rw": true,
            "steam": true,
            "surface": "podstage",
            "fec_percent": 20,
            "keyboard_layout": "de",
            "keyboard_variant": "nodeadkeys",
            "disconnect_grace_min": 240,
        })),
    )
    .unwrap();
    assert_eq!(row.name, sid("stream-b"));
    assert_eq!(row.home, "");
    assert_eq!(row.home_dir, w.homes().join("stream-b").to_str().unwrap());
    assert_eq!(
        (
            row.resolution.as_str(),
            row.dynamic_resolution,
            row.port_base
        ),
        ("2560x1600@90", false, 52000)
    );
    assert_eq!(row.apps, [480]);
    assert_eq!(row.extra_mounts, ["/srv/games", "~/Games:rw"]);
    assert!(row.library_rw && row.steam);
    assert_eq!(row.surface, Surface::Podstage);
    assert_eq!((row.fec_percent, row.disconnect_grace_min), (20, 240));
    assert_eq!((row.login, row.running), (LoginState::None, false));
    assert!(!w.homes().join("stream-b").exists(), "add creates no HOME");
    w.fake.finish();
}

#[test]
fn test_patch_checks_first_and_guards_steam_and_surface() {
    covers!("F-SBX-02", "R-SBX-09");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
    let before = w.file_text();
    let patch = |p: SandboxPatch| sandbox::patch(&w.ctx, &sid("stream-a"), &p);
    let e = patch(SandboxPatch {
        preview_interval_s: Some(301),
        fec_percent: Some(-2),
        keyboard_layout: Some("bad layout".into()),
        disconnect_grace_min: Some(241),
        port_base: Some(48290),
        ..SandboxPatch::default()
    })
    .unwrap_err();
    assert_eq!(
        fields(&e),
        [
            "disconnect_grace_min",
            "fec_percent",
            "keyboard_layout",
            "preview_interval_s"
        ],
        "value checks come first"
    );
    let e = patch(SandboxPatch {
        port_base: Some(48290),
        ..SandboxPatch::default()
    })
    .unwrap_err();
    assert_eq!(fields(&e), ["port_base"]);
    let e = patch(SandboxPatch {
        resolution: Some("ask".into()),
        dynamic_resolution: Some(true),
        ..SandboxPatch::default()
    })
    .unwrap_err();
    assert_eq!(fields(&e), ["dynamic_resolution"]);
    assert_eq!(w.file_text(), before);

    // Unguarded keys change while the session runs; steam and surface
    // wait for a stopped sandbox.
    let done = patch(SandboxPatch {
        preview_interval_s: Some(30),
        resolution: Some("ask".into()),
        ..SandboxPatch::default()
    })
    .unwrap();
    assert_eq!(done.preview_interval_s, 30);
    assert!(!done.dynamic_resolution, "ask is never dynamic");
    w.running("stream-a");
    let e = patch(SandboxPatch {
        surface: Some(Surface::Podstage),
        ..SandboxPatch::default()
    })
    .unwrap_err();
    assert_eq!(e.code, Code::SessionRunning);
    // The value it has already needs no guard.
    patch(SandboxPatch {
        surface: Some(Surface::Bigpicture),
        steam: Some(true),
        ..SandboxPatch::default()
    })
    .unwrap();
    w.idle();
    let done = patch(SandboxPatch {
        steam: Some(false),
        ..SandboxPatch::default()
    })
    .unwrap();
    assert!(!done.steam);
    // Without Steam the only valid surface is accepted and stored, the
    // other refused.
    let e = patch(SandboxPatch {
        surface: Some(Surface::Bigpicture),
        ..SandboxPatch::default()
    })
    .unwrap_err();
    assert_eq!(fields(&e), ["surface"], "no Big Picture without Steam");
    w.idle();
    let done = patch(SandboxPatch {
        surface: Some(Surface::Podstage),
        ..SandboxPatch::default()
    })
    .unwrap();
    assert!(!done.steam);
    assert_eq!(done.surface, podstage_core::config::Surface::Podstage);
    assert!(w.file_text().contains("surface = \"podstage\""));
    // The row of a patch says whether the session runs.
    let row = fixtures::session_row(
        "aaa",
        "podstage-session-stream-a",
        "running",
        "stream-a",
        "",
    );
    w.fake
        .expect(fixtures::PS, ran(0, &fixtures::ps_json(&[row])));
    let row = ops::patch(
        &w.ctx,
        Caller::Local,
        &sid("stream-a"),
        SandboxPatch {
            fec_percent: Some(5),
            ..SandboxPatch::default()
        },
    )
    .unwrap();
    assert!(row.running);
    assert_eq!(row.fec_percent, 5);
    w.fake.finish();
}

#[test]
fn test_the_steam_app_of_a_session() {
    covers!("F-SBX-02", "F-STM-02");
    let w = world();
    w.config(
        "[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"native\"\n\
         target = \"/srv/games/example\"\nprefix_mode = \"none\"\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nautostart_game = \"example-game\"\n",
    );
    let patch = |p: serde_json::Value| {
        let p: SandboxPatch = serde_json::from_value(p).unwrap();
        sandbox::patch(&w.ctx, &sid("stream-a"), &p)
    };
    let set = patch(json!({"autostart_app": 1001})).unwrap();
    assert_eq!(set.autostart_app, Some(1001));
    assert_eq!(set.autostart_game, None, "a session starts one game");
    assert!(w.file_text().contains("autostart_app = 1001"));
    // Only a game the sandbox shows; a list without it clears it.
    for (bad, what) in [
        (json!({"autostart_app": 0}), "no app id"),
        (json!({"autostart_app": 1001, "apps": [1002]}), "not shown"),
        (json!({"autostart_app": 1001, "steam": false}), "no Steam"),
    ] {
        let e = patch(bad).unwrap_err();
        assert_eq!(fields(&e), ["autostart_app"], "{what}");
    }
    let kept = patch(json!({"apps": [1001, 1002], "fec_percent": 5})).unwrap();
    assert_eq!(kept.autostart_app, Some(1001), "absent keeps it");
    assert_eq!(patch(json!({"apps": [1002]})).unwrap().autostart_app, None);
    // None is not in the file.
    patch(json!({"autostart_app": 1002})).unwrap();
    assert_eq!(
        patch(json!({"autostart_app": null})).unwrap().autostart_app,
        None
    );
    assert!(!w.file_text().contains("autostart_app"));
}

#[test]
fn test_list_rows_are_complete() {
    covers!("F-SBX-07");
    let w = world();
    w.config(
        "[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"native\"\n\
         target = \"/srv/games/example\"\nprefix_mode = \"none\"\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nautostart_game = \"example-game\"\n\
         hidden_games = [\"example-game\"]\nsurface = \"podstage\"\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n\
         [[sandbox]]\nname = \"stream-c\"\nport_base = 48589\nhome = \"~/sc\"\n",
    );
    let a = w.homes().join("stream-a");
    put(
        login_file(&a),
        String::from_utf8(loginusers(&[user(ID_A, "player", true)])).unwrap(),
    );
    fs::create_dir_all(w.homes().join("stream-b/.local/share/Steam/steamapps")).unwrap();
    let row = fixtures::session_row(
        "bbb",
        "podstage-session-stream-b",
        "running",
        "stream-b",
        "",
    );
    w.fake
        .expect(fixtures::PS, ran(0, &fixtures::ps_json(&[row])));
    let rows = ops::list(&w.ctx, Caller::Local).unwrap().sandboxes;
    let got: Vec<(&str, LoginState, bool)> = rows
        .iter()
        .map(|r| (r.name.as_str(), r.login, r.running))
        .collect();
    assert_eq!(
        got,
        [
            ("stream-a", LoginState::LoggedIn, false),
            ("stream-b", LoginState::Bootstrapped, true),
            ("stream-c", LoginState::None, false),
        ]
    );
    assert_eq!(
        rows[0].autostart_game.as_ref().unwrap().as_str(),
        "example-game"
    );
    assert_eq!(rows[0].hidden_games.len(), 1);
    assert_eq!(rows[0].surface, Surface::Podstage);
    assert_eq!(rows[2].home, "~/sc");
    assert_eq!(rows[2].home_dir, w.user().join("sc").to_str().unwrap());
    // podman silent: the list still answers, nothing reads as running.
    w.fake.expect(fixtures::PS, Outcome::NoAnswer);
    let rows = ops::list(&w.ctx, Caller::Local).unwrap().sandboxes;
    assert!(rows.iter().all(|r| !r.running));
    w.fake.finish();
}

#[test]
fn test_sizes_count_allocated_blocks() {
    covers!("F-SBX-06", "T-SBX-07");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let ctx = Ctx::system(w.ctx.paths.clone());
    let home = w.homes().join("stream-a");
    fs::create_dir_all(&home).unwrap();
    // A sparse 64 MiB file, as Steam preallocates a download, beside
    // 256 KiB of written data.
    File::create(home.join("download.bin"))
        .unwrap()
        .set_len(64 << 20)
        .unwrap();
    fs::write(home.join("data.bin"), vec![1u8; 256 << 10]).unwrap();
    let sizes = sandbox::sizes::measure(&ctx, &sid("stream-a"), &Lines::default()).unwrap();
    let bytes = sizes.home.unwrap();
    assert!((256 << 10..1 << 20).contains(&bytes), "{bytes}");
    assert_eq!(sizes.overlay, Some(0), "no storage yet");
    assert!(sizes.measured > 0);
    put(
        overlay::root(&ctx, &home).join("slot/upper/f"),
        "x".repeat(64 << 10),
    );
    let sizes = sandbox::sizes::measure(&ctx, &sid("stream-a"), &Lines::default()).unwrap();
    assert!(sizes.overlay.unwrap() >= 64 << 10);
    // A HOME that is a link counts the folder it points to.
    let link = w.root.join("link-b");
    std::os::unix::fs::symlink(&home, &link).unwrap();
    w.sandboxes(&[("stream-b", 48289, link.to_str().unwrap())]);
    let sizes = sandbox::sizes::measure(&ctx, &sid("stream-b"), &Lines::default()).unwrap();
    assert!(sizes.home.unwrap() >= 256 << 10, "{sizes:?}");
}

#[test]
fn test_failed_vault_move_keeps_the_profile() {
    covers!("T-SBX-03", "R-SBX-03");
    let w = world();
    w.config(
        "[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nresolution = \"1440p60\"\n\
         dynamic_resolution = false\n",
    );
    let home = w.homes().join("stream-a");
    put(home.join("file"), "x");
    let storage = overlay::root(&w.ctx, &home);
    put(storage.join("slot/upper/f"), "x");
    put(w.data().join("saves/stream-a/g/s.sav"), "x");
    let before = (
        tree(&w.homes()),
        tree(&w.data().join("overlays")),
        w.file_text(),
    );
    // Steps: HOME (1), overlay storage (2), vault (3).
    podstage_core::fsx::failpoint::arm(3);
    w.idle();
    let e = sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-c")).unwrap_err();
    podstage_core::fsx::failpoint::disarm();
    assert_eq!(e.code, Code::MoveFailed, "{e}");
    assert_eq!(
        (
            tree(&w.homes()),
            tree(&w.data().join("overlays")),
            w.file_text()
        ),
        before
    );
    let cfg = w.cfg();
    let s = &cfg.sandboxes[0];
    assert_eq!(
        (s.name.as_str(), s.home.as_str(), s.resolution.as_str()),
        ("stream-a", "", "1440p60")
    );
    assert!(w.data().join("saves/stream-a/g/s.sav").exists());
    // Through ops, a name that is no sandbox id is a field error.
    let e = ops::rename(
        &w.ctx,
        Caller::Local,
        &sid("stream-a"),
        SandboxRename {
            name: "no/slash".into(),
        },
    )
    .unwrap_err();
    assert_eq!(fields(&e), ["name"]);
    w.fake.finish();
}

#[test]
fn test_root_move_path_rules() {
    covers!("R-SET-10", "R-CFG-15");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let before = w.file_text();
    let mv = |path: &str| {
        ops::move_root(
            &w.ctx,
            Caller::Local,
            HomeRootMove { path: path.into() },
            &Lines::default(),
        )
    };
    for bad in ["", "relative/root", "~/../x", "/srv/a\nb"] {
        let e = mv(bad).unwrap_err();
        assert_eq!(
            (e.code, fields(&e)),
            (Code::Invalid, vec!["path".to_owned()]),
            "{bad:?}"
        );
    }
    assert_eq!(w.file_text(), before);
    // A `~` form expands; with no sandbox folder yet only the config
    // changes, and a session refuses before anything.
    w.running("stream-b");
    let e = mv("~/sandboxes").unwrap_err();
    assert_eq!(e.code, Code::SessionRunning);
    w.idle();
    let root = mv("~/sandboxes").unwrap();
    assert_eq!(root.path, w.user().join("sandboxes").to_str().unwrap());
    assert_eq!(w.cfg().app.sandbox_root, root.path);
    w.fake.finish();
}

#[test]
fn test_a_device_adopts_only_listed_folders() {
    covers!("F-SBX-01");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    for dir in ["stream-a", "steam-old", "zz-older"] {
        fs::create_dir_all(w.homes().join(dir)).unwrap();
    }
    symlink(w.root.join("home"), w.homes().join("link")).unwrap();
    let listed = ops::adoptable(&w.ctx, device()).unwrap();
    assert_eq!(listed.root, w.homes().to_str().unwrap());
    let names: Vec<&str> = listed.folders.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["steam-old", "zz-older"]);
    let path = listed.folders[0].path.clone();
    let found = ops::adopt_check(&w.ctx, device(), AdoptCheck { path: path.clone() }).unwrap();
    assert_eq!(found.path, path);
    // Another spelling of a listed folder, or any other folder, is
    // forbidden for a device; the local caller names any absolute path.
    let elsewhere = w.root.join("srv/old");
    fs::create_dir_all(&elsewhere).unwrap();
    for other in [format!("{path}/"), elsewhere.to_str().unwrap().to_owned()] {
        let e = ops::adopt_check(
            &w.ctx,
            device(),
            AdoptCheck {
                path: other.clone(),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, Code::Forbidden);
        assert_eq!(e.extra["path"], json!(other));
        let e = ops::add(
            &w.ctx,
            device(),
            new(json!({"name": "stream-b", "home": other})),
        )
        .unwrap_err();
        assert_eq!(e.code, Code::Forbidden);
    }
    let local = AdoptCheck {
        path: elsewhere.to_str().unwrap().into(),
    };
    assert!(ops::adopt_check(&w.ctx, Caller::Local, local).is_ok());
    let row = ops::add(
        &w.ctx,
        device(),
        new(json!({"name": "stream-b", "home": path})),
    )
    .unwrap();
    assert_eq!(row.home, "steam-old");
    w.fake.finish();
}

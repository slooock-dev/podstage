//! Sandboxes: overlay keys, adoption, rename, the root move and the port
//! blocks; the guards are in `sandboxes_guards.rs`. podman never runs: a
//! scripted runner answers in its place, and a scripted `/proc` holds no
//! Steam unless a test adds one.

#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "support/podman.rs"]
mod fixtures;
// The recordings' VDF helpers serve other test crates.
#[allow(dead_code)]
#[path = "support/recordings.rs"]
mod recordings;
#[path = "support/sandbox_world.rs"]
mod sandbox_world;
#[path = "support/steam_fixture.rs"]
mod steam_fixture;
mod support;

#[path = "sandboxes/planted.rs"]
mod planted;
#[path = "sandboxes/port_choice.rs"]
mod port_choice;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::config;
use podstage_core::ops::sandboxes as ops;
use podstage_core::paths::{self, Paths};
use podstage_core::run::{Caller, Ctx};
use podstage_core::sandbox::{self, adopt, overlay};
use podstage_proto::api::{LoginState, SandboxNew};
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;
use recordings::{golden, json};
use sandbox_world::{Lines, World, put, tree, world};
use serde_json::json;
use steam_fixture::{ID_A, login_file, loginusers, user};

fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

fn new(value: serde_json::Value) -> SandboxNew {
    serde_json::from_value(value).unwrap()
}

fn fields(e: &podstage_core::error::Error) -> Vec<String> {
    e.extra
        .get("fields")
        .and_then(|f| f.as_object())
        .map(|f| f.keys().cloned().collect())
        .unwrap_or_default()
}

/// The overlay storage folder of the sandbox HOME `home`.
fn storage(w: &World, home: &Path) -> PathBuf {
    overlay::root(&w.ctx, home)
}

#[test]
fn test_overlay_keys_match_the_recordings() {
    covers!("R-CFG-16", "F-CFG-11");
    let case = golden().join("overlay_keys/table");
    let args = json(&case.join("input/args.json"));
    let want = json(&case.join("expected/result.json"));
    let mut paths = Paths::under(Path::new("/fix/unused"));
    paths.data_dir = PathBuf::from(args["data_dir"].as_str().unwrap());
    let ctx = Ctx::system(paths);
    let rows = args["rows"].as_array().unwrap();
    let want = want.as_array().unwrap();
    assert_eq!(rows.len(), want.len());
    assert!(
        rows.len() >= 40,
        "every pair of five homes and eight libraries"
    );
    for (row, want) in rows.iter().zip(want) {
        let home = Path::new(row["home"].as_str().unwrap());
        let library = Path::new(row["library"].as_str().unwrap());
        let dirs = overlay::dirs(&ctx, home, library);
        let s = |p: &Path| p.to_str().unwrap().to_owned();
        assert_eq!(overlay::key(&paths::resolve(home)), want["key"], "{row}");
        assert_eq!(overlay::slot(library), want["slot"], "{row}");
        assert_eq!(s(&dirs.root), want["overlay_root"], "{row}");
        assert_eq!(s(&dirs.upper), want["upper"], "{row}");
        assert_eq!(s(&dirs.work), want["work"], "{row}");
    }
    // Pinned on its own: a changed formula orphans every sandbox's
    // overlay storage without a message.
    assert_eq!(
        overlay::key(Path::new("/fix/sessions/stream-a")),
        "fd32c05bbb65"
    );
    // The key is the resolved HOME's: a link to a HOME has its key.
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().canonicalize().unwrap().join("stream-a");
    fs::create_dir(&target).unwrap();
    let link = target.with_file_name("stream-link");
    symlink(&target, &link).unwrap();
    let w = world();
    assert_eq!(storage(&w, &link), storage(&w, &target));
    assert_eq!(
        storage(&w, &target),
        w.data().join("overlays").join(overlay::key(&target))
    );
}

#[test]
fn test_adopt_refuses_host_home_system_paths_and_nested_homes() {
    covers!("F-SBX-01", "R-SBX-01");
    let w = world();
    let elsewhere = w.root.join("srv/stream-b");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(w.homes().join("stream-a/inner")).unwrap();
    w.sandboxes(&[
        ("stream-a", 47989, ""),
        ("stream-b", 48289, elsewhere.to_str().unwrap()),
    ]);
    let file = w.root.join("a-file");
    fs::write(&file, "x").unwrap();
    let free = w.homes().join("old-sandbox");
    fs::create_dir_all(&free).unwrap();
    let refused = |dir: &Path| {
        let e = adopt::check(&w.ctx, dir).expect_err(&dir.display().to_string());
        assert_eq!(e.code, Code::Invalid, "{}: {e}", dir.display());
        assert_eq!(fields(&e), ["path"], "{}", dir.display());
    };
    for dir in [
        // The user's home and every folder above it.
        w.user(),
        w.root.clone(),
        PathBuf::from("/"),
        // System trees and roots.
        PathBuf::from("/usr"),
        PathBuf::from("/usr/share"),
        PathBuf::from("/etc"),
        PathBuf::from("/home"),
        PathBuf::from("/var"),
        PathBuf::from("/proc/self"),
        // podstage's own folders, and the sandbox root itself.
        w.ctx.paths.config_dir.clone(),
        w.data(),
        w.data().join("overlays"),
        w.homes(),
        // A configured HOME, a folder inside one, a folder around one.
        w.homes().join("stream-a"),
        w.homes().join("stream-a/inner"),
        elsewhere.clone(),
        w.root.join("srv"),
        // A file, a missing folder, a relative path.
        file.clone(),
        w.root.join("missing"),
        PathBuf::from("homes/old-sandbox"),
    ] {
        refused(&dir);
    }
    // A link to a refused folder is refused for what it points to.
    let link = w.root.join("link-to-a");
    symlink(w.homes().join("stream-a"), &link).unwrap();
    refused(&link);
    // A folder of its own passes, below the root or elsewhere.
    let found = adopt::check(&w.ctx, &free).unwrap();
    assert_eq!(found.path, free.to_str().unwrap());
    let outside = w.root.join("srv/stream-old");
    fs::create_dir_all(&outside).unwrap();
    assert!(adopt::check(&w.ctx, &outside).is_ok());
    // Adding refuses the same folders, before anything is written.
    let before = w.file_text();
    let e = sandbox::add(
        &w.ctx,
        &new(json!({"name": "stream-c", "home": w.user().to_str().unwrap()})),
    )
    .unwrap_err();
    assert_eq!(
        (e.code, fields(&e)),
        (Code::Invalid, vec!["home".to_owned()])
    );
    assert_eq!(w.file_text(), before);
    w.fake.finish();
}

#[test]
fn test_adoption_changes_no_byte_in_the_folder() {
    covers!("F-SBX-01");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let old = w.root.join("srv/steam-old");
    let steam = old.join(".local/share/Steam");
    put(
        &login_file(&old),
        &String::from_utf8(loginusers(&[user(ID_A, "player", true)])).unwrap(),
    );
    for appid in ["480", "220"] {
        put(
            &steam.join(format!("steamapps/compatdata/{appid}/pfx/user.reg")),
            "WINE REGISTRY",
        );
    }
    put(&old.join(".cache/podstage/played.json"), "{}");
    symlink("/nonexistent/target", old.join("dangling")).unwrap();
    let before = tree(&old);

    let found = adopt::check(&w.ctx, &old).unwrap();
    assert_eq!(found.login, LoginState::LoggedIn);
    assert!(found.library);
    assert_eq!(found.prefixes, 2);
    let added = sandbox::add(
        &w.ctx,
        &new(json!({"name": "stream-c", "home": old.to_str().unwrap()})),
    )
    .unwrap();
    assert_eq!(added.home, old.to_str().unwrap());
    let cfg = w.cfg();
    let entry = cfg.sandboxes.iter().find(|s| s.name == sid("stream-c"));
    assert_eq!(cfg.home_dir(&w.ctx.paths, entry.unwrap()).unwrap(), old);
    assert_eq!(tree(&old), before, "adoption changed the folder");

    // A folder directly below the root is filed by its name and follows
    // a root move.
    let below = w.homes().join("steam-older");
    fs::create_dir_all(below.join(".local/share/Steam")).unwrap();
    let before = tree(&below);
    let added = sandbox::add(
        &w.ctx,
        &new(json!({"name": "stream-b", "home": below.to_str().unwrap()})),
    )
    .unwrap();
    assert_eq!(added.home, "steam-older");
    assert_eq!(tree(&below), before);
    w.fake.finish();
}

#[test]
fn test_a_read_never_creates_a_missing_home() {
    covers!("F-SBX-07", "F-SBX-06");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "~/sb")]);
    let a = w.homes().join("stream-a");
    let b = w.user().join("sb");
    let before = tree(&w.root);

    w.fake.expect(fixtures::PS, support::ran(0, "[]"));
    let list = ops::list(&w.ctx, Caller::Local).unwrap();
    assert_eq!(list.sandboxes.len(), 2);
    assert_eq!(list.sandboxes[0].home_dir, a.to_str().unwrap());
    assert_eq!(list.sandboxes[0].login, LoginState::None);
    assert_eq!(list.sandboxes[1].home_dir, b.to_str().unwrap());
    let sizes = ops::measure(&w.ctx, Caller::Local, &sid("stream-a"), &Lines::default()).unwrap();
    assert_eq!((sizes.home, sizes.overlay), (None, None));
    let _ = overlay::dirs(&w.ctx, &a, Path::new("/srv/lib/steamapps"));
    assert!(adopt::check(&w.ctx, &a).is_err());
    let listed = ops::adoptable(&w.ctx, Caller::Local).unwrap();
    assert!(listed.folders.is_empty());
    let free = sandbox::free_port_base(&w.ctx, &w.cfg());
    assert_eq!(free, Some(48589));

    assert_eq!(tree(&w.root), before, "a read created something");
    assert!(!a.exists() && !b.exists());
    w.fake.finish();
}

#[test]
fn test_rename_moves_overlay_storage_to_the_new_key() {
    covers!("R-SBX-02", "R-SBX-03");
    let w = world();
    let pinned = w.root.join("srv/pinned");
    w.sandboxes(&[
        ("stream-a", 47989, ""),
        ("stream-b", 48289, pinned.to_str().unwrap()),
    ]);
    let old = w.homes().join("stream-a");
    put(&old.join(".local/share/Steam/steamapps/x.acf"), "manifest");
    let old_store = storage(&w, &old);
    put(
        &old_store.join("lib-a-f6136cc4af/upper/update.bin"),
        "update",
    );
    put(&w.data().join("saves/stream-a/example-game/s.sav"), "save");
    put(&w.data().join("own/stream-a/example-game/abc-x.ini"), "own");
    // A prefix record names a path in the HOME.
    let record = w.data().join("games/example-game/backups.json");
    let in_home = old.join(".local/share/Steam/steamapps/compatdata/480");
    put(
        &record,
        &json!({ in_home.to_str().unwrap(): {"path": in_home.to_str().unwrap()} }).to_string(),
    );

    w.idle();
    let renamed = sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-c")).unwrap();
    assert_eq!(renamed.name, sid("stream-c"));
    assert_eq!((renamed.home.as_str(), renamed.port_base), ("", 47989));
    let new_home = w.homes().join("stream-c");
    assert!(!old.exists());
    assert_eq!(
        fs::read_to_string(new_home.join(".local/share/Steam/steamapps/x.acf")).unwrap(),
        "manifest"
    );
    let new_store = storage(&w, &new_home);
    assert_ne!(new_store, old_store);
    assert!(!old_store.exists(), "the old key keeps no storage");
    assert_eq!(
        fs::read_to_string(new_store.join("lib-a-f6136cc4af/upper/update.bin")).unwrap(),
        "update"
    );
    assert!(w.data().join("saves/stream-c/example-game/s.sav").exists());
    assert!(
        w.data()
            .join("own/stream-c/example-game/abc-x.ini")
            .exists()
    );
    assert!(!w.data().join("saves/stream-a").exists());
    let moved = new_home.join(".local/share/Steam/steamapps/compatdata/480");
    let text = fs::read_to_string(&record).unwrap();
    assert!(text.contains(moved.to_str().unwrap()), "{text}");
    assert!(!text.contains(in_home.to_str().unwrap()), "{text}");
    // Position in the file and every other key stay.
    let cfg = w.cfg();
    let names: Vec<&str> = cfg.sandboxes.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["stream-c", "stream-b"]);

    // A sandbox with a set home keeps its folder and its key.
    put(&pinned.join("keep"), "x");
    let pinned_store = storage(&w, &pinned);
    put(&pinned_store.join("slot/upper/f"), "x");
    w.idle();
    let renamed = sandbox::rename(&w.ctx, &sid("stream-b"), &sid("stream-a")).unwrap();
    assert_eq!(renamed.home, pinned.to_str().unwrap());
    assert!(pinned.join("keep").exists());
    assert!(pinned_store.join("slot/upper/f").exists());

    // Refused: a taken name, a folder of the new name, a vault of it, a
    // reserved name; nothing moves.
    fs::create_dir_all(w.homes().join("stream-x")).unwrap();
    fs::create_dir_all(w.data().join("saves/stream-y")).unwrap();
    for (to, why) in [
        ("stream-a", "taken"),
        ("stream-x", "folder"),
        ("stream-y", "vault"),
    ] {
        let e = sandbox::rename(&w.ctx, &sid("stream-c"), &sid(to)).unwrap_err();
        assert_eq!(
            (e.code, fields(&e)),
            (Code::Invalid, vec!["name".to_owned()]),
            "{why}: {e}"
        );
        assert!(new_home.exists() && new_store.exists(), "{why}");
    }
    let runtime: Sid = serde_json::from_value(json!("_runtime")).unwrap();
    let e = sandbox::rename(&w.ctx, &sid("stream-c"), &runtime).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    w.fake.finish();
}

#[test]
fn test_root_move_rekeys_every_sandbox_and_is_undone_on_failure() {
    covers!("R-CFG-15", "T-CFG-09");
    let w = world();
    let names = ["stream-a", "stream-b", "stream-c", "stream-d", "stream-e"];
    let entries: Vec<(&str, u16, &str)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (*n, 47989 + 300 * u16::try_from(i).unwrap(), ""))
        .collect();
    w.sandboxes(&entries);
    let old_root = w.homes();
    for n in names {
        put(&old_root.join(n).join("file"), n);
        put(&storage(&w, &old_root.join(n)).join("slot/upper/f"), n);
    }
    let target = w.root.join("srv/sandboxes");
    let before_old = tree(&old_root);
    let before_overlays = tree(&w.data().join("overlays"));
    let before_file = w.file_text();

    // A clash on one child moves none of the five and records nothing.
    put(&target.join("stream-c/other"), "not ours");
    w.idle();
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    assert_eq!(
        (e.code, fields(&e)),
        (Code::Invalid, vec!["path".to_owned()]),
        "{e}"
    );
    assert_eq!(tree(&old_root), before_old);
    assert_eq!(tree(&w.data().join("overlays")), before_overlays);
    assert_eq!(w.file_text(), before_file);
    fs::remove_dir_all(&target).unwrap();

    // A failure in the middle of the overlay moves is undone: every
    // sandbox stays usable at its old place.
    for n in [1, 3, 6, 8] {
        podstage_core::fsx::failpoint::arm(n);
        w.idle();
        let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
        podstage_core::fsx::failpoint::disarm();
        assert_eq!(e.code, Code::MoveFailed, "step {n}: {e}");
        assert_eq!(tree(&old_root), before_old, "step {n}");
        assert_eq!(
            tree(&w.data().join("overlays")),
            before_overlays,
            "step {n}"
        );
        assert_eq!(w.file_text(), before_file, "step {n}");
        assert!(!target.exists() || tree(&target).is_empty(), "step {n}");
    }

    // The move: every HOME and its overlay storage under the new key.
    w.idle();
    let lines = Lines::default();
    let moved = sandbox::move_root(&w.ctx, &target, &lines).unwrap();
    assert_eq!(moved, target);
    assert!(!old_root.exists());
    let cfg = w.cfg();
    assert_eq!(cfg.app.sandbox_root, target.to_str().unwrap());
    for s in &cfg.sandboxes {
        let home = cfg.home_dir(&w.ctx.paths, s).unwrap();
        assert_eq!(home, target.join(s.name.as_str()));
        assert_eq!(
            fs::read_to_string(home.join("file")).unwrap(),
            s.name.as_str()
        );
        let store = storage(&w, &home);
        assert_eq!(
            fs::read_to_string(store.join("slot/upper/f")).unwrap(),
            s.name.as_str()
        );
        assert!(!storage(&w, &old_root.join(s.name.as_str())).exists());
    }
    assert!(!lines.0.lock().unwrap().is_empty());

    // The same root again moves nothing; a root inside the old one is
    // refused.
    w.idle();
    assert_eq!(
        sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap(),
        target
    );
    w.idle();
    let e = sandbox::move_root(&w.ctx, &target.join("inner"), &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert!(target.join("stream-a/file").exists());
    w.fake.finish();
}

#[test]
fn test_adopt_check_lists_leftover_names() {
    covers!("F-SBX-01");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    for dir in [
        "saves/stream-a/example-game",
        "saves/stream-old/example-game",
        "saves/_shared/example-game",
        "own/stream-a/demo-racer",
        "own/stream-gone/demo-racer",
        "own/stream-old/demo-racer",
        "own/not a name/demo-racer",
    ] {
        fs::create_dir_all(w.data().join(dir)).unwrap();
    }
    put(&w.data().join("saves/stray-file"), "x");
    let old = w.root.join("srv/steam-old");
    fs::create_dir_all(&old).unwrap();
    let found = adopt::check(&w.ctx, &old).unwrap();
    assert_eq!(
        found.leftover_names,
        [sid("stream-gone"), sid("stream-old")]
    );
    assert_eq!(found.login, LoginState::None);
    assert!(!found.library);
    assert_eq!(found.prefixes, 0);
    w.fake.finish();
}

#[test]
fn test_port_base_allocation() {
    covers!("F-SBX-10", "T-SBX-01", "R-SBX-05");
    let w = world();
    w.config("");
    let add = |name: &str, base: Option<u16>| {
        let mut req = json!({"name": name});
        if let Some(base) = base {
            req["port_base"] = json!(base);
        }
        sandbox::add(&w.ctx, &new(req))
    };
    // Steps of 300 from 47989; a hand-set block at 48289 makes the next
    // automatic bases 47989 and then 48589.
    assert_eq!(add("stream-a", Some(48289)).unwrap().port_base, 48289);
    assert_eq!(add("stream-b", None).unwrap().port_base, 47989);
    assert_eq!(add("stream-c", None).unwrap().port_base, 48589);
    assert_eq!(sandbox::free_port_base(&w.ctx, &w.cfg()), Some(48889));
    // A base whose block holds the web port or overlaps another block, or
    // that lies outside 1024..=64000, is refused with its field.
    for base in [47805, 48290, 48289 + 211, 1023, 64001] {
        let e = add("stream-d", Some(base)).unwrap_err();
        assert_eq!(
            (e.code, fields(&e)),
            (Code::Invalid, vec!["port_base".to_owned()]),
            "{base}"
        );
    }
    // The web port in the next free block moves the pick past it.
    let mut cfg = w.cfg();
    cfg.web.port = 48889 + 111;
    assert_eq!(sandbox::free_port_base(&w.ctx, &cfg), Some(49189));
    // No block left on the grid: no base, and adding without one says so.
    let mut full = config::Config::default();
    for (i, base) in (47989..=64000).step_by(300).enumerate() {
        let name = sid(&format!("s{i}"));
        full.sandboxes.push(config::SandboxConfig::new(name, base));
    }
    assert_eq!(sandbox::free_port_base(&w.ctx, &full), None);
    w.fake.finish();
}

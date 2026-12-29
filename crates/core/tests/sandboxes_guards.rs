//! The guards of every change of a sandbox's folders: a running session
//! of the sandbox, a session of unknown owner, a runtime start, a silent
//! or missing podman, the sandbox's Steam open on the host and a host
//! login under way refuse before anything changes. podman never runs: a
//! scripted runner answers in its place.

#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "support/podman.rs"]
mod fixtures;
#[path = "support/sandbox_world.rs"]
mod sandbox_world;
mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;

use fake_procs::Proc;
use podstage_core::error::{Error, Result};
use podstage_core::ops::sandboxes as ops;
use podstage_core::run::Caller;
use podstage_core::sandbox::{self, overlay};
use podstage_core::steam::Fact;
use podstage_core::{lease, locks};
use podstage_proto::api::{SandboxDelete, SandboxPatch};
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;
use sandbox_world::{Lines, World, put, tree, world, world_with};
use serde_json::json;

fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

fn fields(e: &Error) -> Vec<String> {
    e.extra
        .get("fields")
        .and_then(|f| f.as_object())
        .map(|f| f.keys().cloned().collect())
        .unwrap_or_default()
}

/// Every entry under the world's root but the lock files a guarded call
/// leaves (under `data/runtime`, the config's `.lock`) and the stamps of
/// the folders that hold them.
fn files(w: &World) -> BTreeMap<PathBuf, String> {
    let mut t = tree(&w.root);
    t.retain(|p, _| {
        !p.starts_with("data/runtime")
            && !p.ends_with("podstage.toml.lock")
            && p != Path::new("data")
            && p != Path::new("config")
    });
    t
}

/// The overlay storage folder of the sandbox HOME `home`.
fn storage(w: &World, home: &Path) -> PathBuf {
    overlay::root(&w.ctx, home)
}

#[test]
fn test_delete_with_data_refuses_while_the_sandbox_runs() {
    covers!("F-SBX-04", "R-SBX-06");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
    let home = w.homes().join("stream-a");
    put(&home.join(".local/share/Steam/config/loginusers.vdf"), "x");
    put(&storage(&w, &home).join("slot/upper/f"), "x");
    let before = files(&w);

    w.running("stream-a");
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e}");
    assert_eq!(e.extra["sandboxes"], json!(["stream-a"]));
    assert_eq!(files(&w), before);

    // Another sandbox's session does not block it.
    w.running("stream-b");
    let done = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap();
    assert!(done.data_deleted);
    assert_eq!(done.home, home.to_str().unwrap());
    assert!(!home.exists());
    assert!(!storage(&w, &home).exists());
    let cfg = w.cfg();
    assert_eq!(cfg.sandboxes.len(), 1);
    assert_eq!(cfg.sandboxes[0].name, sid("stream-b"));
    w.fake.finish();
}

/// Every call that needs a stopped sandbox, each run once after `setup`
/// scripted podman; `(name, result code)`.
fn guarded(w: &World, setup: &dyn Fn(&World)) -> Vec<(&'static str, Code)> {
    let a = sid("stream-a");
    let run = |name: &'static str, f: &dyn Fn() -> Result<()>| {
        setup(w);
        (name, f().unwrap_err().code)
    };
    let target = w.root.join("srv/new-root");
    vec![
        run("require_stopped", &|| sandbox::require_stopped(&w.ctx, &a)),
        run("rename", &|| {
            sandbox::rename(&w.ctx, &a, &sid("stream-c")).map(drop)
        }),
        run("delete", &|| {
            sandbox::delete(&w.ctx, &a, false, &Lines::default()).map(drop)
        }),
        run("delete data", &|| {
            sandbox::delete(&w.ctx, &a, true, &Lines::default()).map(drop)
        }),
        run("check delete", &|| {
            sandbox::check_delete(&w.ctx, &a, true).map(drop)
        }),
        run("clear overlay", &|| {
            sandbox::clear_overlay(&w.ctx, &a, &Lines::default())
        }),
        run("patch steam", &|| {
            let p = SandboxPatch {
                steam: Some(false),
                ..SandboxPatch::default()
            };
            sandbox::patch(&w.ctx, &a, &p).map(drop)
        }),
        run("move root", &|| {
            sandbox::move_root(&w.ctx, &target, &Lines::default()).map(drop)
        }),
    ]
}

fn guarded_world() -> World {
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
    put(&w.homes().join("stream-a/file"), "x");
    put(&w.homes().join("stream-b/file"), "x");
    w
}

#[test]
fn test_every_guard_refuses_while_a_foreign_session_runs() {
    covers!("T-SBX-05", "R-SBX-02");
    let w = guarded_world();
    let before = files(&w);
    for (name, code) in guarded(&w, &|w| w.foreign()) {
        assert_eq!(code, Code::OtherSession, "{name}");
    }
    // The runtime session may mount any HOME: it refuses the same way.
    let runtime = |w: &World| {
        let row =
            fixtures::session_row("rt", "podstage-session-_runtime", "running", "_runtime", "");
        w.fake
            .expect(fixtures::PS, support::ran(0, &fixtures::ps_json(&[row])));
    };
    for (name, code) in guarded(&w, &runtime) {
        assert_eq!(code, Code::OtherSession, "{name}");
    }
    assert_eq!(files(&w), before);
    w.fake.finish();
}

#[test]
fn test_every_guard_refuses_while_the_runtime_session_starts() {
    covers!("R-SBX-02");
    let w = guarded_world();
    let before = files(&w);
    let (held, release) = (mpsc::channel(), mpsc::channel::<()>());
    let ctx = w.ctx.clone();
    let holder = thread::spawn(move || {
        let _lock = locks::sandbox(&ctx, &Sid::RUNTIME, locks::SESSION_WAIT).unwrap();
        held.0.send(()).unwrap();
        release.1.recv().unwrap();
    });
    held.1.recv().unwrap();
    // No container yet, so podman is not asked; the root move waits for
    // the global lock the start holds.
    for (name, code) in guarded(&w, &|_| {}) {
        let want = if name == "move root" {
            Code::Busy
        } else {
            Code::OtherSession
        };
        assert_eq!(code, want, "{name}");
    }
    release.0.send(()).unwrap();
    holder.join().unwrap();
    assert_eq!(files(&w), before);
    w.fake.finish();
}

#[test]
fn test_every_guard_refuses_when_podman_is_silent() {
    covers!("R-SBX-02");
    let w = guarded_world();
    let before = files(&w);
    for (name, code) in guarded(&w, &|w| w.silent()) {
        assert_eq!(code, Code::NoAnswer, "{name}");
    }
    // podman missing is no "nothing runs" either.
    let missing = |w: &World| {
        w.fake
            .expect(fixtures::PS, podstage_core::run::Outcome::NotFound)
    };
    for (name, code) in guarded(&w, &missing) {
        assert_eq!(code, Code::NoAnswer, "{name}");
    }
    assert_eq!(files(&w), before);
    w.fake.finish();
}

#[test]
fn test_delete_without_data_touches_no_folder() {
    covers!("F-SBX-04");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
    let home = w.homes().join("stream-a");
    put(&home.join("file"), "x");
    put(&storage(&w, &home).join("slot/upper/f"), "x");
    put(&w.data().join("saves/stream-a/g/s.sav"), "x");
    put(&w.data().join("own/stream-a/g/x.ini"), "x");
    let before = files(&w);

    w.idle();
    let done = ops::delete(
        &w.ctx,
        Caller::Local,
        &sid("stream-a"),
        SandboxDelete::default(),
        &Lines::default(),
    )
    .unwrap();
    assert!(!done.data_deleted);
    assert_eq!(done.name, sid("stream-a"));
    let config_file = PathBuf::from("config/podstage.toml");
    let strip = |mut t: BTreeMap<PathBuf, String>| {
        t.remove(&config_file);
        t
    };
    assert_eq!(strip(files(&w)), strip(before));
    assert_eq!(w.cfg().sandboxes.len(), 1);
    w.fake.finish();
}

#[test]
fn test_delete_with_data_refuses_a_shared_or_odd_folder() {
    covers!("R-SBX-06");
    let w = world();
    let homes = w.homes();
    let spelled = |rest: &str| format!("{}/{rest}", homes.display());
    w.sandboxes(&[
        ("stream-a", 47989, ""),
        ("stream-b", 48289, &spelled("x/../stream-a")),
        ("stream-c", 48589, &spelled("stream-a/inner")),
    ]);
    put(&homes.join("stream-a/inner/f"), "x");
    let before = files(&w);
    // One folder for two entries, in another spelling, or one inside the
    // other: neither deletes it with its data.
    for name in ["stream-a", "stream-b", "stream-c"] {
        w.idle();
        let e = sandbox::delete(&w.ctx, &sid(name), true, &Lines::default()).unwrap_err();
        assert_eq!(fields(&e), ["delete_data"], "{name}: {e}");
    }
    // Their overlay storage is one: a clear of either is refused.
    let e = sandbox::clear_overlay(&w.ctx, &sid("stream-b"), &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert_eq!(files(&w), before);
    w.fake.finish();

    // A `..` spelling that names the root itself.
    let w = world();
    let root_spelled = format!("{}/stream-d/..", w.homes().display());
    w.sandboxes(&[("stream-d", 47989, &root_spelled)]);
    put(&w.homes().join("other/f"), "x");
    w.idle();
    let e = sandbox::delete(&w.ctx, &sid("stream-d"), true, &Lines::default()).unwrap_err();
    assert_eq!(fields(&e), ["delete_data"], "{e}");
    assert!(w.homes().join("other/f").exists());
    w.fake.finish();
}

#[test]
fn test_delete_refuses_while_the_sandbox_steam_is_open() {
    covers!("R-SBX-06", "F-SBX-04");
    let ext = tempfile::tempdir().unwrap();
    let home = ext.path().canonicalize().unwrap().join("stream-a");
    let steam =
        Proc::new(500, &[b"/opt/steam/ubuntu12_32/steam"]).home(home.to_str().unwrap().as_bytes());
    let w = world_with(vec![steam]);
    w.sandboxes(&[("stream-a", 47989, home.to_str().unwrap())]);
    put(&home.join("file"), "x");
    for data in [false, true] {
        w.idle();
        let e = sandbox::delete(&w.ctx, &sid("stream-a"), data, &Lines::default()).unwrap_err();
        assert_eq!(e.code, Code::SandboxSteamOpen);
    }
    w.idle();
    let e = sandbox::clear_overlay(&w.ctx, &sid("stream-a"), &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamOpen);
    w.idle();
    let e = sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-c")).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamOpen);
    assert!(home.join("file").exists());
    assert_eq!(w.cfg().sandboxes.len(), 1);
    w.fake.finish();

    // The root move checks every sandbox it moves.
    let mut w = world();
    let home = w.homes().join("stream-b");
    let steam =
        Proc::new(501, &[b"/opt/steam/ubuntu12_32/steam"]).home(home.to_str().unwrap().as_bytes());
    w.ctx.procs = Arc::new(fake_procs::FakeProcs {
        procs: vec![steam],
        listing_fails: false,
    });
    w.sandboxes(&[("stream-b", 48289, "")]);
    put(&home.join("file"), "x");
    w.idle();
    let target = w.root.join("srv/new-root");
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
    assert!(home.join("file").exists() && !target.exists());
    w.fake.finish();
}

/// A host login of `name` took its lease, under the session lock as a
/// login does, and waits for its Steam.
fn login_waits(w: &World, name: &str) {
    let _lock = locks::sandbox(&w.ctx, &sid(name), locks::SESSION_WAIT).unwrap();
    lease::take(&w.ctx, &sid(name), Fact::No).unwrap();
}

/// The lease file of `name` cannot be used: it gates as a waiting lease.
fn lease_unusable(w: &World, name: &str) {
    put(&lease::path(&w.ctx, &sid(name)), "{");
}

/// `op` on stream-a refuses with `SandboxSteamOpen` and changes nothing
/// while a host login of stream-a waits and while its lease file cannot
/// be used; once the lease ended it runs.
fn refused_while_a_login_waits(w: &World, op: &dyn Fn() -> Result<()>) {
    for lease_of in [login_waits, lease_unusable] {
        lease_of(w, "stream-a");
        let before = files(w);
        w.idle();
        let e = op().unwrap_err();
        assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
        assert_eq!(files(w), before);
        lease::end(&w.ctx, &sid("stream-a"), None).unwrap();
    }
    w.idle();
    op().unwrap();
}

#[test]
fn test_a_waiting_host_login_blocks_a_delete_with_data() {
    covers!("R-SBX-06");
    let w = guarded_world();
    refused_while_a_login_waits(&w, &|| {
        sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).map(drop)
    });
    assert!(!w.homes().join("stream-a").exists());
    w.fake.finish();
}

#[test]
fn test_a_waiting_host_login_blocks_a_rename() {
    covers!("R-SBX-02");
    let w = guarded_world();
    refused_while_a_login_waits(&w, &|| {
        sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-c")).map(drop)
    });
    assert!(w.homes().join("stream-c/file").exists());
    w.fake.finish();
}

#[test]
fn test_a_waiting_host_login_blocks_an_overlay_clear() {
    covers!("R-SBX-08");
    let w = guarded_world();
    let storage = storage(&w, &w.homes().join("stream-a"));
    put(&storage.join("slot/upper/f"), "x");
    refused_while_a_login_waits(&w, &|| {
        sandbox::clear_overlay(&w.ctx, &sid("stream-a"), &Lines::default())
    });
    assert!(!storage.exists());
    w.fake.finish();
}

#[test]
fn test_a_waiting_host_login_blocks_a_root_move() {
    covers!("R-CFG-15");
    let w = guarded_world();
    let target = w.root.join("srv/new-root");
    refused_while_a_login_waits(&w, &|| {
        sandbox::move_root(&w.ctx, &target, &Lines::default()).map(drop)
    });
    assert!(target.join("stream-a/file").exists());
    w.fake.finish();
}

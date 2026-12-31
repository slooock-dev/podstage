//! The lists of the register following the sandboxes they name: rename,
//! delete, an add after a crash left a name behind, and each racing a
//! rights edit that holds the store lock.

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use podstage_core::auth::devices::{self, Device};
use podstage_core::auth::lock_wait;
use podstage_core::auth::rights::{self, Sandboxes};
use podstage_core::config;
use podstage_core::locks;
use podstage_core::ops::sandboxes as sandbox_ops;
use podstage_core::run::{Caller, Ctx};
use podstage_core::sandbox;
use podstage_proto::api::SandboxNew;
use podstage_testkit::{Lines, covers, wait};
use serde_json::{Value, json};

use super::sandbox_world::world;
use super::{as_device, only, rights_of, sid, sign_in};

fn store(ctx: &Ctx) -> PathBuf {
    ctx.paths.state_dir().join("web/devices.json")
}

/// Sets the list of device `d` in the store file as a rights edit saves
/// it, without the lock: the caller holds it.
fn write_list(ctx: &Ctx, d: &Device, names: &[&str]) {
    let mut doc: Value = serde_json::from_slice(&fs::read(store(ctx)).unwrap()).unwrap();
    let rows = doc["devices"].as_array_mut().unwrap();
    let row = rows
        .iter_mut()
        .find(|r| r["id"] == json!(d.id.as_str()))
        .unwrap();
    row["sandboxes"] = json!(names);
    fs::write(store(ctx), serde_json::to_vec(&doc).unwrap()).unwrap();
}

fn add(ctx: &Ctx, name: &str) -> Result<(), podstage_core::error::Error> {
    let req = serde_json::from_value::<SandboxNew>(json!({ "name": name })).unwrap();
    sandbox_ops::add(ctx, Caller::Local, req).map(|_| ())
}

#[test]
fn test_rename_and_remove_update_every_list() {
    covers!("F-DEV-04");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
    let ctx = &w.ctx;
    let (deck, _) = sign_in(ctx, "steamdeck");
    let (tablet, _) = sign_in(ctx, "tablet");
    let (all, _) = sign_in(ctx, "podstage");
    devices::set_sandboxes(ctx, deck.id.as_str(), only(&["stream-a", "stream-b"])).unwrap();
    devices::set_sandboxes(ctx, tablet.id.as_str(), only(&["stream-b"])).unwrap();

    w.idle();
    sandbox::rename(ctx, &sid("stream-b"), &sid("stream-c")).unwrap();
    assert_eq!(rights_of(ctx, &deck), only(&["stream-a", "stream-c"]));
    assert_eq!(rights_of(ctx, &tablet), only(&["stream-c"]));
    assert_eq!(rights_of(ctx, &all), Sandboxes::All);

    w.idle();
    sandbox::delete(ctx, &sid("stream-c"), false, &Lines::default()).unwrap();
    assert_eq!(rights_of(ctx, &deck), only(&["stream-a"]));
    // The last name gone, the list opens none, never every sandbox.
    assert_eq!(rights_of(ctx, &tablet), only(&[]));
    assert_eq!(rights_of(ctx, &all), Sandboxes::All);

    // A sandbox added later under a dropped name opens for no list.
    add(ctx, "stream-c").unwrap();
    for d in [&deck, &tablet] {
        assert!(!rights::may_open(ctx, &as_device(d), &sid("stream-c")).unwrap());
    }
    assert!(rights::may_open(ctx, &as_device(&all), &sid("stream-c")).unwrap());

    // A rename no list names writes no register.
    let before = fs::read(store(ctx)).unwrap();
    w.idle();
    sandbox::rename(ctx, &sid("stream-c"), &sid("stream-b")).unwrap();
    assert_eq!(fs::read(store(ctx)).unwrap(), before);
    w.fake.finish();
}

/// A rights edit that read the config before a rename or a delete of
/// `stream-b` committed saves `stream-b` after it; the rename or delete
/// follows it once the edit lets the store go.
#[test]
fn test_rights_edit_racing_a_rename_or_delete_keeps_no_stale_name() {
    covers!("F-DEV-04");
    for renamed in [false, true] {
        let w = world();
        w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
        let ctx = &w.ctx;
        let (deck, _) = sign_in(ctx, "steamdeck");
        devices::set_sandboxes(ctx, deck.id.as_str(), only(&["stream-a"])).unwrap();
        w.idle();
        let web = ctx.paths.state_dir().join("web");
        // It holds nothing: the op stops at the store lock until this test
        // takes the note.
        let (noted, reached) = mpsc::sync_channel(0);
        thread::scope(|s| {
            // Goes with a failure in here, which lets the op run on.
            let reached = reached;
            let op = s.spawn(move || {
                // The verdict waits on this test, not on the lock's 5 s.
                lock_wait::set(Some(wait::LIVENESS));
                lock_wait::note(Some(noted));
                if renamed {
                    sandbox::rename(ctx, &sid("stream-b"), &sid("stream-c")).map(drop)
                } else {
                    sandbox::delete(ctx, &sid("stream-b"), false, &Lines::default()).map(drop)
                }
            });
            let at_the_lock = || {
                let noted = reached.recv_timeout(wait::LIVENESS);
                noted.expect("the op reaches the store lock");
            };
            // The rename drops its new name from the lists before it starts.
            if renamed {
                at_the_lock();
            }
            wait::until("the config is written before the register", || {
                let cfg = config::load(ctx).unwrap();
                cfg.sandboxes.iter().all(|c| c.name.as_str() != "stream-b")
            });
            let edit = locks::file_lock(&web.join("auth.lock"), Duration::from_secs(5)).unwrap();
            at_the_lock();
            assert!(
                !op.is_finished(),
                "renamed {renamed}: the register was not waited for"
            );
            write_list(ctx, &deck, &["stream-a", "stream-b"]);
            drop(edit);
            op.join().unwrap().unwrap();
        });
        let want = if renamed {
            only(&["stream-a", "stream-c"])
        } else {
            only(&["stream-a"])
        };
        assert_eq!(rights_of(ctx, &deck), want, "renamed {renamed}");
        w.fake.finish();
    }
}

/// A name a crash left in a list (between a delete's config write and its
/// register write) never opens the sandbox added under it later; an add
/// refused because the name exists keeps every right to it.
#[test]
fn test_add_drops_its_name_from_every_list() {
    covers!("F-DEV-04");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let ctx = &w.ctx;
    let (deck, _) = sign_in(ctx, "steamdeck");
    let (all, _) = sign_in(ctx, "podstage");
    devices::set_sandboxes(ctx, deck.id.as_str(), only(&["stream-a"])).unwrap();
    write_list(ctx, &deck, &["stream-a", "stream-c"]);

    add(ctx, "stream-c").unwrap();
    assert_eq!(rights_of(ctx, &deck), only(&["stream-a"]));
    assert!(!rights::may_open(ctx, &as_device(&deck), &sid("stream-c")).unwrap());
    assert!(rights::may_open(ctx, &as_device(&all), &sid("stream-c")).unwrap());

    add(ctx, "stream-a").unwrap_err();
    assert_eq!(rights_of(ctx, &deck), only(&["stream-a"]));
    w.fake.finish();
}

/// As an add: a name a list still holds opens nothing once a sandbox takes
/// it by a rename.
#[test]
fn test_rename_drops_its_new_name_from_every_list() {
    covers!("F-DEV-04");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
    let ctx = &w.ctx;
    let (deck, _) = sign_in(ctx, "steamdeck");
    let (tablet, _) = sign_in(ctx, "tablet");
    devices::set_sandboxes(ctx, deck.id.as_str(), only(&["stream-a"])).unwrap();
    write_list(ctx, &deck, &["stream-a", "stream-c"]);
    devices::set_sandboxes(ctx, tablet.id.as_str(), only(&["stream-b"])).unwrap();
    write_list(ctx, &tablet, &["stream-b", "stream-c"]);

    w.idle();
    sandbox::rename(ctx, &sid("stream-b"), &sid("stream-c")).unwrap();
    assert_eq!(rights_of(ctx, &deck), only(&["stream-a"]));
    assert!(!rights::may_open(ctx, &as_device(&deck), &sid("stream-c")).unwrap());
    // The list that names the renamed sandbox follows it, once.
    assert_eq!(rights_of(ctx, &tablet), only(&["stream-c"]));
    w.fake.finish();
}

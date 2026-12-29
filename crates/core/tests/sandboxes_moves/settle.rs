//! What a later operation does with a root move record whose config write
//! answered an error after it took effect, or whose commit was cut short:
//! the copy sources go only where the config names the new root, the one
//! complete copy never goes, and a sandbox whose old copy still stands is
//! neither deleted nor renamed until the next root move finishes it.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use podstage_core::config;
use podstage_core::fsx::failpoint;
use podstage_core::run::Caller;
use podstage_core::sandbox::{self, hostlogin};
use podstage_proto::Code;
use podstage_proto::api::HostLoginPrepare;
use podstage_testkit::covers;

use super::{
    AfterCp, Lines, World, assert_moved, crowded, failed, put, ran, records, script_cp, sid,
};

/// Both derived HOMEs copied across file systems, in this order: stream-a,
/// then folder-b. `after_b` is what folder-b's copy arms.
fn copied(w: &World, target: &Path, after_b: AfterCp) {
    w.idle();
    script_cp(
        w,
        &w.homes().join("stream-a"),
        &target.join("stream-a"),
        ran(0, ""),
        AfterCp::Then(3, io::ErrorKind::CrossesDevices),
    );
    script_cp(
        w,
        &w.homes().join("folder-b"),
        &target.join("folder-b"),
        ran(0, ""),
        after_b,
    );
    failpoint::arm_as(1, io::ErrorKind::CrossesDevices);
}

/// A root move whose config write failed at the sync of its folder, after
/// its rename: the config names the new root, the record and every copy
/// source stay.
fn config_synced_late() -> (World, PathBuf) {
    let (w, target) = crowded();
    copied(&w, &target, AfterCp::Then(6, io::ErrorKind::Other));
    sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap();
    failpoint::disarm();
    assert_eq!(records(&w), ["root.json"]);
    w.fake.finish();
    (w, target)
}

fn set_root(w: &World, root: &Path) {
    let text = root.to_str().unwrap().to_owned();
    config::update(&w.ctx, |c| {
        c.app.sandbox_root.clone_from(&text);
        Ok(())
    })
    .unwrap();
}

#[test]
fn test_a_root_respelled_by_hand_still_finishes_the_move() {
    covers!("R-CFG-15", "T-CFG-09");
    let (w, target) = config_synced_late();
    // The root respelled by hand: another path to the same folder.
    let alias = w.root.join("alias");
    symlink(&target, &alias).unwrap();
    set_root(&w, &alias);
    w.idle();
    sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap();
    // Finished, never undone: undone, the copies would go and the config
    // would name a root without HOMEs.
    assert_moved(&w, &target);
    assert!(records(&w).is_empty(), "{:?}", records(&w));
    w.fake.finish();
}

#[test]
fn test_a_commit_cut_short_never_removes_the_copy() {
    covers!("R-CFG-15", "T-CFG-09");
    let (w, target) = crowded();
    put(&w.homes().join("folder-b/g"), "b2");
    copied(&w, &target, AfterCp::Then(0, io::ErrorKind::Other));
    // Killed while the commit removes folder-b's source: half of it gone.
    let source = w.homes().join("folder-b");
    failpoint::set_hook(move |name, path| {
        if name == "move commit" && path == source {
            fs::remove_file(source.join("f")).unwrap();
            panic!("killed");
        }
    });
    let run = catch_unwind(AssertUnwindSafe(|| {
        sandbox::move_root(&w.ctx, &target, &Lines::default())
    }));
    failpoint::disarm();
    assert!(run.is_err(), "the commit was not reached");
    assert_eq!(records(&w), ["root.json"]);
    w.fake.finish();
    // The root set back by hand: the record is refused, nothing removed.
    set_root(&w, &w.homes());
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e}");
    let again = format!("set the sandbox root to {} again", target.display());
    assert!(e.detail.contains(&again), "{e}");
    assert!(!e.detail.contains("remove"), "{e}");
    assert_eq!(fs::read_to_string(target.join("folder-b/f")).unwrap(), "b");
    assert_eq!(fs::read_to_string(target.join("folder-b/g")).unwrap(), "b2");
    assert_eq!(fs::read_to_string(target.join("stream-a/f")).unwrap(), "a");
    assert_eq!(records(&w), ["root.json"]);
    // With the root at the new place again, the next root move finishes it.
    set_root(&w, &target);
    w.idle();
    sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap();
    assert!(records(&w).is_empty(), "{:?}", records(&w));
    assert!(!w.homes().join("folder-b").exists());
    assert_eq!(fs::read_to_string(target.join("folder-b/g")).unwrap(), "b2");
    w.fake.finish();
}

#[test]
fn test_an_old_copy_left_blocks_delete_and_rename_until_the_root_move_finishes() {
    covers!("R-CFG-15", "R-SBX-02", "R-SBX-06");
    let (w, target) = config_synced_late();
    let before = w.cfg();
    // A delete with data would leave the old copy, Steam login and all,
    // with no record naming it; a rename would strand it.
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e}");
    assert!(e.detail.contains("move the sandbox root again"), "{e}");
    let e = sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-d")).unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e}");
    assert_eq!(w.cfg(), before);
    assert!(w.homes().join("stream-a/f").exists());
    assert!(target.join("stream-a/f").exists());
    // A host login is free, as a start is: the config names where the
    // HOME is.
    w.idle();
    assert_ne!(login(&w).err().map(|e| e.code), Some(Code::MoveUnfinished));
    // Once the root move finished, both run.
    w.idle();
    sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap();
    w.idle();
    sandbox::rename(&w.ctx, &sid("stream-a"), &sid("stream-d")).unwrap();
    w.fake.finish();
}

#[test]
fn test_a_foreign_file_in_the_moves_folder_blocks_nothing() {
    covers!("R-SBX-02", "R-SBX-06");
    let (w, _) = crowded();
    put(&w.ctx.paths.moves_dir().join("notes.json"), "{}");
    w.idle();
    assert_ne!(login(&w).err().map(|e| e.code), Some(Code::MoveUnfinished));
    // A record under a record's name that does not read still blocks.
    put(&w.ctx.paths.moves_dir().join("root.json"), "{}");
    let e = login(&w).unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e}");
}

/// The host login check of stream-a.
fn login(w: &World) -> podstage_core::error::Result<()> {
    let req = HostLoginPrepare::default();
    hostlogin::check(&w.ctx, &sid("stream-a"), &Caller::Local, &req).map(drop)
}

/// Gives the folder owner write again on drop, when it is still there: a
/// test that fails before the product removed it leaves a 0555 folder its
/// temporary root cannot remove.
struct Writable(PathBuf);

impl Drop for Writable {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, Permissions::from_mode(0o755));
    }
}

#[test]
fn test_a_partial_copy_with_a_read_only_folder_is_undone() {
    covers!("R-CFG-15", "T-CFG-09");
    let (w, target) = crowded();
    let _writable = Writable(target.join("stream-a/pfx/locked"));
    w.idle();
    script_cp(
        &w,
        &w.homes().join("stream-a"),
        &target.join("stream-a"),
        failed(1, "cp: no space left"),
        AfterCp::PartialLocked,
    );
    failpoint::arm_as(1, io::ErrorKind::CrossesDevices);
    let e = sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::MoveFailed, "{e}");
    // Left behind, the partial would refuse every retry: "the new root
    // holds an entry".
    assert!(!target.join("stream-a").exists());
    assert!(records(&w).is_empty(), "{:?}", records(&w));
    w.fake.finish();
}

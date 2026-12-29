//! The root move moves sandboxes, not a folder's content: only the HOMEs
//! the config derives from the old root move, each on its own, by rename
//! or across file systems (a rename that answers "crosses devices") by a
//! copy whose source goes at the commit. Every other entry of the old
//! root stays byte for byte, an undo leaves the old root as it was, and a
//! root at a desktop Steam folder is refused. podman never runs and `cp`
//! is scripted: the runner answers in their place, the test copies.

#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "support/podman.rs"]
mod fixtures;
#[path = "sandboxes_moves/rename.rs"]
mod rename;
#[path = "sandboxes_moves/resume.rs"]
mod resume;
#[path = "sandboxes_moves/root.rs"]
mod root;
#[path = "support/sandbox_world.rs"]
mod sandbox_world;
#[path = "sandboxes_moves/settle.rs"]
mod settle;
mod support;

use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use podstage_core::error::Error;
use podstage_core::fsx::failpoint;
use podstage_core::run::{Caller, Cmd, Outcome, Progress};
use podstage_core::sandbox::{self, hostlogin, overlay};
use podstage_proto::api::HostLoginPrepare;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;
use sandbox_world::{Lines, World, put, tree, world};
use support::{failed, ran};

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

/// A root with stream-a at `<root>/stream-a`, stream-b at `<root>/folder-b`
/// (both derived), stream-c pinned to `<root>/pinned`, and a foreign
/// folder, a file and a link beside them; stream-a with overlay storage.
/// Returns the world and the new root.
fn crowded() -> (World, PathBuf) {
    let w = world();
    let homes = w.homes();
    let pinned = homes.join("pinned");
    w.sandboxes(&[
        ("stream-a", 47989, ""),
        ("stream-b", 48289, "folder-b"),
        ("stream-c", 48589, pinned.to_str().unwrap()),
    ]);
    put(&homes.join("stream-a/f"), "a");
    put(&homes.join("folder-b/f"), "b");
    put(&pinned.join("f"), "c");
    put(&homes.join("foreign/deep/file"), "x");
    put(&homes.join("notes.txt"), "n");
    symlink("foreign", homes.join("to-foreign")).unwrap();
    put(
        &overlay::root(&w.ctx, &homes.join("stream-a")).join("slot/upper/u"),
        "u",
    );
    let target = w.root.join("srv/sandboxes");
    (w, target)
}

/// What the old root holds beside the derived HOMEs.
fn others(w: &World) -> BTreeMap<PathBuf, String> {
    let mut t = tree(&w.homes());
    t.retain(|p, _| !p.starts_with("stream-a") && !p.starts_with("folder-b"));
    t
}

/// The old root, the overlays and the new root.
fn state(w: &World, target: &Path) -> [BTreeMap<PathBuf, String>; 3] {
    [
        tree(&w.homes()),
        tree(&w.data().join("overlays")),
        tree(target),
    ]
}

/// The derived HOMEs are at the new root with their overlay storage, the
/// pinned one where it was, and nothing else came along.
fn assert_moved(w: &World, target: &Path) {
    let mut names: Vec<String> = fs::read_dir(target)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["folder-b", "stream-a"]);
    assert_eq!(fs::read_to_string(target.join("stream-a/f")).unwrap(), "a");
    assert_eq!(fs::read_to_string(target.join("folder-b/f")).unwrap(), "b");
    assert!(!w.homes().join("stream-a").exists() && !w.homes().join("folder-b").exists());
    assert!(
        overlay::root(&w.ctx, &target.join("stream-a"))
            .join("slot/upper/u")
            .exists()
    );
    let cfg = w.cfg();
    assert_eq!(cfg.app.sandbox_root, target.to_str().unwrap());
    let pinned = cfg.sandboxes.iter().find(|s| s.name == sid("stream-c"));
    assert_eq!(
        cfg.home_dir(&w.ctx.paths, pinned.unwrap()).unwrap(),
        w.homes().join("pinned")
    );
}

/// What a scripted `cp` does besides answering.
enum AfterCp {
    /// Copies, then arms the failpoint: the `n`-th step from there fails
    /// with `kind`.
    Then(u32, io::ErrorKind),
    /// Leaves a partial copy, as a failed cp does.
    Partial,
    /// Leaves a partial copy with a 0555 folder, as `cp -a` of a wine
    /// prefix does.
    PartialLocked,
}

/// `cp -a --reflink=auto -- <from> <to>`, answered with `outcome`.
fn script_cp(w: &World, from: &Path, to: &Path, outcome: Outcome, after: AfterCp) {
    let argv = [
        "cp",
        "-a",
        "--reflink=auto",
        "--",
        from.to_str().unwrap(),
        to.to_str().unwrap(),
    ];
    let (from, to) = (from.to_owned(), to.to_owned());
    w.fake
        .expect_with(&argv, outcome, move |_: &Cmd| match after {
            AfterCp::Then(n, kind) => {
                let done = Command::new("cp")
                    .arg("-a")
                    .arg(&from)
                    .arg(&to)
                    .status()
                    .unwrap();
                assert!(done.success());
                failpoint::arm_as(n, kind);
            }
            AfterCp::Partial => put(&to.join("part"), "x"),
            AfterCp::PartialLocked => {
                put(&to.join("pfx/locked/f"), "x");
                fs::set_permissions(to.join("pfx/locked"), Permissions::from_mode(0o555)).unwrap();
            }
        });
}

fn target_of(w: &World) -> PathBuf {
    w.root.join("srv/sandboxes")
}

/// The names of the move records left in the state folder.
fn records(w: &World) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(w.ctx.paths.moves_dir()) {
        Ok(dir) => dir
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

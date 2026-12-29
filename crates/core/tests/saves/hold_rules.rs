//! What the mirror and a run leave when they cannot finish a name: a temp
//! name taken by a folder or a name outside the sync, a target folder that
//! holds a name outside the sync on either side, and a pair whose scan
//! stopped part way. Each would otherwise remove a save that is outside
//! the sync, or one the agreed state still names, behind a plain log line.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use podstage_core::saves::engine::Ending;
use podstage_core::saves::mirror::{self, Held};
use podstage_testkit::covers;

use super::bench::{Bench, files, kind, link, put, said, synced, tree};

/// Gives a folder its mode back, so the temp dir can be removed.
struct Unlock(PathBuf);

impl Drop for Unlock {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// Takes all permission from `dir`; None when that locks nobody out
/// (root): the case cannot be built.
fn lock(dir: &Path) -> Option<Unlock> {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    let unlock = Unlock(dir.to_path_buf());
    fs::read_dir(dir).is_err().then_some(unlock)
}

/// A bench with a folder outside both sides for links to point at.
fn bench() -> (Bench, PathBuf) {
    let b = Bench::new(1);
    let outside = b.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    (b, outside)
}

#[test]
fn test_a_temp_name_taken_by_a_link_keeps_the_target_folder() {
    covers!("R-SAV-07", "T-SAV-06");
    // The source has a file where the target has a folder; the file's temp
    // name in the target is a link. The file is held, and the folder with
    // its entries (extras of the source, all of them) stays.
    let (b, outside) = bench();
    let (from, to) = (b.host(0), b.sandbox(0));
    put(&from, "p", "new");
    put(&to, "p/z.dat", "only copy");
    link(&to, "p.podstage-tmp", &outside);
    let out = mirror::mirror(&from, &to).unwrap();
    assert_eq!(out.not_written, [("p".to_owned(), Held::Temp)]);
    assert_eq!(files(&to).unwrap(), tree(&[("p/z.dat", "only copy")]));
    assert_eq!(kind(&to.join("p.podstage-tmp")), "link");
}

#[test]
fn test_a_temp_name_taken_by_a_folder_or_an_outside_name_holds_the_copy() {
    covers!("R-SAV-02", "R-SAV-07");
    // pre pushes host to sandbox. `p`: the host's folder became a file; the
    // sandbox's temp name `p.podstage-tmp` is a folder whose `w.dat` is a
    // link on the host, so outside on both sides. `q`: the host changed it;
    // the sandbox's temp name is a regular file, a link on the host.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1"), ("p/z.dat", "1"), ("q", "1")]);
    fs::remove_dir_all(b.host(0).join("p")).unwrap();
    put(&b.host(0), "p", "host file");
    put(&b.host(0), "q", "2");
    fs::create_dir(b.host(0).join("p.podstage-tmp")).unwrap();
    link(&b.host(0), "p.podstage-tmp/w.dat", &outside);
    link(&b.host(0), "q.podstage-tmp", &outside);
    put(&b.sandbox(0), "p.podstage-tmp/w.dat", "sandbox only");
    put(&b.sandbox(0), "q.podstage-tmp", "sandbox only");
    let pre = b.pre();
    assert_eq!(
        files(&b.sandbox(0)).unwrap(),
        tree(&[
            ("p.podstage-tmp/w.dat", "sandbox only"),
            ("p/z.dat", "1"),
            ("q", "1"),
            ("q.podstage-tmp", "sandbox only"),
            ("save.dat", "1"),
        ]),
        "{:?}",
        pre.lines
    );
    let held = "its temp name is a folder, or a symlink or special file on either side";
    assert_eq!(
        said(&pre),
        [
            "pair 0: skipped symlink or special file p.podstage-tmp/w.dat",
            "pair 0: skipped symlink or special file q.podstage-tmp",
            &format!("pair 0: not written, {held}: p"),
            &format!("pair 0: not written, {held}: q"),
            "pair 0: host changed, host -> sandbox",
        ]
    );
    // The held files are no agreed state: the next run finds both sides
    // new there, a conflict, never a delete.
    assert_eq!(b.agreed(0), ["save.dat"]);
    let next = b.pre();
    assert_eq!(said(&next)[2], "pair 0: conflict, both sides changed");
    assert_eq!(files(&b.sandbox(0)).unwrap()["p/z.dat"], "1");
    assert_eq!(files(&b.host(0)).unwrap()["p"], "host file");
}

#[test]
fn test_a_restored_file_keeps_a_folder_holding_a_name_outside_the_sync() {
    covers!("R-SAV-07");
    // A snapshot holds the sandbox's file `p`. Since then `p` became a
    // folder on both sides, and `p/l.dat` is a link on the host and the
    // sandbox's only copy of a regular file. Restoring the snapshot would
    // replace the folder by the file and delete `p/l.dat`.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1"), ("p", "old")]);
    put(&b.host(0), "save.dat", "2");
    b.pre();
    b.post(Ending::Returned);
    let snapshot = b
        .snapshots()
        .into_iter()
        .find(|n| n.ends_with("-sandbox-sync"))
        .unwrap();
    for side in [b.host(0), b.sandbox(0)] {
        fs::remove_file(side.join("p")).unwrap();
        fs::create_dir(side.join("p")).unwrap();
    }
    link(&b.host(0), "p/l.dat", &outside);
    put(&b.sandbox(0), "p/l.dat", "only copy");
    let out = b.restore(&snapshot).unwrap();
    assert_eq!(
        files(&b.sandbox(0)).unwrap(),
        tree(&[("p/l.dat", "only copy"), ("save.dat", "1")]),
        "{:?}",
        out.lines
    );
    assert_eq!(
        said(&out)[1],
        "pair 0: not written, the target is a folder holding a name that is a symlink or special file on either side: p"
    );
}

/// The pair synced with `d/x.dat` and `u/y.dat`; then the sandbox's `d`
/// became a link and `u` on side `locked` lost all permission. The pre
/// that leaves the pair out must drop `d/x.dat` from the agreed state:
/// kept, it reads as deleted on the sandbox once the link goes, and post
/// deletes the host's only copy.
fn left_out_with_a_link(locked: fn(&Bench) -> PathBuf) {
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1"), ("d/x.dat", "1"), ("u/y.dat", "1")]);
    fs::remove_dir_all(b.sandbox(0).join("d")).unwrap();
    link(&b.sandbox(0), "d", &outside);
    let unlock = lock(&locked(&b).join("u"));
    if unlock.is_none() {
        return; // root: the mode locks nobody out, the case cannot be built
    }
    let pre = b.pre();
    assert_eq!(pre.left_out, [0]);
    assert_eq!(
        said(&pre)[0],
        "pair 0: forgot the agreed files at or below d"
    );
    assert!(said(&pre)[1].starts_with("pair 0: left out, cannot read "));
    assert_eq!(b.agreed(0), ["save.dat", "u/y.dat"], "{:?}", pre.lines);
    drop(unlock);
    fs::remove_file(b.sandbox(0).join("d")).unwrap();
    let post = b.post(Ending::Returned);
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("d/x.dat", "1"), ("save.dat", "1"), ("u/y.dat", "1")]),
        "{:?}",
        post.lines
    );
    assert_eq!(said(&post), ["pair 0: sandbox unchanged, host changed"]);
}

#[test]
fn test_a_pair_left_out_keeps_the_names_its_other_side_showed_outside() {
    covers!("R-SAV-01", "R-SAV-33");
    left_out_with_a_link(|b| b.host(0));
}

#[test]
fn test_a_pair_left_out_keeps_the_names_its_partial_scan_showed_outside() {
    covers!("R-SAV-01", "R-SAV-33");
    // `d` sorts before `u`: the sandbox's walk meets the link, then fails.
    left_out_with_a_link(|b| b.sandbox(0));
}

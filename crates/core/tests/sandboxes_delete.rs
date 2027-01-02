//! The removals: delete with data and the overlay clear, with the user
//! namespace when the user cannot remove a file, the messages when files
//! stay, and the checks right before each removal that no link was
//! swapped in above the HOME. podman never runs: a scripted runner
//! answers in its place.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use podstage_core::fsx::failpoint;
use podstage_core::ops::sandboxes as ops;
use podstage_core::run::{Caller, Progress};
use podstage_core::sandbox::{self, overlay};
use podstage_proto::Code;
use podstage_proto::api::SandboxDelete;
use podstage_testkit::fake_run::ran;
use podstage_testkit::{Chmod, Lines, covers, fields, sid};

use crate::sandbox_world::{put, world};

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn unshare(path: &Path) -> [String; 7] {
    [
        "podman",
        "unshare",
        "rm",
        "-rf",
        "--one-file-system",
        "--",
        path.to_str().unwrap(),
    ]
    .map(str::to_owned)
}

fn argv(a: &[String; 7]) -> Vec<&str> {
    a.iter().map(String::as_str).collect()
}

/// An update the sandbox's Steam loaded goes with the storage. A manifest
/// that still names its version would pass the host's files off as new.
#[test]
fn test_clear_overlay_forgets_the_versions_that_went_with_it() {
    covers!("F-SBX-05");
    let w = world();
    w.sandboxes(&[
        ("stream-a", 47989, ""),
        ("stream-b", 48289, "library_rw = true"),
    ]);
    for (name, stays) in [("stream-a", false), ("stream-b", true)] {
        let home = w.homes().join(name);
        let at = home.join(".local/share/Steam/steamapps");
        let says = |appid: u32, dir: &str| {
            let text = format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{dir}\"\n\
                 \t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"{dir}\"\n}}\n"
            );
            put(at.join(format!("appmanifest_{appid}.acf")), &text);
        };
        says(1001, "Shared");
        says(1002, "Own");
        fs::create_dir_all(at.join("common/Own")).unwrap();
        symlink("/games/common/Shared", at.join("common/Shared")).unwrap();
        put(overlay::root(&w.ctx, &home).join("slot/upper/f"), "x");
        w.idle();
        sandbox::clear_overlay(&w.ctx, &sid(name), &Lines::default()).unwrap();
        assert_eq!(at.join("appmanifest_1001.acf").exists(), stays, "{name}");
        assert!(at.join("appmanifest_1002.acf").exists(), "its own stays");
    }
}

#[test]
fn test_clear_overlay_removes_the_storage_and_fails_loudly() {
    covers!("F-SBX-05", "R-SBX-08");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let home = w.homes().join("stream-a");
    put(home.join("file"), "x");
    let storage = overlay::root(&w.ctx, &home);
    put(storage.join("slot/upper/f"), "x");
    w.idle();
    ops::clear_overlay(&w.ctx, Caller::Local, &sid("stream-a"), &Lines::default()).unwrap();
    assert!(!storage.exists());
    assert!(home.join("file").exists(), "the HOME stays");

    // A part the user cannot remove goes through the user namespace; when
    // it stays, the clear fails and names the sandbox, not the storage
    // path.
    let locked = storage.join("slot/work");
    put(locked.join("work/f"), "x");
    let _closed = Chmod::set(&locked, 0o555);
    w.idle();
    let call = unshare(&storage);
    w.fake.expect(&argv(&call), ran(1, ""));
    let e = sandbox::clear_overlay(&w.ctx, &sid("stream-a"), &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::DeleteFailed);
    assert!(
        e.detail
            .starts_with("the overlay storage of sandbox stream-a is left: "),
        "{e}"
    );
    assert!(!e.detail.contains(storage.to_str().unwrap()), "{e}");
    assert!(storage.exists());
    w.idle();
    let gone = storage.clone();
    w.fake.expect_with(&argv(&call), ran(0, ""), move |_| {
        chmod(&gone.join("slot/work"), 0o755);
        fs::remove_dir_all(&gone).unwrap();
    });
    sandbox::clear_overlay(&w.ctx, &sid("stream-a"), &Lines::default()).unwrap();
    assert!(!storage.exists());
    w.fake.finish();
}

#[test]
fn test_delete_falls_back_to_the_user_namespace_and_fails_loudly() {
    covers!("R-SBX-07", "R-SBX-06");
    let w = world();
    // The root is set through a link: the sandbox row shows the HOME in
    // that spelling, and so does every message.
    let link_root = w.root.join("srv/link-root");
    fs::create_dir_all(w.homes()).unwrap();
    fs::create_dir_all(link_root.parent().unwrap()).unwrap();
    symlink(w.homes(), &link_root).unwrap();
    let outside = w.root.join("srv/stream-x");
    w.config(&format!(
        "[app]\nsandbox_root = {:?}\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\nhome = \"link-b\"\n\
         [[sandbox]]\nname = \"stream-c\"\nport_base = 48589\nhome = {:?}\n",
        link_root.to_str().unwrap(),
        outside.to_str().unwrap()
    ));
    let home = w.homes().join("stream-a");
    let locked = home.join("sub-uid");
    put(locked.join("f"), "x");
    let _closed = Chmod::set(&locked, 0o555);
    let shown = link_root.join("stream-a");
    let shown = shown.to_str().unwrap();
    let resolved = home.to_str().unwrap();

    // podman unshare cannot remove it either: it fails, names the folder
    // left and why, and keeps the entry. No root step is named.
    w.idle();
    let call = unshare(&home);
    w.fake.expect(&argv(&call), ran(1, ""));
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::DeleteFailed, "{e}");
    assert!(
        e.detail.starts_with(&format!(
            "{shown} is left: files in it belong to another user"
        )),
        "{e}"
    );
    assert!(!e.detail.contains(resolved), "{e}");
    assert!(!e.detail.contains("rm -rf"), "{e}");
    assert!(e.extra.get("root_command").is_none());
    assert!(
        w.cfg().sandboxes.iter().any(|s| s.name == sid("stream-a")),
        "kept"
    );

    // Another I/O error raises with its reason and runs nothing else.
    failpoint::arm(1);
    w.idle();
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::DeleteFailed);
    assert!(
        e.detail
            .starts_with(&format!("cannot delete {shown}: failpoint")),
        "{e}"
    );

    // The user namespace removes it: deleted, entry gone; the job log
    // names the removal and the second try.
    w.idle();
    let gone = home.clone();
    w.fake.expect_with(&argv(&call), ran(0, ""), move |_| {
        chmod(&gone.join("sub-uid"), 0o755);
        fs::remove_dir_all(&gone).unwrap();
    });
    let lines = Lines::default();
    let done = sandbox::delete(&w.ctx, &sid("stream-a"), true, &lines).unwrap();
    assert!(done.data_deleted && !home.exists());
    assert_eq!(done.home, shown);
    assert_eq!(
        *lines.0.lock().unwrap(),
        [
            "deleting the folder of stream-a",
            "files of another user stay in the folder of stream-a; removing them in the user \
             namespace"
        ]
    );

    // A HOME that is a link, or one outside the root, is not deleted with
    // its data; the link's target stays, and the job log stays empty.
    let target = w.homes().join("stream-a-real");
    put(target.join("keep"), "x");
    symlink(&target, w.homes().join("link-b")).unwrap();
    put(outside.join("keep"), "x");
    for name in ["stream-b", "stream-c"] {
        w.idle();
        let lines = Lines::default();
        let e = sandbox::delete(&w.ctx, &sid(name), true, &lines).unwrap_err();
        assert_eq!(
            (e.code, fields(&e)),
            (Code::Invalid, vec!["delete_data".to_owned()]),
            "{name}"
        );
        assert!(lines.0.lock().unwrap().is_empty());
    }
    assert!(target.join("keep").exists() && outside.join("keep").exists());
    w.fake.finish();
}

#[test]
fn test_a_failed_entry_removal_after_the_data_says_so() {
    covers!("R-SBX-07");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let home = w.homes().join("stream-a");
    put(home.join("f"), "x");
    // Step 1 removes the folder, step 2 is the config write.
    failpoint::arm(2);
    w.idle();
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::Internal, "the write's own code: {e}");
    assert!(
        e.detail.contains(
            "the folder of sandbox stream-a is removed, its entry is kept: delete it again"
        ),
        "{e}"
    );
    assert!(!home.exists());
    assert_eq!(w.cfg().sandboxes.len(), 1);
    // Again: the folder is gone, the entry goes.
    w.idle();
    sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap();
    assert!(w.cfg().sandboxes.is_empty());
    w.fake.finish();
}

/// Moves the root `homes` aside and puts a link to `elsewhere` in its
/// place: what another process could do between a delete's checks and its
/// removal.
fn swap(homes: &Path, elsewhere: &Path) {
    fs::rename(homes, homes.with_file_name("homes-moved")).unwrap();
    symlink(elsewhere, homes).unwrap();
}

/// Swaps when it hears a line that starts with `at`.
struct SwapAt {
    at: &'static str,
    homes: PathBuf,
    elsewhere: PathBuf,
}

impl Progress for SwapAt {
    fn step(&self, line: &str) {
        if !self.at.is_empty() && line.starts_with(self.at) {
            swap(&self.homes, &self.elsewhere);
        }
    }
}

#[test]
fn test_a_link_swapped_in_above_the_home_stops_the_delete() {
    covers!("R-SBX-06", "R-SBX-07");
    // The swap comes before the removals start, while the overlay storage
    // goes (its removal in the user namespace), or once the HOME's own
    // removal met files of another user.
    for case in ["start", "storage", "namespace"] {
        let w = world();
        w.sandboxes(&[("stream-a", 47989, "")]);
        let homes = w.homes();
        put(homes.join("stream-a/f"), "mine");
        let elsewhere = w.root.join("srv/elsewhere");
        put(elsewhere.join("stream-a/keep"), "not ours");
        let mut progress = SwapAt {
            at: "",
            homes: homes.clone(),
            elsewhere: elsewhere.clone(),
        };
        let storage = overlay::root(&w.ctx, &homes.join("stream-a"));
        w.idle();
        let mut _closed = None;
        match case {
            "start" => {
                // Refused before anything goes: the overlay storage too.
                put(storage.join("slot/upper/u"), "u");
                progress.at = "deleting the folder of stream-a";
            }
            "storage" => {
                put(storage.join("slot/work/work/f"), "x");
                _closed = Some(Chmod::set(&storage.join("slot/work"), 0o555));
                let (h, e, s) = (homes.clone(), elsewhere.clone(), storage.clone());
                w.fake
                    .expect_with(&argv(&unshare(&storage)), ran(0, ""), move |_| {
                        chmod(&s.join("slot/work"), 0o755);
                        fs::remove_dir_all(&s).unwrap();
                        swap(&h, &e);
                    });
            }
            _ => {
                failpoint::arm_as(1, io::ErrorKind::PermissionDenied);
                progress.at = "files of another user stay";
            }
        }
        let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &progress).unwrap_err();
        failpoint::disarm();
        assert_eq!(e.code, Code::DeleteFailed, "{case}: {e}");
        assert!(
            e.detail.contains("changed since it was checked"),
            "{case}: {e}"
        );
        // The link's target and the HOME moved aside keep every file; no
        // removal in the user namespace ran on either.
        assert_eq!(
            fs::read_to_string(elsewhere.join("stream-a/keep")).unwrap(),
            "not ours",
            "{case}"
        );
        assert_eq!(
            fs::read_to_string(w.data().join("homes-moved/stream-a/f")).unwrap(),
            "mine",
            "{case}"
        );
        assert_eq!(w.cfg().sandboxes.len(), 1, "{case}: the entry stays");
        if case == "start" {
            assert!(storage.join("slot/upper/u").exists());
        }
        w.fake.finish();
    }
}

#[test]
fn test_delete_with_data_refuses_a_home_that_holds_a_mount() {
    covers!("R-SBX-06", "R-SBX-07");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let home = w.homes().join("stream-a");
    let drive = home.join("Games");
    put(home.join("a-first/f"), "x");
    put(drive.join("library/game.dat"), "game");
    let untouched = |why: &str| {
        assert_eq!(
            fs::read_to_string(drive.join("library/game.dat")).unwrap(),
            "game",
            "{why}"
        );
        assert_eq!(w.cfg().sandboxes.len(), 1, "{why}: the entry stays");
    };
    // The mount table names a drive below the HOME: refused before the
    // first unlink, with the check before the job and the delete alike.
    failpoint::mount_table(&format!(
        "36 35 98:0 / {} rw - ext4 /dev/sdb1 rw\n",
        drive.to_str().unwrap()
    ));
    let req = SandboxDelete { delete_data: true };
    w.idle();
    let e = ops::check_delete(&w.ctx, Caller::Local, &sid("stream-a"), &req).unwrap_err();
    assert_eq!(fields(&e), ["delete_data"], "{e}");
    w.idle();
    let lines = Lines::default();
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &lines).unwrap_err();
    assert_eq!(
        (e.code, fields(&e)),
        (Code::Invalid, vec!["delete_data".to_owned()]),
        "{e}"
    );
    assert!(e.detail.contains("must not hold a mount point"), "{e}");
    assert!(lines.0.lock().unwrap().is_empty());
    assert!(home.join("a-first/f").exists(), "nothing was removed");
    untouched("in the table");
    // A file system the table does not name (another device below the
    // HOME): the removal stops at it, the delete fails and keeps the entry.
    failpoint::disarm();
    failpoint::device(&drive, u64::MAX);
    w.idle();
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::DeleteFailed, "{e}");
    assert!(
        e.detail
            .contains("is a mount point or lies on another file system"),
        "{e}"
    );
    untouched("on another device");
    w.fake.finish();
}

#[test]
fn test_overlay_storage_on_another_file_system_is_never_removed_in_the_namespace() {
    covers!("R-SBX-07", "R-SBX-08");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let home = w.homes().join("stream-a");
    let storage = overlay::root(&w.ctx, &home);
    let drive = storage.join("slot/upper/drive");
    put(drive.join("game.dat"), "game");
    // A file system below the storage: the removal stops at it, and
    // `podman unshare rm` (no call scripted) is never asked to go on.
    failpoint::device(&drive, u64::MAX);
    w.idle();
    let e = sandbox::clear_overlay(&w.ctx, &sid("stream-a"), &Lines::default()).unwrap_err();
    failpoint::disarm();
    assert_eq!(e.code, Code::DeleteFailed, "{e}");
    assert!(
        e.detail.contains("overlay storage of sandbox stream-a"),
        "{e}"
    );
    assert_eq!(fs::read_to_string(drive.join("game.dat")).unwrap(), "game");
    w.fake.finish();
}

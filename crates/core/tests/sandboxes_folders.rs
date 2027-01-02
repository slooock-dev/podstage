//! The folder rules through the operations: a sandbox root never holds
//! what a sandbox must not be (the host home, podstage's stores, the
//! system), a folder of a new sandbox's name is adopted under the
//! adoption rules, and no HOME is, lies in or holds the desktop Steam's
//! folders. podman never runs: a scripted runner answers in its place.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::error::Error;
use podstage_core::fsx::{self, failpoint};
use podstage_core::ops::sandboxes as ops;
use podstage_core::run::Caller;
use podstage_core::sandbox;
use podstage_core::steam::shared;
use podstage_proto::Code;
use podstage_proto::api::{AdoptCheck, HomeRootMove, SandboxNew};
use podstage_testkit::{Lines, covers, fields, sid};
use serde_json::json;

use crate::sandbox_world::{World, put, world};

fn new(value: serde_json::Value) -> SandboxNew {
    serde_json::from_value(value).unwrap()
}

fn move_root(w: &World, path: &str) -> podstage_core::error::Result<String> {
    ops::move_root(
        &w.ctx,
        Caller::Local,
        HomeRootMove { path: path.into() },
        &Lines::default(),
    )
    .map(|r| r.path)
}

/// A desktop Steam below the world's user home whose library list names
/// `<root>/drive/library`; returns that library, created.
fn desktop_steam(w: &World) -> PathBuf {
    let library = w.root.join("drive/library");
    fs::create_dir_all(library.join("steamapps")).unwrap();
    w.desktop_steam(&[&library]);
    library
}

#[test]
fn test_the_root_never_holds_what_a_sandbox_must_not_be() {
    covers!("R-SET-10", "R-CFG-15");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    put(w.homes().join("stream-a/f"), "x");
    put(w.data().join("saves/stream-a/g/s.sav"), "x");
    let before = w.file_text();
    let data = w.data().display().to_string();
    let config = w.ctx.paths.config_dir.display().to_string();
    let to_data = w.root.join("srv/to-data");
    fs::create_dir_all(to_data.parent().unwrap()).unwrap();
    symlink(w.data(), &to_data).unwrap();
    let to_data = to_data.display().to_string();
    // The data folder (a sandbox `saves` would be the vaults), a store in
    // it, either through a link, the config folder and the folder above
    // it and the data folder, the home (a sandbox named like a folder
    // there would be that folder), `/`, a folder drives mount in, a
    // folder the system empties, a system folder.
    for bad in [
        data.clone(),
        format!("{data}/saves"),
        to_data.clone(),
        format!("{to_data}/saves"),
        config.clone(),
        w.ctx
            .paths
            .config_dir
            .parent()
            .unwrap()
            .display()
            .to_string(),
        w.data().parent().unwrap().display().to_string(),
        "~".to_owned(),
        w.user().display().to_string(),
        "/".to_owned(),
        "/run/media".to_owned(),
        "/run/media/user1".to_owned(),
        "/mnt".to_owned(),
        "/tmp/sandboxes".to_owned(),
        "/var/lib/sandboxes".to_owned(),
    ] {
        // Refused before podman is asked.
        let e = move_root(&w, &bad).unwrap_err();
        assert_eq!(
            (e.code, fields(&e)),
            (Code::Invalid, vec!["path".to_owned()]),
            "{bad}: {e}"
        );
    }
    w.fake.finish();
    assert_eq!(w.file_text(), before);
    assert!(w.homes().join("stream-a/f").exists());

    // A file that sets such a root does not load, so no delete runs on it.
    for (root, name) in [(data.as_str(), "saves"), ("~", "home-folder")] {
        w.config(&format!(
            "[app]\nsandbox_root = {root:?}\n[[sandbox]]\nname = {name:?}\nport_base = 47989\n"
        ));
        let e = sandbox::delete(&w.ctx, &sid(name), true, &Lines::default()).unwrap_err();
        assert_eq!(e.code, Code::ConfigInvalid, "{root}: {e}");
    }
    assert!(w.data().join("saves/stream-a/g/s.sav").exists());

    // A HOME that passes every rule is deleted with its data.
    w.sandboxes(&[("stream-a", 47989, "")]);
    desktop_steam(&w);
    w.idle();
    let done = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap();
    assert!(done.data_deleted && !w.homes().join("stream-a").exists());
    w.fake.finish();
}

#[test]
fn test_a_folder_of_the_new_name_is_adopted_under_the_adoption_rules() {
    covers!("F-SBX-01", "R-SBX-01");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    fs::create_dir_all(w.homes()).unwrap();
    // A link of the name to the user's home, to the data folder's vaults,
    // or to another sandbox's HOME.
    fs::create_dir_all(w.data().join("saves")).unwrap();
    fs::create_dir_all(w.homes().join("stream-a")).unwrap();
    symlink(w.user(), w.homes().join("stream-b")).unwrap();
    symlink(w.data().join("saves"), w.homes().join("stream-c")).unwrap();
    symlink(w.homes().join("stream-a"), w.homes().join("stream-d")).unwrap();
    let before = w.file_text();
    for name in ["stream-b", "stream-c", "stream-d"] {
        let e = sandbox::add(&w.ctx, &new(json!({ "name": name }))).unwrap_err();
        assert_eq!(
            (e.code, fields(&e)),
            (Code::Invalid, vec!["name".to_owned()]),
            "{name}: {e}"
        );
    }
    assert_eq!(w.file_text(), before);
    // A real folder of the name is taken over as it is.
    put(w.homes().join("stream-e/keep"), "x");
    let added = sandbox::add(&w.ctx, &new(json!({ "name": "stream-e" }))).unwrap();
    assert_eq!(added.home, "");
    assert!(w.homes().join("stream-e/keep").exists());
    w.fake.finish();
}

#[test]
fn test_no_home_is_lies_in_or_holds_a_desktop_steam_folder() {
    covers!("F-SBX-01", "R-SBX-06", "R-SET-10");
    let w = world();
    let library = desktop_steam(&w);
    let steam = w.user().join(".local/share/Steam");
    w.sandboxes(&[("stream-a", 47989, "")]);
    let path = |p: &Path| p.to_str().unwrap().to_owned();
    // Adopted or checked: the library, a folder in it, the folder that
    // holds it, the Steam folder itself.
    let drive = library.parent().unwrap().to_owned();
    for dir in [library.clone(), library.join("sub"), drive, steam.clone()] {
        fs::create_dir_all(&dir).unwrap();
        let e =
            ops::adopt_check(&w.ctx, Caller::Local, AdoptCheck { path: path(&dir) }).unwrap_err();
        assert_eq!(fields(&e), ["path"], "{}: {e}", dir.display());
        let e = sandbox::add(
            &w.ctx,
            &new(json!({ "name": "stream-b", "home": path(&dir) })),
        )
        .unwrap_err();
        assert_eq!(fields(&e), ["home"], "{}: {e}", dir.display());
    }
    // A root move into the library.
    w.idle();
    let e = move_root(&w, &path(&library.join("sandboxes"))).unwrap_err();
    assert_eq!(fields(&e), ["path"], "{e}");
    w.fake.finish();
    // A root set in the library by hand: the delete keeps the folder.
    w.config(&format!(
        "[app]\nsandbox_root = {:?}\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n",
        path(&library.join("sandboxes"))
    ));
    put(library.join("sandboxes/stream-a/f"), "x");
    w.idle();
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err();
    assert_eq!(fields(&e), ["delete_data"], "{e}");
    assert!(library.join("sandboxes/stream-a/f").exists());
    w.fake.finish();

    // A list that cannot be read refuses with the read's code and names
    // the file's role, not its path.
    w.sandboxes(&[("stream-a", 47989, "")]);
    put(w.homes().join("stream-a/f"), "x");
    put(
        steam.join("steamapps/libraryfolders.vdf"),
        "\"libraryfolders\" {",
    );
    let outside = w.root.join("srv/stream-x");
    fs::create_dir_all(&outside).unwrap();
    let refusals = [
        ops::adopt_check(
            &w.ctx,
            Caller::Local,
            AdoptCheck {
                path: path(&outside),
            },
        )
        .unwrap_err(),
        sandbox::add(&w.ctx, &new(json!({ "name": "stream-b" }))).unwrap_err(),
        {
            w.idle();
            sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err()
        },
    ];
    for e in refusals {
        assert_eq!(e.code, Code::Invalid, "{e}");
        assert!(
            e.detail.contains("library list (libraryfolders.vdf)"),
            "{e}"
        );
        assert!(!e.detail.contains(steam.to_str().unwrap()), "{e}");
    }
    assert!(w.homes().join("stream-a/f").exists());
    w.fake.finish();
}

/// The host's own Steam library is no sandbox's folder: refused before a
/// root move copies anything, with a text of its own.
#[test]
fn test_no_home_is_lies_in_or_holds_the_shared_steam_library() {
    covers!("F-PRV-12", "F-SBX-01", "R-SET-10");
    let w = world();
    let drive = w.root.join("drive");
    let library = drive.join("steam");
    fs::create_dir_all(&drive).unwrap();
    shared::make(&library).unwrap();
    w.config(&format!(
        "[host]\nsteam_library = {:?}\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n",
        library.to_str().unwrap()
    ));
    let path = |p: &Path| p.to_str().unwrap().to_owned();
    for dir in [library.clone(), library.join("sub"), drive.clone()] {
        fs::create_dir_all(&dir).unwrap();
        let e =
            ops::adopt_check(&w.ctx, Caller::Local, AdoptCheck { path: path(&dir) }).unwrap_err();
        assert_eq!(fields(&e), ["path"], "{}: {e}", dir.display());
        assert!(e.detail.contains("host's own Steam library"), "{e}");
        let e = sandbox::add(
            &w.ctx,
            &new(json!({ "name": "stream-b", "home": path(&dir) })),
        )
        .unwrap_err();
        assert_eq!(fields(&e), ["home"], "{}: {e}", dir.display());
    }
    w.idle();
    let e = move_root(&w, &path(&library.join("sandboxes"))).unwrap_err();
    assert_eq!(fields(&e), ["path"], "{e}");
    assert!(!library.join("sandboxes").exists());
    w.fake.finish();
}

#[test]
fn test_no_home_taken_in_or_deleted_is_a_mount_point() {
    covers!("F-SBX-01", "R-SBX-06");
    // The comparison on real devices: `/proc` is a mount point, a folder
    // of the world and a missing one are not.
    let w = world();
    assert!(fsx::mount_point(Path::new("/proc")).unwrap());
    assert!(!fsx::mount_point(&w.root).unwrap());
    assert!(!fsx::mount_point(&w.root.join("missing")).unwrap());
    // A drive mounted at the folder to adopt, at a folder of a new
    // sandbox's name, and at a HOME to delete with its data: the test sets
    // their devices (`failpoint::device`), the parents keep theirs.
    w.sandboxes(&[("stream-a", 47989, "")]);
    let drive = w.root.join("srv/drive");
    let named = w.homes().join("stream-b");
    let home = w.homes().join("stream-a");
    put(home.join("f"), "x");
    for dir in [&drive, &named] {
        fs::create_dir_all(dir).unwrap();
    }
    for dir in [&drive, &named, &home] {
        failpoint::device(dir, u64::MAX);
    }
    let path = |p: &Path| p.to_str().unwrap().to_owned();
    let before = w.file_text();
    let mounted = |e: &Error, field: &str| {
        assert_eq!(fields(e), [field], "{e}");
        assert!(e.detail.contains("must not be a mount point"), "{e}");
    };
    let e = ops::adopt_check(&w.ctx, Caller::Local, AdoptCheck { path: path(&drive) });
    mounted(&e.unwrap_err(), "path");
    let e = sandbox::add(
        &w.ctx,
        &new(json!({ "name": "stream-c", "home": path(&drive) })),
    );
    mounted(&e.unwrap_err(), "home");
    let e = sandbox::add(&w.ctx, &new(json!({ "name": "stream-b" })));
    mounted(&e.unwrap_err(), "name");
    w.idle();
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default());
    mounted(&e.unwrap_err(), "delete_data");
    // A bind mount keeps its parent's device: the mount table names it.
    failpoint::disarm();
    failpoint::mount_table(&format!(
        "36 35 98:0 / {} rw - ext4 /dev/sda1 rw\n",
        path(&home)
    ));
    w.idle();
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default());
    mounted(&e.unwrap_err(), "delete_data");
    // A table that cannot be read counts as a mount point for a removal
    // and fails an intake.
    failpoint::mount_table_fails();
    w.idle();
    let e = sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap_err();
    assert_eq!(fields(&e), ["delete_data"], "{e}");
    assert!(e.detail.contains("counts as a mount point"), "{e}");
    let intake = [
        ops::adopt_check(&w.ctx, Caller::Local, AdoptCheck { path: path(&drive) }).unwrap_err(),
        sandbox::add(
            &w.ctx,
            &new(json!({ "name": "stream-c", "home": path(&drive) })),
        )
        .unwrap_err(),
    ];
    for e in intake {
        assert_eq!(e.code, Code::Internal, "{e}");
        assert!(e.detail.contains("mount point cannot be told"), "{e}");
    }
    assert_eq!(w.file_text(), before);
    assert!(home.join("f").exists());
    // Unmounted, the same delete runs.
    failpoint::disarm();
    w.idle();
    sandbox::delete(&w.ctx, &sid("stream-a"), true, &Lines::default()).unwrap();
    assert!(!home.exists());
    w.fake.finish();
}

#[test]
fn test_a_rename_moves_no_home_a_delete_would_keep() {
    covers!("R-SBX-03", "R-SBX-06");
    let w = world();
    let homes = w.homes();
    put(homes.join("stream-a/inner/f"), "a");
    let rename = |new: &str| sandbox::rename(&w.ctx, &sid("stream-a"), &sid(new));
    let refused = |new: &str, why: &str| {
        let e = rename(new).unwrap_err();
        assert_eq!(fields(&e), ["name"], "{new}: {e}");
        assert!(e.detail.contains(why), "{new}: {e}");
        assert!(homes.join("stream-a/inner/f").exists() && !homes.join(new).exists());
    };
    // Its folder holds another sandbox's HOME, which would move along.
    let inner = homes.join("stream-a/inner");
    w.sandboxes(&[
        ("stream-a", 47989, ""),
        ("stream-b", 48289, inner.to_str().unwrap()),
    ]);
    refused("stream-c", "HOME of sandbox stream-b");
    // Its folder holds a desktop Steam library, or the new one would.
    w.sandboxes(&[("stream-a", 47989, "")]);
    w.desktop_steam(&[&inner]);
    refused("stream-c", "desktop Steam");
    w.desktop_steam(&[&homes.join("stream-d/games")]);
    refused("stream-d", "desktop Steam");
    // Its folder is a mount point.
    w.desktop_steam(&[]);
    failpoint::device(&homes.join("stream-a"), u64::MAX);
    refused("stream-c", "mount point");
    failpoint::disarm();
    // Without any of them the folder follows the name.
    w.idle();
    rename("stream-c").unwrap();
    assert!(homes.join("stream-c/inner/f").exists());
    // Its folder is a link: moved by hand, a relative one would point
    // elsewhere. The link and its target stay.
    let real = w.root.join("srv/real-a");
    put(real.join("f"), "a");
    symlink("../../srv/real-a", homes.join("stream-a")).unwrap();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let e = rename("stream-e").unwrap_err();
    assert_eq!(fields(&e), ["name"], "{e}");
    assert!(
        e.detail
            .contains("the folder of sandbox stream-a is a link: move it by hand"),
        "{e}"
    );
    let link = fs::symlink_metadata(homes.join("stream-a")).unwrap();
    assert!(link.file_type().is_symlink());
    assert_eq!(fs::read_to_string(homes.join("stream-a/f")).unwrap(), "a");
    assert!(!homes.join("stream-e").exists());
    w.fake.finish();
}

#[test]
fn test_a_home_behind_a_dangling_link_clashes_in_both_spellings() {
    covers!("R-SBX-03");
    let w = world();
    let homes = w.homes();
    // stream-b's HOME is a link whose target is not there yet.
    let target = homes.join("later/stream-b");
    let link = homes.join("stream-b-link");
    fs::create_dir_all(&homes).unwrap();
    symlink(&target, &link).unwrap();
    w.sandboxes(&[
        ("stream-a", 47989, ""),
        ("stream-b", 48289, link.to_str().unwrap()),
    ]);
    let before = w.file_text();
    for home in [target.clone(), target.join("inner"), link.join("inner")] {
        let e = sandbox::add(
            &w.ctx,
            &new(json!({ "name": "stream-c", "home": home.to_str().unwrap() })),
        )
        .unwrap_err();
        assert!(
            e.detail.contains("HOME of sandbox stream-b"),
            "{}: {e}",
            home.display()
        );
    }
    assert_eq!(w.file_text(), before);
    assert!(!target.exists());
}

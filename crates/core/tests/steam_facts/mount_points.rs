//! How a library path the desktop lists reads: a library, or missing for
//! now. Steam's marker `libraryfolder.vdf` at a library's root tells a
//! mounted library without apps from what an unmounted disk leaves at its
//! mount point.

use std::cell::{Cell, RefCell};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::rc::Rc;

use podstage_core::fsx::failpoint;
use podstage_core::steam::libraries::{self, Libraries, Missing};
use podstage_testkit::{covers, put};

use super::unreadable::{Restore, lock_out, two_app_library};
use crate::steam_fixture::Fixture;

/// Steam's marker file of a library it added.
const MARKER: &str = "libraryfolder.vdf";
const MARKER_TEXT: &[u8] = b"\"libraryfolder\"\n{\n\t\"label\"\t\t\"\"\n}\n";

/// The install folders of the apps of `other`, read as a library.
fn apps_of(libs: &Libraries, other: &Path) -> Vec<String> {
    assert!(libs.missing.is_empty(), "{:?}", libs.missing);
    assert!(libs.unreadable.is_empty(), "{:?}", libs.unreadable);
    let lib = libs.folders.iter().find(|l| l.path == other);
    let lib = lib.unwrap_or_else(|| panic!("{} is not read", other.display()));
    lib.apps.iter().map(|a| a.installdir.clone()).collect()
}

/// `other` reads as missing for `why`.
fn missing(fx: &Fixture, other: &Path, why: &'static str) {
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert!(libs.folders.iter().all(|l| l.path != other), "{why}");
    let path = other.to_path_buf();
    assert_eq!(libs.missing, [Missing { path, why }]);
}

/// What an unmounted disk leaves at its mount point is a missing library,
/// not one that holds nothing: app manifests over an empty or absent
/// `steamapps/common`, or an empty `steamapps`. Without manifests an
/// empty `common` is a library whose apps were all uninstalled.
#[test]
fn test_empty_mount_point_is_a_missing_library() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let other = two_app_library(&fx);
    let steamapps = other.join("steamapps");
    let common = steamapps.join("common");
    fs::rename(&common, fx.root().join("disk-a")).unwrap();
    missing(&fx, &other, libraries::NO_COMMON);
    fs::create_dir(&common).unwrap();
    missing(&fx, &other, libraries::EMPTY_COMMON);
    fs::rename(&steamapps, fx.root().join("disk-b")).unwrap();
    fs::create_dir(&steamapps).unwrap();
    missing(&fx, &other, libraries::EMPTY_STEAMAPPS);

    fs::create_dir(&common).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert!(apps_of(&libs, &other).is_empty());
}

/// A library Steam added and nothing was installed into carries the
/// marker: read, with no app, with an empty `steamapps` and with none.
#[test]
fn test_marked_library_without_apps_is_read() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let other = two_app_library(&fx);
    put(other.join(MARKER), MARKER_TEXT);
    let steamapps = other.join("steamapps");
    fs::rename(&steamapps, fx.root().join("disk-a")).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert!(apps_of(&libs, &other).is_empty(), "no steamapps");
    fs::create_dir(&steamapps).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert!(apps_of(&libs, &other).is_empty(), "empty steamapps");
}

/// A marked library whose manifests lie over an absent or empty `common`
/// is read: its listed apps count as not installed.
#[test]
fn test_marked_library_with_manifests_over_no_games_is_read() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let other = two_app_library(&fx);
    put(other.join(MARKER), MARKER_TEXT);
    let common = other.join("steamapps/common");
    fs::rename(&common, fx.root().join("disk-a")).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert!(apps_of(&libs, &other).is_empty(), "absent common");
    fs::create_dir(&common).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert!(apps_of(&libs, &other).is_empty(), "empty common");
}

/// Only a regular file is the marker: a link to one and a folder of that
/// name leave every shape of a mount point missing.
#[test]
fn test_marker_that_is_a_link_or_a_folder_does_not_count() {
    covers!("F-PRV-11", "F-SBX-08");
    for kind in ["link", "folder"] {
        let fx = Fixture::new();
        let other = two_app_library(&fx);
        let marker = other.join(MARKER);
        if kind == "link" {
            let file = fx.root().join("marker-elsewhere.vdf");
            put(&file, MARKER_TEXT);
            symlink(&file, &marker).unwrap();
        } else {
            fs::create_dir(&marker).unwrap();
        }
        let steamapps = other.join("steamapps");
        let common = steamapps.join("common");
        fs::rename(&common, fx.root().join("disk-a")).unwrap();
        missing(&fx, &other, libraries::NO_COMMON);
        fs::create_dir(&common).unwrap();
        missing(&fx, &other, libraries::EMPTY_COMMON);
        fs::rename(&steamapps, fx.root().join("disk-b")).unwrap();
        missing(&fx, &other, libraries::NO_STEAMAPPS);
        fs::create_dir(&steamapps).unwrap();
        missing(&fx, &other, libraries::EMPTY_STEAMAPPS);
    }
}

/// A marker that cannot be looked at (the library's folder locks this user
/// out between the look at `steamapps` and the one at the marker): a
/// library-level entry, neither read nor missing.
#[test]
fn test_marker_that_cannot_be_judged_is_unreadable() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let other = two_app_library(&fx);
    let steamapps = other.join("steamapps");
    fs::rename(&steamapps, fx.root().join("disk-a")).unwrap();
    fs::create_dir(&steamapps).unwrap();
    let marker = fs::canonicalize(&other).unwrap().join(MARKER);
    let reached = Rc::new(Cell::new(false));
    let held: Rc<RefCell<Option<Restore>>> = Rc::default();
    let (seen, hold) = (reached.clone(), held.clone());
    failpoint::set_hook(move |name, path| {
        if name == "library marker"
            && let Some(dir) = path.parent()
        {
            seen.set(true);
            *hold.borrow_mut() = lock_out(dir);
        }
    });
    let libs = libraries::host(&fx.ctx());
    failpoint::disarm();
    assert!(
        reached.get(),
        "the marker is judged at the point \"library marker\""
    );
    // As root the mode does not lock out: the case cannot be built.
    let Some(restore) = held.borrow_mut().take() else {
        return;
    };
    drop(restore);
    let libs = libs.unwrap();
    assert!(libs.folders.iter().all(|l| l.path != other));
    assert!(libs.missing.is_empty(), "{:?}", libs.missing);
    let found: Vec<_> = libs
        .unreadable
        .iter()
        .map(|u| (u.path.clone(), u.library))
        .collect();
    assert_eq!(found, [(marker, true)]);
}

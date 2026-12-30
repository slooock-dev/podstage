//! Folders, links and manifests that cannot be read: each is reported as
//! unreadable, never as not installed.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::steam::Fact;
use podstage_core::steam::{libraries, login};
use podstage_testkit::{covers, put};

use super::steam_fixture::Fixture;
use super::{install, library_folders, manifest, names};

/// Takes the mode off `dir` for the test; None when that does not lock this
/// user out (root), where the case cannot be built.
pub(super) fn lock_out(dir: &Path) -> Option<Restore> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    let guard = Restore(dir.to_path_buf());
    if fs::read_dir(dir).is_ok() {
        return None;
    }
    Some(guard)
}

/// Gives the mode back, so the temp dir can be removed.
pub(super) struct Restore(PathBuf);

impl Drop for Restore {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn test_library_that_cannot_be_read_is_reported_not_absent() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let steam = fx.steam();
    let other = fx.root().join("games-disk");
    install(&steam, "10", "Example Game", "ExampleGame");
    install(&other, "20", "Demo Racer", "DemoRacer");
    put(
        steam.join("steamapps/libraryfolders.vdf"),
        library_folders(&[&other]),
    );
    let Some(_lock) = lock_out(&other.join("steamapps")) else {
        return;
    };
    let libs = libraries::host(&fx.ctx()).unwrap();
    // Its apps are neither installed nor uninstalled: the library is not in
    // the list, it is not "missing", and the failure is named.
    assert_eq!(names(&libs), ["Example Game"]);
    assert!(libs.missing.is_empty());
    let bad: Vec<&Path> = libs.unreadable.iter().map(|u| u.path.as_path()).collect();
    assert_eq!(bad, [other.join("steamapps").as_path()]);
}

#[test]
fn test_steam_root_that_cannot_be_looked_at_is_an_error() {
    covers!("F-PRV-11");
    let fx = Fixture::new();
    fs::create_dir_all(fx.steam().join("steamapps")).unwrap();
    fs::create_dir_all(fx.home().join(".steam")).unwrap();
    let Some(_lock) = lock_out(&fx.home().join(".steam")) else {
        return;
    };
    // `~/.steam` exists but cannot be searched: the first candidate may be
    // the root, so "no Steam" is not the answer.
    assert!(libraries::host(&fx.ctx()).is_err());
}

#[test]
fn test_bootstrapped_of_an_unreadable_folder_is_unknown() {
    covers!("F-SBX-12");
    let fx = Fixture::new();
    let steam = fx.steam();
    fs::create_dir_all(steam.join("steamapps")).unwrap();
    let Some(_lock) = lock_out(&steam) else {
        return;
    };
    assert_eq!(login::bootstrapped(&fx.home()), Fact::Unknown);
}

/// Two apps in a library, for the cases that make a folder unreadable.
pub(super) fn two_app_library(fx: &Fixture) -> PathBuf {
    let other = fx.root().join("games-disk");
    install(&other, "20", "Demo Racer", "DemoRacer");
    install(&other, "30", "Example Game", "ExampleGame");
    put(
        fx.steam().join("steamapps/libraryfolders.vdf"),
        library_folders(&[&other]),
    );
    fs::create_dir_all(fx.steam().join("steamapps")).unwrap();
    other
}

#[test]
fn test_game_folders_that_cannot_be_looked_at_are_reported_not_absent() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let other = two_app_library(&fx);
    let common = other.join("steamapps/common");
    let Some(_lock) = lock_out(&common) else {
        return;
    };
    let libs = libraries::host(&fx.ctx()).unwrap();
    // The library stays, without the two apps; each is named by its game
    // folder below `common`, so a caller can tell "unknown" from "gone".
    let lib = libs.folders.iter().find(|l| l.path == other).unwrap();
    assert!(lib.apps.is_empty());
    let mut bad: Vec<&Path> = libs.unreadable.iter().map(|u| u.path.as_path()).collect();
    bad.sort();
    assert_eq!(
        bad,
        [
            common.join("DemoRacer").as_path(),
            common.join("ExampleGame").as_path()
        ]
    );
}

/// A game folder that is a link leading nowhere (into a drive that is not
/// mounted), or one below a `common` that is such a link, is reported for
/// its app, not read as "not installed"; only a name missing from its
/// folder is.
#[test]
fn test_game_folder_link_that_leads_nowhere_is_reported() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let other = two_app_library(&fx);
    let common = other.join("steamapps/common");
    fs::remove_dir_all(common.join("DemoRacer")).unwrap();
    symlink(
        fx.root().join("mnt/drive/DemoRacer"),
        common.join("DemoRacer"),
    )
    .unwrap();
    put(
        other.join("steamapps/appmanifest_40.acf"),
        manifest("40", "Sample Quest", "SampleQuest"),
    );
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(names(&libs), ["Example Game"]);
    let bad: Vec<(&Path, bool)> = libs
        .unreadable
        .iter()
        .map(|u| (u.path.as_path(), u.library))
        .collect();
    assert_eq!(bad, [(common.join("DemoRacer").as_path(), false)]);

    // `common` leads nowhere: no app of the library is known, the library
    // stays.
    fs::rename(&common, other.join("common-elsewhere")).unwrap();
    symlink(fx.root().join("mnt/drive/common"), &common).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    let lib = libs.folders.iter().find(|l| l.path == other).unwrap();
    assert!(lib.apps.is_empty());
    let mut bad: Vec<(PathBuf, bool)> = libs
        .unreadable
        .iter()
        .map(|u| (u.path.clone(), u.library))
        .collect();
    bad.sort();
    assert_eq!(
        bad,
        ["DemoRacer", "ExampleGame", "SampleQuest"].map(|d| (common.join(d), false))
    );
}

#[test]
fn test_defects_of_listing_and_manifests_are_reported() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let steam = fx.steam();
    install(&steam, "10", "Sample Quest", "SampleQuest");
    // An entry without a path, and a manifest without an installdir.
    let listing = steam.join("steamapps/libraryfolders.vdf");
    put(&listing, b"\"libraryfolders\" { \"0\" { \"label\" \"\" } }");
    let empty = steam.join("steamapps/appmanifest_11.acf");
    put(&empty, manifest("11", "Demo Racer", ""));
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(names(&libs), ["Sample Quest"]);
    let mut bad: Vec<&Path> = libs.unreadable.iter().map(|u| u.path.as_path()).collect();
    bad.sort();
    assert_eq!(bad, [empty.as_path(), listing.as_path()]);
}

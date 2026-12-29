//! When a shared app counts as uninstalled: only when the library its link
//! points into was read, no library is missing or unreadable, and no
//! unreadable manifest could be the app's. Each case runs on a steady
//! sandbox, so a run that keeps everything leaves it byte for byte.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use podstage_core::sandbox::provision;
use podstage_testkit::covers;

use crate::guards::library_list;
use crate::scene::{self, HOST_STEAM, Lines, STEAMAPPS, Scene, put, sid};

/// What ends a blind run for a missing library, in its line.
const REMEDY: &str = "connect the drive or remove the library in Steam's storage settings";

/// Steam's marker of a library it added, at the library's root.
const MARKER: &str = "libraryfolder.vdf";

/// `shared-earlier` provisioned once with the whole desktop in view: what
/// the desktop has is shared, Old Game retracted, the orphan staging gone.
/// Another run with the same desktop changes nothing.
fn steady() -> Scene {
    settle(Scene::planted(
        &scene::golden("provision").join("shared-earlier"),
    ))
}

/// [`steady`] with Example Game moved from the root into lib-a first:
/// three shares point into lib-a.
fn steady_three() -> Scene {
    let s = Scene::planted(&scene::golden("provision").join("shared-earlier"));
    let (root, lib) = (s.at(HOST_STEAM), s.at("lib-a"));
    for rel in [
        "steamapps/appmanifest_1001.acf",
        "steamapps/common/Example Game",
    ] {
        fs::rename(root.join(rel), lib.join(rel)).unwrap();
    }
    settle(s)
}

fn settle(s: Scene) -> Scene {
    s.config(&[], "");
    s.idle();
    provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    s
}

/// A run on `s` retracts nothing, keeps the apps `skipped` and leaves the
/// sandbox tree and its overlay storage byte for byte as they were. Its
/// progress lines.
fn keeps(s: &Scene, skipped: &[&str], case: &str) -> Vec<String> {
    let rels = ["sessions", "data"];
    let before = s.listing(&rels);
    let lines = Lines::default();
    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &lines).unwrap();
    s.fake.finish();
    assert!(
        report.retracted.is_empty(),
        "{case}: {:?}",
        report.retracted
    );
    assert_eq!(report.retract_skipped, skipped, "{case}");
    assert_eq!(s.listing(&rels), before, "{case}");
    lines.take()
}

/// A run on `s` that retracts `gone` and keeps nothing.
fn retracts(s: &Scene, gone: &[&str], case: &str) {
    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    assert_eq!(report.retracted, gone, "{case}");
    assert!(
        report.retract_skipped.is_empty(),
        "{case}: {:?}",
        report.retract_skipped
    );
}

/// The one "kept" line of `lines`.
fn kept(lines: &[String]) -> &str {
    let found: Vec<&String> = lines.iter().filter(|l| l.starts_with("kept, ")).collect();
    assert_eq!(found.len(), 1, "{lines:?}");
    found[0]
}

/// Moves `rel` below lib-a to the same place below `to`.
fn move_from_lib_a(s: &Scene, rel: &str, to: &str) {
    let dst = s.at(to).join(rel);
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    fs::rename(s.at("lib-a").join(rel), dst).unwrap();
}

/// Removes Sample Quest from lib-a as an uninstall does.
fn uninstall_sample_quest(s: &Scene) {
    fs::remove_file(s.at("lib-a/steamapps/appmanifest_1003.acf")).unwrap();
    fs::remove_dir_all(s.at("lib-a/steamapps/common/Sample Quest")).unwrap();
}

/// Only a library the run read can tell that an app is gone. One that was
/// not read keeps every app linked into it, whatever hid it: the root's
/// `steamapps` is a link into a drive that is not mounted (the root is
/// missing), or the library list is absent, empty or names no library
/// (only the root is read).
#[test]
fn test_library_not_read_keeps_its_apps() {
    covers!("F-PRV-05", "R-PRV-04");
    let s = steady();
    let steamapps = s.at(HOST_STEAM).join("steamapps");
    fs::rename(&steamapps, s.at("home/player1/steamapps-elsewhere")).unwrap();
    symlink(s.at("mnt/drive/steamapps"), &steamapps).unwrap();
    let lines = keeps(
        &s,
        &[
            "Example Game",
            "Demo Racer",
            "Sample Quest",
            "Proton - Experimental",
        ],
        "steamapps leads nowhere",
    );
    assert_eq!(
        kept(&lines),
        format!(
            "kept, nothing is retracted while library {} is missing (it has no steamapps \
             folder); {REMEDY}: Example Game, Demo Racer, Sample Quest, Proton - Experimental",
            s.at(HOST_STEAM).display()
        )
    );
    let empty: &[u8] = b"";
    let no_entry: &[u8] = b"\"libraryfolders\"\n{\n}\n";
    for (case, list) in [
        ("list absent", None),
        ("list of zero bytes", Some(empty)),
        ("list without an entry", Some(no_entry)),
    ] {
        let s = steady();
        let file = s.at(HOST_STEAM).join("steamapps/libraryfolders.vdf");
        match list {
            None => fs::remove_file(&file).unwrap(),
            Some(bytes) => put(&file, bytes),
        }
        let lines = keeps(&s, &["Demo Racer", "Sample Quest"], case);
        assert_eq!(
            kept(&lines),
            format!(
                "kept, library {} is not on the desktop's list: Demo Racer, Sample Quest",
                s.at("lib-a").display()
            ),
            "{case}"
        );
    }
}

/// What an unmounted disk leaves at its mount point reads as missing, not
/// as a library that holds nothing: an empty `steamapps`, or manifests
/// over an empty `steamapps/common`. The three shares into it stay.
#[test]
fn test_empty_mount_point_keeps_its_shares() {
    covers!("F-PRV-05", "R-PRV-04", "F-PRV-11");
    let three = ["Example Game", "Demo Racer", "Sample Quest"];
    for (case, folder) in [("steamapps", "steamapps"), ("common", "steamapps/common")] {
        let s = steady_three();
        let mount = s.at("lib-a").join(folder);
        fs::rename(&mount, s.at("disk-a")).unwrap();
        fs::create_dir(&mount).unwrap();
        let lines = keeps(&s, &three, case);
        assert_eq!(
            kept(&lines),
            format!(
                "kept, nothing is retracted while library {} is missing ({folder} is an empty \
                 folder, the disk may not be mounted); {REMEDY}: Example Game, Demo Racer, \
                 Sample Quest",
                s.at("lib-a").display()
            ),
            "{case}"
        );
    }
}

/// A library Steam added and nothing was installed into (the marker, an
/// empty `steamapps` or none) does not stop the retraction of an app
/// uninstalled from another library. Without the marker the same folder
/// may be a mount point: the run is blind and its line names the remedy.
#[test]
fn test_added_library_without_apps_does_not_stop_the_retraction() {
    covers!("F-PRV-05", "R-PRV-04");
    for (case, steamapps) in [("empty steamapps", true), ("no steamapps", false)] {
        let s = steady();
        library_list(&s, &[HOST_STEAM, "lib-a", "lib-c"]);
        put(&s.at("lib-c").join(MARKER), b"\"libraryfolder\"\n{\n}\n");
        if steamapps {
            fs::create_dir(s.at("lib-c/steamapps")).unwrap();
        }
        uninstall_sample_quest(&s);
        retracts(&s, &["Sample Quest"], case);
    }

    let s = steady();
    library_list(&s, &[HOST_STEAM, "lib-a", "lib-c"]);
    fs::create_dir_all(s.at("lib-c/steamapps")).unwrap();
    uninstall_sample_quest(&s);
    let lines = keeps(&s, &["Sample Quest"], "no marker");
    assert_eq!(
        kept(&lines),
        format!(
            "kept, nothing is retracted while library {} is missing (steamapps is an empty \
             folder, the disk may not be mounted); {REMEDY}: Sample Quest",
            s.at("lib-c").display()
        )
    );
}

/// A marked library whose manifests lie over an absent `common` is read:
/// its apps count as not installed and their shares are retracted.
#[test]
fn test_marked_library_without_game_folders_retracts_its_apps() {
    covers!("F-PRV-05", "R-PRV-04");
    let s = steady();
    put(&s.at("lib-a").join(MARKER), b"\"libraryfolder\"\n{\n}\n");
    fs::rename(s.at("lib-a/steamapps/common"), s.at("disk-a")).unwrap();
    retracts(&s, &["Demo Racer", "Sample Quest"], "absent common");
}

/// A library that holds other games and lacks one app was read: that one
/// share is retracted.
#[test]
fn test_library_with_other_games_retracts_the_one_gone() {
    covers!("F-PRV-05", "R-PRV-04");
    let s = steady_three();
    uninstall_sample_quest(&s);
    retracts(&s, &["Sample Quest"], "one app gone");
}

/// The game moved from lib-a to lib-b, and lib-b is unplugged, or its
/// manifest of the game cannot be parsed: the share into lib-a stays,
/// although lib-a was read and lacks the game.
#[test]
fn test_game_that_may_sit_in_another_library_keeps_its_share() {
    covers!("F-PRV-05", "R-PRV-04");
    let s = steady();
    library_list(&s, &[HOST_STEAM, "lib-a", "lib-b"]);
    move_from_lib_a(&s, "steamapps/appmanifest_1003.acf", "lib-b");
    move_from_lib_a(&s, "steamapps/common/Sample Quest", "lib-b");
    fs::rename(s.at("lib-b"), s.at("disk-b")).unwrap();
    let lines = keeps(&s, &["Sample Quest"], "lib-b unplugged");
    assert_eq!(
        kept(&lines),
        format!(
            "kept, nothing is retracted while library {} is missing (the folder is not \
             there); {REMEDY}: Sample Quest",
            s.at("lib-b").display()
        )
    );

    let s = steady();
    library_list(&s, &[HOST_STEAM, "lib-a", "lib-b"]);
    move_from_lib_a(&s, "steamapps/appmanifest_1003.acf", "lib-b");
    move_from_lib_a(&s, "steamapps/common/Sample Quest", "lib-b");
    let broken = s.at("lib-b/steamapps/appmanifest_1003.acf");
    put(&broken, b"\"AppState\" { \"appid\"");
    let lines = keeps(&s, &["Sample Quest"], "manifest unparsable");
    let line = kept(&lines);
    let head = format!("kept, {} cannot be read (", broken.display());
    assert!(line.starts_with(&head), "{line}");
    assert!(line.ends_with("): Sample Quest"), "{line}");
}

/// An unreadable manifest that names another app does not stop the
/// retraction, in another library or in the same one; one whose app id
/// cannot be told could be any app's and does.
#[test]
fn test_unreadable_manifest_of_another_app_does_not_stop_the_retraction() {
    covers!("F-PRV-05", "R-PRV-04");
    for (case, lib) in [("another library", HOST_STEAM), ("same library", "lib-a")] {
        let s = steady();
        put(
            &s.at(lib).join("steamapps/appmanifest_1007.acf"),
            b"\"AppState\" { \"appid\"",
        );
        uninstall_sample_quest(&s);
        retracts(&s, &["Sample Quest"], case);
    }

    let s = steady();
    let nameless = s.at(HOST_STEAM).join("steamapps/appmanifest_draft.acf");
    put(&nameless, b"\"AppState\" { }");
    uninstall_sample_quest(&s);
    let lines = keeps(&s, &["Sample Quest"], "app id cannot be told");
    let line = kept(&lines);
    assert!(
        line.starts_with(&format!("kept, {} cannot be read (", nameless.display())),
        "{line}"
    );
}

/// A link spelled through an alias of the desktop's root (`~/.steam/steam`)
/// into a library that was read, whose app the desktop uninstalled: the
/// link, the manifest and the app's upper go, the prefix stays.
#[test]
fn test_alias_link_into_a_read_library_is_retracted() {
    covers!("F-PRV-05", "R-PRV-04");
    let s = steady();
    let root = s.at(HOST_STEAM);
    fs::remove_file(root.join("steamapps/appmanifest_1001.acf")).unwrap();
    fs::remove_dir_all(root.join("steamapps/common/Example Game")).unwrap();
    let alias = s.at("home/player1/.steam/steam");
    fs::create_dir_all(alias.parent().unwrap()).unwrap();
    symlink("../.local/share/Steam", &alias).unwrap();
    let link = s.at(STEAMAPPS).join("common/Example Game");
    fs::remove_file(&link).unwrap();
    symlink(alias.join("steamapps/common/Example Game"), &link).unwrap();
    let upper = upper_of(&s, 1, "Example Game");
    put(&upper.join("patched.bin"), b"update");

    retracts(&s, &["Example Game"], "alias link");
    assert!(fs::symlink_metadata(&link).is_err());
    assert!(!s.at(STEAMAPPS).join("appmanifest_1001.acf").exists());
    assert!(!upper.exists());
    assert!(s.at(STEAMAPPS).join("compatdata/1001").is_dir());
}

/// A desktop game folder that is a link into a drive that is not mounted:
/// whether the app is installed is not known, so its share stays.
#[test]
fn test_game_folder_that_leads_nowhere_keeps_the_app() {
    covers!("F-PRV-05", "R-PRV-04", "F-PRV-11");
    let s = steady();
    let folder = s.at("lib-a/steamapps/common/Sample Quest");
    fs::remove_dir_all(&folder).unwrap();
    symlink(s.at("mnt/drive/Sample Quest"), &folder).unwrap();
    let lines = keeps(&s, &["Sample Quest"], "game folder leads nowhere");
    assert!(kept(&lines).starts_with(&format!("kept, {} cannot be read (", folder.display())));
}

/// The upper of `game` in the overlay slot `slot` of [`Scene::overlay_names`]
/// (1: the root, 2: lib-a).
fn upper_of(s: &Scene, slot: usize, game: &str) -> std::path::PathBuf {
    let names = s.overlay_names();
    let at: &Path = &s.paths.data_dir;
    at.join("overlays")
        .join(&names[0].1)
        .join(&names[slot].1)
        .join("upper/common")
        .join(game)
}

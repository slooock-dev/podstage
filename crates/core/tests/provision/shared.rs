//! Provisioning from this host's own Steam library (`steam::shared`): on a
//! host without a desktop Steam it is the library the sandboxes share, its
//! uninstalled games go, a folder that is away keeps every share, and a
//! `library_rw` sandbox has it as an overlay like any other.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::sandbox::overlay;
use podstage_core::sandbox::provision::{self, Report};
use podstage_core::steam::libraries::{EMPTY_STEAMAPPS, NOT_THERE};
use podstage_core::steam::shared;
use podstage_proto::Code;
use podstage_testkit::{Lines, covers};

use super::guards::library_list;
use super::scene::{HOST_STEAM, STEAMAPPS, Scene, put, sid};

fn install(library: &Path, appid: u32, installdir: &str) {
    put(
        library.join(format!("steamapps/appmanifest_{appid}.acf")),
        format!(
            "\"AppState\"\n{{\n\"appid\" \"{appid}\"\n\"name\" \"{installdir}\"\n\
             \"StateFlags\" \"4\"\n\"installdir\" \"{installdir}\"\n\"buildid\" \"7\"\n\
             \"InstalledDepots\" {{ \"{appid}\" {{ \"manifest\" \"70\" }} }}\n}}\n"
        ),
    );
    put(
        library
            .join("steamapps/common")
            .join(installdir)
            .join("data.bin"),
        installdir,
    );
}

fn uninstall(library: &Path, appid: u32, installdir: &str) {
    fs::remove_file(library.join(format!("steamapps/appmanifest_{appid}.acf"))).unwrap();
    fs::remove_dir_all(library.join("steamapps/common").join(installdir)).unwrap();
}

/// A host without a desktop Steam, its own library at the default place
/// with two games and one of Steam's tools, and a sandbox whose Steam ran
/// once.
fn server() -> (Scene, PathBuf) {
    let s = Scene::new();
    let library = s.paths.default_steam_library();
    shared::ready(&s.ctx(), &library).unwrap();
    install(&library, 2001, "Demo Racer");
    install(&library, 2002, "Sample Quest");
    install(&library, 2003, "Proton 9.0");
    fs::create_dir_all(s.at(STEAMAPPS)).unwrap();
    s.config(&[], "");
    (s, library)
}

fn run(s: &Scene) -> (Report, Vec<String>) {
    let lines = Lines::default();
    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &lines).unwrap();
    s.fake.finish();
    (report, lines.take())
}

fn link(s: &Scene, installdir: &str) -> Option<PathBuf> {
    fs::read_link(s.at(STEAMAPPS).join("common").join(installdir)).ok()
}

#[test]
fn test_a_host_without_a_desktop_steam_shares_its_own_library() {
    covers!("F-PRV-12", "F-PRV-01");
    let (s, library) = server();
    // A share of a desktop library this host had once, and staging no
    // download owns.
    let old = s.at("old/steamapps/common/Example Game");
    put(
        s.at(STEAMAPPS).join("appmanifest_1001.acf"),
        "\"AppState\"\n{\n\"appid\" \"1001\"\n\"installdir\" \"Example Game\"\n}\n",
    );
    fs::create_dir_all(s.at(STEAMAPPS).join("common")).unwrap();
    symlink(&old, s.at(STEAMAPPS).join("common/Example Game")).unwrap();
    put(s.at(STEAMAPPS).join("downloading/9/x"), "x");

    let (report, lines) = run(&s);
    assert!(report.desktop_read);
    assert_eq!(report.games, ["Demo Racer", "Sample Quest"]);
    assert_eq!(report.steam_tools, 1);
    assert_eq!(report.orphan_downloads_purged, 1);
    assert_eq!(
        link(&s, "Demo Racer"),
        Some(library.join("steamapps/common/Demo Racer"))
    );
    assert!(s.at(STEAMAPPS).join("appmanifest_2001.acf").is_file());
    assert!(
        !lines.iter().any(|l| l.contains("no desktop Steam")),
        "{lines:?}"
    );
    // That library is on no list: what was in it is kept.
    assert_eq!(report.retract_skipped, ["Example Game"]);
    assert_eq!(link(&s, "Example Game"), Some(old));

    // A game removed from the library goes from the sandbox.
    uninstall(&library, 2002, "Sample Quest");
    let (report, _) = run(&s);
    assert_eq!(report.retracted, ["Sample Quest"]);
    assert_eq!(link(&s, "Sample Quest"), None);
    assert!(!s.at(STEAMAPPS).join("appmanifest_2002.acf").exists());
    assert!(link(&s, "Demo Racer").is_some());
}

/// Two games in one folder, and one of them goes: what the sandbox changed
/// in there is the other one's too, and so is the link.
#[test]
fn test_a_game_that_goes_leaves_the_folder_another_one_uses() {
    covers!("F-PRV-12", "F-PRV-05");
    let (s, library) = server();
    for (appid, game) in [(2004, "Demo Racer"), (2005, "demo racer")] {
        install(&library, appid, game);
        run(&s);
        let dirs = overlay::dirs(&s.ctx(), &s.home(), &library.join("steamapps"));
        let save = dirs.upper.join("common/Demo Racer/save.dat");
        put(&save, "a save");
        fs::remove_file(library.join("steamapps/appmanifest_2001.acf")).unwrap();
        for _ in 0..2 {
            let (report, _) = run(&s);
            assert!(report.retract_skipped.is_empty(), "{report:?}");
            assert!(!s.at(STEAMAPPS).join("appmanifest_2001.acf").exists());
            assert!(link(&s, "Demo Racer").is_some(), "{game}");
            assert!(save.exists(), "{game}");
        }
        fs::remove_file(library.join(format!("steamapps/appmanifest_{appid}.acf"))).unwrap();
        install(&library, 2001, "Demo Racer");
        fs::remove_dir_all(s.at(STEAMAPPS)).unwrap();
        fs::create_dir_all(s.at(STEAMAPPS)).unwrap();
    }
}

/// A server's sandboxes have installs of their own: one stays what it is,
/// with its manifest. The library's manifest over it would tell Steam that
/// the older files are the newer version.
#[test]
fn test_an_install_of_the_sandboxs_own_is_left_alone() {
    covers!("F-PRV-12", "R-PRV-03");
    let (s, _) = server();
    let steam = s.at(STEAMAPPS).parent().unwrap().to_path_buf();
    for (appid, game) in [(2001, "Demo Racer"), (2003, "Proton 9.0")] {
        install(&steam, appid, game);
        let manifest = s.at(STEAMAPPS).join(format!("appmanifest_{appid}.acf"));
        let older = fs::read_to_string(&manifest).unwrap();
        put(&manifest, older.replace("\"7\"", "\"5\"").as_bytes());
    }
    let own = |rel: &str| fs::read_to_string(s.at(STEAMAPPS).join(rel)).unwrap();
    let before = own("appmanifest_2001.acf");
    let (report, lines) = run(&s);
    assert_eq!(report.games, ["Sample Quest"]);
    assert_eq!(report.steam_tools, 0);
    assert_eq!(own("appmanifest_2001.acf"), before);
    assert!(own("appmanifest_2003.acf").contains("\"5\""));
    assert_eq!(link(&s, "Demo Racer"), None);
    assert!(
        lines.contains(&"installed by the sandbox itself: Demo Racer, Proton 9.0".to_owned()),
        "{lines:?}"
    );
    s.idle();
    let e = provision::app(&s.ctx(), &sid(), 2001).unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert_eq!(own("appmanifest_2001.acf"), before);
}

/// A disk that is away says nothing about its games: whatever it leaves
/// at its mount point, no share goes.
#[test]
fn test_a_folder_that_is_away_keeps_its_games() {
    covers!("F-PRV-12", "F-PRV-05", "R-PRV-04");
    let (s, library) = server();
    run(&s);
    let all = ["Demo Racer", "Sample Quest", "Proton 9.0"];
    let keeps = |case: &str, why: &str| {
        let before = s.listing(&["sessions"]);
        let (report, lines) = run(&s);
        assert!(report.retracted.is_empty(), "{case}");
        assert_eq!(report.retract_skipped, all, "{case}");
        assert_eq!(s.listing(&["sessions"]), before, "{case}");
        let kept: Vec<&String> = lines.iter().filter(|l| l.starts_with("kept, ")).collect();
        let want = format!(
            "kept, nothing is retracted while library {} is missing ({why}); connect its drive \
             or choose another folder for the library on the host: {}",
            library.display(),
            all.join(", ")
        );
        assert_eq!(kept, [&want], "{case}");
    };
    fs::rename(&library, s.at("away")).unwrap();
    // The default folder is none while nothing is there; the key names it.
    s.config(
        &[],
        &format!("[host]\nsteam_library = {:?}\n", library.to_str().unwrap()),
    );
    keeps("gone", NOT_THERE);
    fs::create_dir_all(library.join("steamapps")).unwrap();
    keeps("mount point", EMPTY_STEAMAPPS);

    // With a desktop Steam beside it too.
    fs::create_dir_all(s.at(HOST_STEAM).join("steamapps/common")).unwrap();
    put(s.at(HOST_STEAM).join("libraryfolder.vdf"), "");
    library_list(&s, &[HOST_STEAM]);
    keeps("beside the desktop", EMPTY_STEAMAPPS);

    // Back again: nothing was lost.
    fs::remove_dir_all(&library).unwrap();
    fs::rename(s.at("away"), &library).unwrap();
    let (report, _) = run(&s);
    assert_eq!(report.games, ["Demo Racer", "Sample Quest"]);
    assert!(report.retracted.is_empty() && report.retract_skipped.is_empty());
}

/// The folder is an overlay in a `library_rw` session too, so its upper is
/// cleaned there like any other; the desktop's uppers are not.
#[test]
fn test_the_upper_of_the_shared_folder_is_cleaned_under_library_rw() {
    covers!("F-PRV-12", "F-PRV-04");
    let (s, library) = server();
    let desktop = s.at(HOST_STEAM);
    install(&desktop, 1001, "Example Game");
    library_list(&s, &[HOST_STEAM]);
    let text = fs::read_to_string(s.paths.config_file()).unwrap();
    put(
        s.paths.config_file(),
        format!("{text}library_rw = true\n").as_bytes(),
    );
    run(&s);
    let upper = |library: &Path, game: &str| {
        let dirs = overlay::dirs(&s.ctx(), &s.home(), &library.join("steamapps"));
        dirs.upper.join("common").join(game).join("data.bin")
    };
    let (shared, theirs) = (
        upper(&library, "Demo Racer"),
        upper(&desktop, "Example Game"),
    );
    put(&shared, "Demo Racer");
    put(&theirs, "Example Game");
    let (report, _) = run(&s);
    assert_eq!(report.equal_files_dropped, 1);
    assert!(!shared.exists() && theirs.exists());
}

//! The facts read about Steam: the desktop library and what is installed
//! in it, the accounts and login of a Steam HOME, and the Steam processes
//! of the desktop and of sandbox HOMEs. Everything runs on fixture folders
//! under a temp dir and on a scripted `/proc` (`support/fake_procs.rs`);
//! nothing reads this machine's Steam, home or processes.

#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "steam_facts/mount_points.rs"]
mod mount_points;
#[path = "steam_facts/planted.rs"]
mod planted;
#[path = "support/steam_fixture.rs"]
mod steam_fixture;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

use fake_procs::{Proc, ctx};
use podstage_core::run::Ctx;
use podstage_core::steam::Fact;
use podstage_core::steam::libraries::{self, Libraries, Missing};
use podstage_core::steam::login::{self, Account};
use podstage_core::steam::procs;
use podstage_proto::Code;
use podstage_testkit::covers;
use steam_fixture::{Fixture, ID_A, ID_B, login_file, loginusers, user, write};

const WEB: &[u8] = b"/opt/steam/ubuntu12_64/steamwebhelper";

fn manifest(appid: &str, name: &str, installdir: &str) -> Vec<u8> {
    format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"{installdir}\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"buildid\"\t\t\"7\"\n}}\n"
    )
    .into_bytes()
}

/// Installs an app into the library at `lib`: manifest and game folder.
fn install(lib: &Path, appid: &str, name: &str, installdir: &str) {
    write(
        &lib.join(format!("steamapps/appmanifest_{appid}.acf")),
        &manifest(appid, name, installdir),
    );
    fs::create_dir_all(lib.join("steamapps/common").join(installdir)).unwrap();
}

fn library_folders(paths: &[&Path]) -> Vec<u8> {
    let mut out = String::from("\"libraryfolders\"\n{\n");
    for (i, p) in paths.iter().enumerate() {
        out.push_str(&format!(
            "\t\"{i}\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"label\"\t\t\"\"\n\t}}\n",
            p.display()
        ));
    }
    out.push_str("}\n");
    out.into_bytes()
}

fn names(libs: &Libraries) -> Vec<String> {
    libs.games().into_iter().map(|g| g.name).collect()
}

#[test]
fn test_library_discovery_cases() {
    covers!("F-PRV-11", "F-SBX-08", "R-PRV-09");

    // No Steam at all: no root, no folders, and nothing unreadable.
    let fx = Fixture::new();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(libs.steam_root, None);
    assert!(libs.folders.is_empty() && libs.unreadable.is_empty());
    assert!(libs.games().is_empty());

    // Candidate order: `~/.steam/steam` wins over `~/.local/share/Steam`,
    // which wins over `~/.steam/root`; the root is resolved.
    let real = fx.root().join("real-steam");
    fs::create_dir_all(real.join("steamapps")).unwrap();
    fs::create_dir_all(fx.steam().join("steamapps")).unwrap();
    fs::create_dir_all(fx.home().join(".steam")).unwrap();
    symlink(&real, fx.home().join(".steam/steam")).unwrap();
    symlink(fx.home().join("nowhere"), fx.home().join(".steam/root")).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(libs.steam_root.as_deref(), Some(real.as_path()));
    fs::remove_file(fx.home().join(".steam/steam")).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(libs.steam_root.as_deref(), Some(fx.steam().as_path()));

    // Listed libraries: a folder that does not exist is skipped and noted
    // as missing, the root is a library without being listed, a duplicate counts once, tools
    // and apps without a game folder are left out of the games.
    let other = fx.root().join("games-disk");
    let steam = fx.steam();
    install(&steam, "10", "Sample Quest", "SampleQuest");
    // The same app in a second library counts once, in the first.
    install(&other, "10", "sample quest", "SampleQuest");
    install(&other, "20", "Demo Racer", "DemoRacer");
    install(&other, "30", "example game", "ExampleGame");
    install(&other, "40", "Proton 9.0", "Proton 9.0");
    write(
        &other.join("steamapps/appmanifest_50.acf"),
        &manifest("50", "DEMO RACER", "Absent"),
    );
    // The appid is the file name's, whatever the manifest says inside.
    write(
        &other.join("steamapps/appmanifest_60.acf"),
        &manifest("61", "EXAMPLE GAME", "ExampleGameUpper"),
    );
    fs::create_dir_all(other.join("steamapps/common/ExampleGameUpper")).unwrap();
    let missing = fx.root().join("unplugged");
    write(
        &steam.join("steamapps/libraryfolders.vdf"),
        &library_folders(&[&other, &missing, &other]),
    );
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert!(libs.unreadable.is_empty(), "{:?}", libs.unreadable);
    let gone = Missing {
        path: missing.clone(),
        why: libraries::NOT_THERE,
    };
    assert_eq!(libs.missing, [gone]);
    let paths: Vec<&Path> = libs.folders.iter().map(|l| l.path.as_path()).collect();
    assert_eq!(paths, [steam.as_path(), other.as_path()]);
    // Sorted case-insensitively by name; "example game" is in, "DEMO RACER" (appid 50) is
    // not (no folder), the tool is not a game, appid 60 is read from the name.
    assert_eq!(
        names(&libs),
        ["Demo Racer", "example game", "EXAMPLE GAME", "Sample Quest"]
    );
    let ids: Vec<u32> = libs.games().iter().map(|g| g.appid).collect();
    assert_eq!(ids, [20, 30, 60, 10]);
    let tool = libs.folders[1].apps.iter().find(|a| a.appid == 40).unwrap();
    assert!(tool.is_tool);

    // An unparsable libraryfolders.vdf and an unparsable manifest are
    // reported; the rest of the list stays.
    write(
        &steam.join("steamapps/libraryfolders.vdf"),
        b"\"libraryfolders\" {",
    );
    write(
        &steam.join("steamapps/appmanifest_70.acf"),
        b"\"AppState\" { \"appid\"",
    );
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(names(&libs), ["Sample Quest"]);
    let bad: Vec<&Path> = libs.unreadable.iter().map(|u| u.path.as_path()).collect();
    assert!(bad.contains(&steam.join("steamapps/libraryfolders.vdf").as_path()));
    assert!(bad.contains(&steam.join("steamapps/appmanifest_70.acf").as_path()));
    assert_eq!(bad.len(), 2);

    // No home directory: the places cannot be named, an error and no
    // empty list that reads as "no games".
    let mut paths = fx.paths.clone();
    paths.home = None;
    let err = libraries::host(&Ctx::system(paths)).unwrap_err();
    assert_eq!(err.code, Code::Invalid);
}

#[test]
fn test_install_folder_is_a_folder_name() {
    covers!("F-PRV-11");
    let fx = Fixture::new();
    let steam = fx.steam();
    install(&steam, "10", "Example Game", "Example");
    // An installdir that leaves common/ names no game of this library.
    write(
        &steam.join("steamapps/appmanifest_11.acf"),
        &manifest("11", "Sample Quest", "../Example"),
    );
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(names(&libs), ["Example Game"]);
    assert_eq!(libs.unreadable.len(), 1);
}

#[test]
fn test_login_states() {
    covers!("F-SBX-12");
    let fx = Fixture::new();
    let home = fx.home();

    // A fresh HOME: nothing, not even the Steam folder.
    assert_eq!(login::bootstrapped(&home), Fact::No);
    assert_eq!(login::logged_in(&home), Fact::No);
    assert!(login::accounts(&home).unwrap().is_empty());

    // Bootstrapped: Steam ran once, nobody logged in.
    fs::create_dir_all(home.join(".local/share/Steam/steamapps")).unwrap();
    assert_eq!(login::bootstrapped(&home), Fact::Yes);
    assert_eq!(login::logged_in(&home), Fact::No);

    // A file with users but no account name is no login.
    write(&login_file(&home), "\"users\" { }".as_bytes());
    assert_eq!(login::logged_in(&home), Fact::No);

    // Two accounts, one most recent; keys match without regard to case.
    write(
        &login_file(&home),
        &loginusers(&[
            user(ID_A, "alice_example", false),
            user(ID_B, "bob_example", true),
        ]),
    );
    assert_eq!(login::logged_in(&home), Fact::Yes);
    let accounts = login::accounts(&home).unwrap();
    assert_eq!(
        accounts,
        [
            Account {
                steam_id: ID_A.parse().unwrap(),
                name: "alice_example".into(),
                most_recent: false,
            },
            Account {
                steam_id: ID_B.parse().unwrap(),
                name: "bob_example".into(),
                most_recent: true,
            },
        ]
    );
    assert_eq!(
        accounts[1].account_id(),
        ID_B.parse::<u64>().unwrap() & 0xFFFF_FFFF
    );
    assert_eq!(login::strict_active(&accounts), Some(&accounts[1]));
    write(
        &login_file(&home),
        b"\"USERS\" { \"76561190000000003\" { \"accountname\" \"carol_example\" \"mostrecent\" \"1\" } }",
    );
    assert_eq!(login::logged_in(&home), Fact::Yes);
    assert!(login::accounts(&home).unwrap()[0].most_recent);

    // Without a MostRecent the pick is the only account, never a guess.
    write(
        &login_file(&home),
        &loginusers(&[
            user(ID_A, "alice_example", false),
            user(ID_B, "bob_example", false),
        ]),
    );
    let two = login::accounts(&home).unwrap();
    assert_eq!(login::strict_active(&two), None);
    assert_eq!(login::strict_active(&two[..1]), Some(&two[0]));
    assert_eq!(login::strict_active(&[]), None);
    // Keys that are no 17 digit id are no account.
    write(
        &login_file(&home),
        b"\"users\" { \"x\" { \"AccountName\" \"n\" } }",
    );
    assert!(login::accounts(&home).unwrap().is_empty());
}

#[test]
fn test_unreadable_loginusers_is_unknown_not_logged_out() {
    covers!("F-SBX-12");
    let fx = Fixture::new();
    let home = fx.home();
    let file = login_file(&home);

    // A file that cannot be read as a file (here: a folder in its place)
    // and one that does not parse are not "no login".
    fs::create_dir_all(&file).unwrap();
    assert_eq!(login::logged_in(&home), Fact::Unknown);
    let err = login::accounts(&home).unwrap_err();
    assert!(err.detail.contains("loginusers.vdf"), "{err}");
    assert!(Fact::Unknown.possible() && Fact::Yes.possible() && !Fact::No.possible());
    fs::remove_dir(&file).unwrap();

    let secret = "alice_example";
    write(
        &file,
        format!("\"users\" {{ \"{ID_A}\" {{ \"AccountName\" \"{secret}").as_bytes(),
    );
    assert_eq!(login::logged_in(&home), Fact::Unknown);
    let err = login::accounts(&home).unwrap_err();
    assert_eq!(err.code, Code::Invalid);
    for text in [&err.detail, &format!("{:?}", err.extra)] {
        assert!(!text.contains(secret) && !text.contains(ID_A), "{text}");
    }

    // The same for the Steam folder of a HOME that is a file.
    let broken = fx.root().join("homes/stream-c");
    write(&broken, b"x");
    assert_eq!(login::bootstrapped(&broken), Fact::No);
    assert_eq!(login::logged_in(&broken), Fact::No);
}

type Snap = (u64, i64, i64, u64, Vec<u8>);

/// Every file and folder below `dir` with what a touch would change.
fn snapshot(dir: &Path, out: &mut BTreeMap<PathBuf, Snap>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).unwrap();
        let bytes = if meta.is_file() {
            fs::read(&path).unwrap()
        } else {
            Vec::new()
        };
        out.insert(
            path.clone(),
            (
                meta.ino(),
                meta.mtime(),
                meta.mtime_nsec(),
                meta.len(),
                bytes,
            ),
        );
        if meta.is_dir() {
            snapshot(&path, out);
        }
    }
}

/// [`snapshot`] of everything below `dir` and of `dir` itself.
fn snapshot_all(dir: &Path, out: &mut BTreeMap<PathBuf, Snap>) {
    let meta = fs::symlink_metadata(dir).unwrap();
    out.insert(
        dir.to_path_buf(),
        (
            meta.ino(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.len(),
            Vec::new(),
        ),
    );
    snapshot(dir, out);
}

#[test]
fn test_facts_leave_the_tree_unchanged() {
    covers!("F-PRV-11", "F-SBX-08", "F-SBX-12", "R-SBX-13");
    let fx = Fixture::new();
    let steam = fx.steam();
    install(&steam, "10", "Example Game", "Example");
    write(
        &steam.join("steamapps/appmanifest_70.acf"),
        b"\"AppState\" {",
    );
    write(
        &steam.join("config/loginusers.vdf"),
        &loginusers(&[user(ID_A, "alice_example", true)]),
    );
    let sandbox = fx.root().join("homes/stream-a");
    write(
        &login_file(&sandbox),
        &loginusers(&[user(ID_B, "bob_example", true)]),
    );
    fs::create_dir_all(sandbox.join(".local/share/Steam/steamapps")).unwrap();

    let mut before = BTreeMap::new();
    snapshot_all(&fx.root(), &mut before);
    // Let the clock move past any mtime a stray write would have set.
    std::thread::sleep(std::time::Duration::from_millis(20));

    let homes = vec![sandbox.clone()];
    let c = ctx(fx.paths.clone(), vec![Proc::new(900, &[WEB])]);
    let _ = libraries::host(&c);
    let _ = login::accounts(&sandbox);
    let _ = login::accounts_in_root(&steam);
    let _ = login::logged_in(&sandbox);
    let _ = login::bootstrapped(&sandbox);
    let _ = procs::desktop_steam_running(&c, &homes);
    let _ = procs::desktop_account(&c, &homes);
    let _ = procs::sandbox_steam_open(&c, &sandbox);

    let mut after = BTreeMap::new();
    snapshot_all(&fx.root(), &mut after);
    assert_eq!(before, after);
}

/// Takes the mode off `dir` for the test; None when that does not lock this
/// user out (root), where the case cannot be built.
fn lock_out(dir: &Path) -> Option<Restore> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    let guard = Restore(dir.to_path_buf());
    if fs::read_dir(dir).is_ok() {
        return None;
    }
    Some(guard)
}

/// Gives the mode back, so the temp dir can be removed.
struct Restore(PathBuf);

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
    write(
        &steam.join("steamapps/libraryfolders.vdf"),
        &library_folders(&[&other]),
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
fn two_app_library(fx: &Fixture) -> PathBuf {
    let other = fx.root().join("games-disk");
    install(&other, "20", "Demo Racer", "DemoRacer");
    install(&other, "30", "Example Game", "ExampleGame");
    write(
        &fx.steam().join("steamapps/libraryfolders.vdf"),
        &library_folders(&[&other]),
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
    write(
        &other.join("steamapps/appmanifest_40.acf"),
        &manifest("40", "Sample Quest", "SampleQuest"),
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
    write(&listing, b"\"libraryfolders\" { \"0\" { \"label\" \"\" } }");
    let empty = steam.join("steamapps/appmanifest_11.acf");
    write(&empty, &manifest("11", "Demo Racer", ""));
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(names(&libs), ["Sample Quest"]);
    let mut bad: Vec<&Path> = libs.unreadable.iter().map(|u| u.path.as_path()).collect();
    bad.sort();
    assert_eq!(bad, [empty.as_path(), listing.as_path()]);
}

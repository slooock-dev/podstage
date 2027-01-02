//! This host's own Steam library (`steam::shared`): where an install goes,
//! how the folder reads beside the desktop's libraries, and when it counts
//! as missing.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::config::{self, Config};
use podstage_core::run::Ctx;
use podstage_core::steam::libraries::{self, Libraries, Missing};
use podstage_core::steam::shared::{self, Place};
use podstage_proto::Code;
use podstage_testkit::{covers, fields, put};
use tempfile::TempDir;

use super::{install, library_folders};

/// A host whose folders lie below cargo's target folder: a library in a
/// folder the system empties is refused.
struct Server {
    _dir: TempDir,
    root: PathBuf,
    ctx: Ctx,
}

impl Server {
    fn new() -> Server {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("home")).unwrap();
        let ctx = podstage_testkit::ctx(&root);
        Server {
            _dir: dir,
            root,
            ctx,
        }
    }

    fn desktop(&self) -> PathBuf {
        self.root.join("home/.local/share/Steam")
    }

    fn default(&self) -> PathBuf {
        self.ctx.paths.default_steam_library()
    }

    /// The config with `host.steam_library` at `dir`.
    fn set(&self, dir: &Path) {
        put(
            self.ctx.paths.config_file(),
            format!("schema = 1\n[host]\nsteam_library = {dir:?}\n").as_bytes(),
        );
    }

    fn cfg(&self) -> Config {
        config::load(&self.ctx).unwrap()
    }

    fn place(&self) -> Place {
        shared::place(&self.ctx, &self.cfg()).unwrap()
    }

    fn host(&self) -> Libraries {
        libraries::host(&self.ctx).unwrap()
    }

    fn names(&self) -> Vec<String> {
        self.host().games().into_iter().map(|g| g.name).collect()
    }
}

#[test]
fn test_where_an_install_goes() {
    covers!("F-PRV-12");
    let s = Server::new();
    // No desktop Steam: the default folder, which the question does not
    // make.
    assert_eq!(s.place(), Place::Shared(s.default()));
    assert!(!s.default().exists());
    // With one: the sandbox's HOME, until the default folder is there.
    fs::create_dir_all(s.desktop().join("steamapps")).unwrap();
    assert_eq!(s.place(), Place::Home);
    fs::create_dir_all(s.default()).unwrap();
    assert_eq!(s.place(), Place::Shared(s.default()));
    // The key wins over both, whether its folder is there or not.
    let set = s.root.join("disk/library");
    s.set(&set);
    assert_eq!(s.place(), Place::Shared(set));
}

/// A desktop Steam that cannot be looked at, or its list, is an error: read
/// as "none", podstage would install beside or into the desktop's library.
#[test]
fn test_an_unreadable_desktop_steam_is_no_answer() {
    covers!("F-PRV-12");
    let s = Server::new();
    put(
        s.desktop().join("steamapps/libraryfolders.vdf"),
        b"\"libraryfolders\" {",
    );
    assert!(shared::place(&s.ctx, &s.cfg()).is_err());
    let mut ctx = s.ctx.clone();
    ctx.paths.home = None;
    let e = shared::place(&ctx, &s.cfg()).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
}

/// The desktop's libraries are the desktop's: no install goes there,
/// whatever the key says, and the readers keep them as the desktop's.
#[test]
fn test_a_library_of_the_desktop_is_never_the_shared_one() {
    covers!("F-PRV-12");
    let s = Server::new();
    let other = s.root.join("games-disk");
    install(&other, "20", "Demo Racer", "DemoRacer");
    put(
        s.desktop().join("steamapps/libraryfolders.vdf"),
        library_folders(&[&other]),
    );
    let link = s.root.join("link");
    symlink(&other, &link).unwrap();
    for dir in [&other, &link, &other.join("below"), &s.desktop()] {
        s.set(dir);
        let e = shared::place(&s.ctx, &s.cfg()).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{}", dir.display());
        assert_eq!(fields(&e), ["host.steam_library"], "{}", dir.display());
        let libs = s.host();
        assert_eq!(libs.shared, None, "{}", dir.display());
        assert_eq!(libs.folders.len(), 2, "{}", dir.display());
    }
}

/// Without the folder and the key a host reads as it does without this
/// module: nothing is shared, with and without a desktop Steam.
#[test]
fn test_a_host_without_the_folder_reads_only_the_desktop() {
    covers!("F-PRV-12");
    let s = Server::new();
    let libs = s.host();
    let none = Libraries {
        steam_root: None,
        shared: None,
        folders: vec![],
        missing: vec![],
        unreadable: vec![],
    };
    assert_eq!(libs, none);
    install(&s.desktop(), "10", "Example Game", "Example");
    let libs = s.host();
    assert_eq!((libs.shared, libs.folders.len()), (None, 1));
    assert!(libs.missing.is_empty() && libs.unreadable.is_empty());
    assert!(!s.default().exists());
}

#[test]
fn test_the_shared_folder_is_read_beside_the_desktops() {
    covers!("F-PRV-12", "F-SBX-08");
    let s = Server::new();
    shared::ready(&s.ctx, &s.default()).unwrap();
    install(&s.default(), "20", "Demo Racer", "DemoRacer");
    let libs = s.host();
    assert_eq!(libs.steam_root, None);
    assert_eq!(libs.shared, Some(s.default()));
    assert!(libs.is_shared(&libs.folders[0].path));
    assert_eq!(s.names(), ["Demo Racer"]);

    // An app of both counts in the desktop's library, which comes first.
    install(&s.desktop(), "10", "Example Game", "Example");
    install(&s.desktop(), "20", "Demo Racer", "DemoRacer");
    let libs = s.host();
    let paths: Vec<&Path> = libs.folders.iter().map(|l| l.path.as_path()).collect();
    assert_eq!(paths, [s.desktop().as_path(), s.default().as_path()]);
    assert!(!libs.is_shared(&libs.folders[0].path));
    assert_eq!(s.names(), ["Demo Racer", "Example Game"]);
}

/// What tells a library without games from a disk that is away: the marker
/// `make` writes. Steam's own marker does not count here.
#[test]
fn test_a_folder_without_its_marker_is_missing() {
    covers!("F-PRV-12", "F-PRV-11");
    let s = Server::new();
    let folder = s.root.join("disk");
    s.set(&folder);
    let missing = |why: &'static str| {
        let libs = s.host();
        assert!(libs.folders.is_empty(), "{why}");
        let path = folder.clone();
        assert_eq!(libs.missing, [Missing { path, why }]);
        assert_eq!(libs.shared, Some(folder.clone()), "{why}");
    };
    missing(libraries::NOT_THERE);
    fs::create_dir(&folder).unwrap();
    missing(libraries::NO_STEAMAPPS);
    put(folder.join("libraryfolder.vdf"), b"\"libraryfolder\" {}\n");
    missing(libraries::NO_STEAMAPPS);
    fs::create_dir(folder.join("steamapps")).unwrap();
    missing(libraries::EMPTY_STEAMAPPS);

    shared::make(&folder).unwrap();
    let libs = s.host();
    assert!(libs.missing.is_empty(), "{:?}", libs.missing);
    assert_eq!(libs.folders.len(), 1);
    assert!(libs.folders[0].apps.is_empty());
}

/// An install never fills the disk below a mount point: a folder the key
/// names is made when it is set, so without its marker it is away. The
/// default one is made at the first install, and again after a stop in
/// between; as a link to a disk that is away it is not.
#[test]
fn test_ready_makes_only_the_default_folder() {
    covers!("F-PRV-12");
    let s = Server::new();
    shared::ready(&s.ctx, &s.default()).unwrap();
    assert!(s.default().join("steamapps").is_dir());
    fs::remove_file(s.default().join(".podstage-library")).unwrap();
    shared::ready(&s.ctx, &s.default()).unwrap();
    assert!(s.host().missing.is_empty());

    let set = s.root.join("disk");
    for there in [false, true] {
        if there {
            fs::create_dir(&set).unwrap();
        }
        let e = shared::ready(&s.ctx, &set).unwrap_err();
        assert_eq!(e.code, Code::NotFound, "{}", e.detail);
        assert!(!set.join("steamapps").exists());
    }
    shared::make(&set).unwrap();
    shared::ready(&s.ctx, &set).unwrap();

    let away = s.root.join("mount-point");
    fs::create_dir(&away).unwrap();
    fs::remove_dir_all(s.default()).unwrap();
    symlink(&away, s.default()).unwrap();
    let e = shared::ready(&s.ctx, &s.default()).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{}", e.detail);
    assert_eq!(fs::read_dir(&away).unwrap().count(), 0);
}

/// `steamapps` is a place the run that installs writes: a link there leads
/// nowhere the host goes, and no marker is set over it.
#[test]
fn test_make_follows_no_link_at_steamapps() {
    covers!("F-PRV-12", "R-GAM-19");
    let s = Server::new();
    let (set, outside) = (s.root.join("disk"), s.root.join("outside"));
    for dir in [&set, &outside] {
        fs::create_dir(dir).unwrap();
    }
    symlink(&outside, set.join("steamapps")).unwrap();
    shared::make(&set).unwrap_err();
    assert!(!set.join(".podstage-library").exists());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

    // A link at the marker's name is replaced, never written through.
    fs::remove_file(set.join("steamapps")).unwrap();
    symlink(outside.join("file"), set.join(".podstage-library")).unwrap();
    shared::make(&set).unwrap();
    assert!(!outside.join("file").exists());
    assert!(
        fs::symlink_metadata(set.join(".podstage-library"))
            .unwrap()
            .is_file()
    );
}

/// A library somebody filled before (games, no marker) is taken as it is
/// and gets the marker: without it the folder would read as missing once
/// its last game is removed.
#[test]
fn test_ready_marks_a_library_with_games() {
    covers!("F-PRV-12");
    let s = Server::new();
    let set = s.root.join("disk");
    install(&set, "20", "Demo Racer", "DemoRacer");
    shared::ready(&s.ctx, &set).unwrap();
    assert!(set.join(".podstage-library").is_file());
    assert!(set.join("steamapps/appmanifest_20.acf").is_file());
}

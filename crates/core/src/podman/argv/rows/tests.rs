//! The row rules on paths no test host has: a drive below `/run/media`,
//! another user's folder below `/home` while `/home` is the link folder.
//! `Judge::folder` decides every library, game folder and extra mount;
//! `Judge::folders` only merges and then wants the folder on the host.

use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_testkit::covers;

use crate::config::Config;
use crate::games::mounts::{Cause, HomeLink};
use crate::paths::Paths;
use crate::run::Ctx;

use super::super::{Bind, LeftOut, Storage};
use super::{Judge, extra_entry, unaliased};
use crate::games::places::{Guards, HostFolders};

const ROOT: &str = "/nonexistent/podstage-rows";

fn ctx() -> Ctx {
    let mut paths = Paths::under(Path::new(ROOT));
    paths.home = Some("/home/player1".into());
    Ctx::system(paths)
}

fn causes(left: &[LeftOut]) -> Vec<(PathBuf, Cause)> {
    left.iter()
        .map(|l| (l.path.clone(), l.cause.clone()))
        .collect()
}

#[test]
fn test_rows_below_run_media_are_mounted() {
    covers!("R-RUN-20", "F-GAM-05");
    let ctx = ctx();
    let home = Path::new(ROOT).join("data/homes/stream-a");
    let guards = Guards::of(&ctx, &Config::default()).unwrap();
    let own = guards.of_home(&home);
    let judge = Judge {
        ctx: &ctx,
        home: &home,
        link: None,
        own: &own,
    };
    let drive = Path::new("/run/media/player_one/disk");
    let mut left = Vec::new();

    // A library of the desktop Steam: an overlay, plain with library_rw.
    let lib = drive.join("SteamLibrary/steamapps");
    let found = HostFolders {
        paths: vec![lib.clone()],
        ..HostFolders::default()
    };
    for rw in [false, true] {
        let got = judge.libraries(&found, rw, &mut left);
        assert_eq!(got.len(), 1, "{left:?}");
        assert_eq!(got[0].path, lib);
        assert_eq!(matches!(got[0].storage, Storage::Plain), rw);
    }
    // A game folder, read-only.
    let game = drive.join("Games/Demo Racer");
    let got = judge.folder(&game, &game, false, &mut left).unwrap();
    assert!(matches!(got.storage, Storage::Overlay(_)));
    // An extra mount, writable.
    let entry = format!("{}:rw", drive.join("Games").display());
    let (path, writable) = extra_entry(&ctx.paths, &entry).unwrap().unwrap();
    assert!(writable);
    assert!(judge.folder(&path, &path, writable, &mut left).is_some());
    assert!(left.is_empty(), "{left:?}");

    // `/run/media` itself and the rest of `/run` are the system's.
    let system = ["/run/media", "/run/user/1000/x", "/run/podstage/x"];
    for path in system {
        assert!(
            judge
                .folder(Path::new(path), Path::new(path), true, &mut left)
                .is_none()
        );
    }
    let want: Vec<(PathBuf, Cause)> = system
        .iter()
        .map(|p| (PathBuf::from(p), Cause::HidesSystem))
        .collect();
    assert_eq!(causes(&left), want);
}

#[test]
fn test_rows_below_another_home_are_left_out() {
    covers!("F-GAM-06");
    let ctx = ctx();
    let home = Path::new(ROOT).join("data/homes/stream-a");
    let link = HomeLink {
        user: "player1".into(),
        home: "/var/home/player1".into(),
    };
    let guards = Guards::of(&ctx, &Config::default()).unwrap();
    let guarded = guards.of_home(&home);
    let judge = Judge {
        ctx: &ctx,
        home: &home,
        link: Some(&link),
        own: &guarded,
    };
    let mut left = Vec::new();
    // The user's own spelling is the resolved one, below `/home` no more.
    let own = unaliased("/home/player1/Games".into(), Some(&link));
    assert_eq!(own, Path::new("/var/home/player1/Games"));
    assert!(judge.folder(&own, &own, true, &mut left).is_some());
    // Another user's folder, a folder of no user, and the session HOME.
    for path in ["/home/player2/Games", "/home/shared", "/home/player/x"] {
        assert!(
            judge
                .folder(Path::new(path), Path::new(path), true, &mut left)
                .is_none()
        );
    }
    assert_eq!(
        causes(&left),
        [
            ("/home/player2/Games".into(), Cause::OtherHome),
            ("/home/shared".into(), Cause::OtherHome),
            ("/home/player/x".into(), Cause::HidesSystem),
        ]
    );
    assert!(!Cause::OtherHome.detail().is_empty());

    // A bind there refuses the start, before its source is looked at.
    let bind = Bind {
        host: Path::new(ROOT).join("data/own/x.ini"),
        dest: "/home/player2/Games/x.ini".into(),
        read_only: true,
    };
    let e = judge.binds(std::slice::from_ref(&bind)).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");

    // Without the link `/home` is the image's own folder: the runtime
    // makes the mount point there.
    let plain = Judge {
        link: None,
        ..judge
    };
    let mut left = Vec::new();
    let other = Path::new("/home/player2/Games");
    assert!(plain.folder(other, other, true, &mut left).is_some());
    let e = plain.binds(&[bind]).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
}

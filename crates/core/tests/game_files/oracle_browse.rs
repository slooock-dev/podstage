//! Host browsing: a path a device names answers by where it lies, never by
//! what is on the disk inside a fenced place; a listing tells nothing about
//! where its links lead.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use podstage_core::error::Error;
use podstage_core::ops::fs as host_fs;
use podstage_core::run::Caller;
use podstage_proto::api::{FsKind, FsQuery};
use podstage_proto::{Code, DeviceId};
use podstage_testkit::covers;

use crate::fix::*;
use crate::oracle_own::{Disk, INSIDE, build, clear, places, start};

fn device() -> Caller {
    Caller::Device(DeviceId::parse("0a1b2c3d").unwrap())
}

fn query(path: &Path, kind: FsKind) -> FsQuery {
    FsQuery {
        path: Some(path.to_str().unwrap().to_owned()),
        kind: Some(kind),
    }
}

fn text<T>(r: Result<T, Error>, ok: impl FnOnce(T) -> String) -> String {
    match r {
        Ok(v) => ok(v),
        Err(e) => format!("{:?} {} {:?}", e.code, e.detail, e.extra),
    }
}

/// `list` and `check_path` of `path` for a device and the local caller.
/// `trusted` leaves out the local caller's `check_path`, which reaches
/// every path outside the HOMEs by its rule.
fn browse(f: &Fix, path: &Path, trusted: bool) -> Vec<String> {
    let mut out = Vec::new();
    for (who, caller) in [("device", device()), ("local", Caller::Local)] {
        let listed = host_fs::list(&f.ctx, caller.clone(), query(path, FsKind::File));
        out.push(format!(
            "{who} list: {}",
            text(listed, |l| format!("ok {}", l.entries.len()))
        ));
        if trusted && who == "local" {
            continue;
        }
        let checked = host_fs::check_path(&f.ctx, &caller, path.to_str().unwrap(), "path");
        out.push(format!(
            "{who} check: {}",
            text(checked, |p| format!("ok {}", p.display()))
        ));
    }
    let root = f.world.root().to_str().unwrap();
    for line in &out {
        assert!(!line.contains(root), "{line}");
    }
    out
}

/// The fenced places of a listing: `stream-b`'s HOME, then this program's
/// folders a device never reaches: a folder of the data folder, the config
/// folder, the API socket's folder and a session's share folder. The rest
/// of the runtime folder stays open (game folders on gvfs mounts lie there).
fn browse_places(f: &Fix) -> Vec<std::path::PathBuf> {
    let p = &f.ctx.paths;
    let mut out: Vec<_> = places(f).into_iter().take(3).collect();
    out.push(p.api_socket().parent().unwrap().to_owned());
    out.push(p.share_dir(&f.a));
    for dir in &out {
        fs::create_dir_all(dir).unwrap();
    }
    out
}

#[test]
fn test_a_fenced_name_answers_one_refusal_to_list_and_check_path() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    // The HOME of stream-b, then the program's folders (a device's fence;
    // the local caller's `check_path` reaches them by its rule).
    for (i, place) in browse_places(&f).into_iter().enumerate() {
        let trusted = i > 0;
        let mut cases: Vec<(String, Vec<String>)> = Vec::new();
        for disk in INSIDE {
            let path = build(&f, &place, disk);
            cases.push((format!("{disk:?}"), browse(&f, &path, trusted)));
            clear(&f, &place);
        }
        for (disk, chain) in [
            (Disk::Dir, false),
            (Disk::File, false),
            (Disk::Missing, false),
            (Disk::Dir, true),
            (Disk::Missing, true),
        ] {
            let path = start(&f, &place, disk, chain);
            cases.push((
                format!("start {disk:?} chain {chain}"),
                browse(&f, &path, trusted),
            ));
            clear(&f, &place);
        }
        let (_, want) = &cases[0];
        for (case, got) in &cases {
            assert_eq!(got, want, "{}: {case}", place.display());
        }
        assert_eq!(
            want[0],
            "device list: Forbidden the path may not be listed {}"
        );
        assert!(want.iter().all(|l| l.contains("Forbidden")), "{want:?}");
    }
}

#[test]
fn test_a_link_loop_and_a_chain_into_a_home_are_refused() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    let home_b = &places(&f)[0];
    let fenced = browse(&f, &home_b.join("x"), false);
    let (one, two) = (f.folder.join("start"), f.folder.join("hop"));
    symlink(&two, &one).unwrap();
    symlink(&one, &two).unwrap();
    let looped = browse(&f, &one, false);
    for (a, b) in looped.iter().zip(&fenced) {
        assert_eq!(a.split(':').next(), b.split(':').next());
        assert!(a.contains("Forbidden"), "{a}");
    }
    assert_eq!(looped[0], fenced[0], "a device gets the one text");
}

#[test]
fn test_a_listing_tells_nothing_about_links_into_a_fence() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    // A device lists inside the game folders: the home is one here.
    game_dirs(&f, &[&f.world.root().join("home")]);
    let home_b = &places(&f)[0];
    let probe = f.world.root().join("home/probe");
    fs::create_dir_all(&probe).unwrap();
    fs::create_dir_all(home_b.join("dir")).unwrap();
    fs::write(home_b.join("file"), "x").unwrap();
    let saves = f.ctx.paths.data_dir.join("saves");
    fs::create_dir_all(&saves).unwrap();
    let share = f.ctx.paths.share_dir(&f.a);
    fs::create_dir_all(&share).unwrap();
    for (name, target) in [
        ("p-dir", home_b.join("dir")),
        ("p-file", home_b.join("file")),
        ("p-missing", home_b.join("missing")),
        ("p-saves", saves),
        ("p-share", share),
    ] {
        symlink(&target, probe.join(name)).unwrap();
    }
    for caller in [device(), Caller::Local] {
        let files = host_fs::list(&f.ctx, caller.clone(), query(&probe, FsKind::File)).unwrap();
        let got: Vec<(&str, bool)> = files
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.dir))
            .collect();
        assert_eq!(
            got,
            [
                ("p-dir", false),
                ("p-file", false),
                ("p-missing", false),
                ("p-saves", false),
                ("p-share", false)
            ]
        );
        let dirs = host_fs::list(&f.ctx, caller, query(&probe, FsKind::Dir)).unwrap();
        assert!(dirs.entries.is_empty(), "{:?}", dirs.entries);
    }
}

#[test]
fn test_a_link_from_a_share_folder_into_a_root_is_not_listed_with_its_real_path() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    // A game in the session writes its share folder: a link there into a
    // root would answer the root's listing under the share folder's name,
    // and so tell what that folder holds.
    let games = f.world.root().join("home/games");
    game_dirs(&f, &[&games]);
    let rt = f.ctx.paths.runtime_dir.clone().unwrap();
    let share = f.ctx.paths.share_dir(&f.a);
    let api = f.ctx.paths.api_socket().parent().unwrap().to_owned();
    for dir in [&share, &api] {
        fs::create_dir_all(dir).unwrap();
        symlink(&games, dir.join("link")).unwrap();
        for caller in [device(), Caller::Local] {
            let e =
                host_fs::list(&f.ctx, caller, query(&dir.join("link"), FsKind::Dir)).unwrap_err();
            assert_eq!(e.code, Code::Forbidden, "{e}");
        }
        let link = dir.join("link");
        let e = host_fs::check_path(&f.ctx, &device(), link.to_str().unwrap(), "path").unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{e}");
        assert_eq!(e.detail, "the path may not be listed");
        // The local caller names any path outside the HOMEs by its rule.
        let p = host_fs::check_path(&f.ctx, &Caller::Local, link.to_str().unwrap(), "path");
        assert_eq!(p.unwrap(), games);
    }
    // The runtime folder itself stays a way to a root: only the program's
    // own folders below it are fenced.
    let mount = rt.join("gvfs-mount");
    fs::create_dir_all(&mount).unwrap();
    symlink(&games, mount.join("link")).unwrap();
    let listed = host_fs::list(&f.ctx, device(), query(&mount.join("link"), FsKind::Dir)).unwrap();
    assert_eq!(listed.path, games.to_str().unwrap());
}

#[test]
fn test_the_ways_to_a_folder_outside_every_fence_stay_open() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    let home = f.world.root().join("home");
    game_dirs(&f, &[&home]);
    // A user's link outside the roots that leads into one is followed.
    let alias = f.world.root().join("alias");
    symlink(home.join("games"), &alias).unwrap();
    let listed = host_fs::list(&f.ctx, device(), query(&alias, FsKind::Dir)).unwrap();
    assert_eq!(listed.path, home.join("games").to_str().unwrap());
    assert_eq!(listed.entries.len(), 1);
    // A link inside a root that ends outside every fence and exists.
    let out = f.world.root().join("elsewhere");
    fs::create_dir_all(&out).unwrap();
    symlink(&out, home.join("out")).unwrap();
    assert_eq!(
        host_fs::check_path(
            &f.ctx,
            &Caller::Local,
            home.join("out").to_str().unwrap(),
            "path"
        )
        .unwrap(),
        out
    );
    // A missing name outside every fence: not a folder to list, a path to name.
    let missing = home.join("nothing/deeper");
    let e = host_fs::list(&f.ctx, device(), query(&missing, FsKind::Dir)).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    for caller in [device(), Caller::Local] {
        let p = host_fs::check_path(&f.ctx, &caller, missing.to_str().unwrap(), "path").unwrap();
        assert_eq!(p, missing);
    }
}

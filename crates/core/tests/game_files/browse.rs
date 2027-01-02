//! Host browsing: roots, fence, listings.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use podstage_core::config::{self, Config};
use podstage_core::ops::fs as host_fs;
use podstage_core::run::Caller;
use podstage_core::steam;
use podstage_proto::Code;
use podstage_proto::api::limits::FS_ENTRIES_MAX;
use podstage_proto::api::{FsKind, FsQuery};
use podstage_testkit::{covers, device};

use super::fix::*;

fn query(path: &str, kind: Option<FsKind>) -> FsQuery {
    FsQuery {
        path: Some(path.to_owned()),
        kind,
    }
}

#[test]
fn test_device_caller_cannot_list_a_sandbox_home() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    let root = f.world.root().to_owned();
    let home = root.join("home");
    // stream-b's HOME lies inside the user's home, stream-a's below the data folder.
    let b_home = home.join("boxes/b");
    let homes = f.ctx.paths.data_dir.join("homes");
    fs::create_dir_all(&b_home).unwrap();
    fs::create_dir_all(homes.join("stream-a/.local")).unwrap();
    fs::create_dir_all(home.join(".ssh")).unwrap();
    fs::create_dir_all(root.join("elsewhere")).unwrap();
    symlink(homes.join("stream-a"), home.join("shortcut")).unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[1].home = b_home.to_str().unwrap().to_owned();
        c.app.game_dirs = vec![
            homes.to_str().unwrap().to_owned(),
            b_home.to_str().unwrap().to_owned(),
        ];
        Ok(())
    })
    .unwrap();

    let list = |caller: Caller, path: &str| host_fs::list(&f.ctx, caller, query(path, None));
    for path in [
        homes.join("stream-a"),
        homes.join("stream-a/.local"),
        homes.clone(),
        b_home.clone(),
        home.join("shortcut"),
        home.join("games/../shortcut"),
        home.join("games/../../data/homes/stream-a"),
        home.join("missing/../../data/homes/stream-a"),
        // Not there: still refused, never "not found" about a place outside.
        homes.join("stream-c"),
        PathBuf::from("/etc"),
        root.join("elsewhere"),
        home.join(".ssh"),
    ] {
        let e = list(device(), path.to_str().unwrap()).unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{}: {e}", path.display());
        f.no_path(&e);
        assert!(!e.detail.contains("stream-"), "{e}");
    }
    // The fence holds for the local caller too, which otherwise names any path.
    for path in [
        homes.join("stream-a"),
        b_home.clone(),
        home.join("shortcut"),
    ] {
        let e = host_fs::check_path(&f.ctx, &Caller::Local, path.to_str().unwrap(), "path")
            .unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{e}");
    }
    assert_eq!(
        host_fs::check_path(
            &f.ctx,
            &Caller::Local,
            root.join("elsewhere").to_str().unwrap(),
            "path"
        )
        .unwrap(),
        root.join("elsewhere")
    );
    assert!(
        host_fs::check_path(
            &f.ctx,
            &Caller::Local,
            home.join(".ssh").to_str().unwrap(),
            "path"
        )
        .is_ok()
    );
    let e = host_fs::check_path(
        &f.ctx,
        &device(),
        root.join("elsewhere").to_str().unwrap(),
        "path",
    )
    .unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    let e = host_fs::check_path(&f.ctx, &Caller::Local, "relative/dir", "path").unwrap_err();
    assert_eq!(field_keys(&e), ["path"]);

    // The roots: the home, never a sandbox HOME, even when game_dirs names
    // one. A device's roots are the game folders alone: none here.
    let roots = host_fs::roots(&f.ctx, &Caller::Local).unwrap();
    assert_eq!(roots, std::slice::from_ref(&home));
    let top = list(Caller::Local, "").unwrap();
    assert_eq!((top.path.as_str(), top.parent.as_str()), ("", ""));
    assert_eq!(
        top.entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        [home.to_str().unwrap()]
    );
    assert!(list(device(), "").unwrap().entries.is_empty());
    assert!(host_fs::roots(&f.ctx, &device()).unwrap().is_empty());

    // A folder of the home lists, without dot entries; the parent leads back.
    let list = |path: &str| host_fs::list(&f.ctx, Caller::Local, query(path, None));
    let games = list(home.join("games").to_str().unwrap()).unwrap();
    assert_eq!(games.path, home.join("games").to_str().unwrap());
    assert_eq!(games.parent, home.to_str().unwrap());
    assert_eq!(
        games
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["example"]
    );
    let at_root = list(home.to_str().unwrap()).unwrap();
    assert_eq!(at_root.parent, "");
    assert!(at_root.entries.iter().all(|e| !e.name.starts_with('.')));
    assert_eq!(list("~/games").unwrap().path, games.path);
    let not_there = list(home.join("nothing").to_str().unwrap()).unwrap_err();
    assert_eq!(not_there.code, Code::NotFound);
    fs::write(home.join("plain"), "x").unwrap();
    assert_eq!(
        list(home.join("plain").to_str().unwrap()).unwrap_err().code,
        Code::NotFound
    );
}

/// The roots per caller kind: the local caller browses the home, the game
/// folders and the Steam libraries, a device the game folders alone and
/// nothing above them.
#[test]
fn test_a_device_browses_the_game_folders_only() {
    covers!("F-GAC-08", "R-GAM-19", "F-DEV-07");
    let f = fix();
    let home = f.world.root().join("home");
    let games = home.join("games");
    fs::create_dir_all(home.join("Documents")).unwrap();
    game_dirs(&f, &[&games]);
    assert_eq!(
        host_fs::roots(&f.ctx, &Caller::Local).unwrap(),
        [home.clone(), games.clone()]
    );
    assert_eq!(
        host_fs::roots(&f.ctx, &device()).unwrap(),
        std::slice::from_ref(&games)
    );
    let top = host_fs::list(&f.ctx, device(), query("", None)).unwrap();
    let names: Vec<&str> = top.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, [games.to_str().unwrap()]);
    // At its root the parent is empty: the home is not the device's.
    let at_root = host_fs::list(&f.ctx, device(), query(games.to_str().unwrap(), None)).unwrap();
    assert_eq!(at_root.parent, "");
    for path in [home.clone(), home.join("Documents")] {
        let p = path.to_str().unwrap();
        let e = host_fs::list(&f.ctx, device(), query(p, None)).unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{p}: {e}");
        let e = host_fs::check_path(&f.ctx, &device(), p, "path").unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{p}: {e}");
        host_fs::list(&f.ctx, Caller::Local, query(p, None)).unwrap();
        host_fs::check_path(&f.ctx, &Caller::Local, p, "path").unwrap();
    }
    let inside = games.join("example");
    host_fs::check_path(&f.ctx, &device(), inside.to_str().unwrap(), "path").unwrap();
}

#[test]
fn test_listing_caps_at_2000() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    // A device lists inside the game folders: the home is one here.
    game_dirs(&f, &[&f.world.root().join("home")]);
    let many = f.world.root().join("home/many");
    fs::create_dir_all(&many).unwrap();
    let cap = FS_ENTRIES_MAX as usize;
    for i in 0..cap {
        fs::write(many.join(format!("f{i:04}")), "").unwrap();
    }
    let list = |kind: FsKind| {
        host_fs::list(
            &f.ctx,
            Caller::Local,
            query(many.to_str().unwrap(), Some(kind)),
        )
        .unwrap()
    };

    let full = list(FsKind::File);
    assert_eq!((full.entries.len(), full.truncated), (cap, false));
    fs::write(many.join("f9999"), "").unwrap();
    let cut = list(FsKind::File);
    assert_eq!((cut.entries.len(), cut.truncated), (cap, true));
    // The first names in sort order are kept, not the first read.
    assert_eq!(cut.entries.first().unwrap().name, "f0000");
    assert_eq!(cut.entries.last().unwrap().name, format!("f{:04}", cap - 1));
    // Folders only: the files are not names of the list, and not a cut.
    let dirs = list(FsKind::Dir);
    assert_eq!((dirs.entries.len(), dirs.truncated), (0, false));

    // Folders first, then by name without regard to case; dot entries never.
    let sorted = f.world.root().join("home/sorted");
    for d in ["b", "A", "c", ".hidden"] {
        fs::create_dir_all(sorted.join(d)).unwrap();
    }
    for file in ["a.txt", "B.txt", ".dot"] {
        fs::write(sorted.join(file), "").unwrap();
    }
    symlink(sorted.join("A"), sorted.join("link-to-dir")).unwrap();
    symlink(sorted.join("missing"), sorted.join("dangling")).unwrap();
    let l = host_fs::list(
        &f.ctx,
        device(),
        query(sorted.to_str().unwrap(), Some(FsKind::File)),
    )
    .unwrap();
    let got: Vec<(&str, bool)> = l.entries.iter().map(|e| (e.name.as_str(), e.dir)).collect();
    assert_eq!(
        got,
        [
            ("A", true),
            ("b", true),
            ("c", true),
            ("link-to-dir", true),
            ("a.txt", false),
            ("B.txt", false),
            ("dangling", false)
        ]
    );
    // The default is folders only.
    let l = host_fs::list(&f.ctx, device(), query(sorted.to_str().unwrap(), None)).unwrap();
    assert_eq!(l.entries.len(), 4);

    // A folder of dot files is not read to its end.
    let dots = f.world.root().join("home/dots");
    fs::create_dir_all(&dots).unwrap();
    for i in 0..(FS_ENTRIES_MAX as usize * 10 + 50) {
        fs::write(dots.join(format!(".d{i}")), "").unwrap();
    }
    let l = host_fs::list(
        &f.ctx,
        device(),
        query(dots.to_str().unwrap(), Some(FsKind::File)),
    )
    .unwrap();
    assert!(l.truncated && l.entries.is_empty());
}

#[test]
fn test_a_listing_walks_at_most_its_budget_of_links() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    game_dirs(&f, &[&f.world.root().join("home")]);
    let target = f.world.root().join("home/target");
    let many = f.world.root().join("home/links");
    fs::create_dir_all(&target).unwrap();
    fs::create_dir_all(&many).unwrap();
    let budget = host_fs::LINK_WALKS_MAX;
    for i in 0..budget + 10 {
        symlink(&target, many.join(format!("l{i:04}"))).unwrap();
    }
    let walks = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let seen = std::rc::Rc::clone(&walks);
    podstage_core::fsx::failpoint::set_hook(move |at, p| {
        if at == "walk" && p == std::path::Path::new("/") {
            seen.set(seen.get() + 1);
        }
    });
    let list = |path: &std::path::Path, kind| {
        host_fs::list(&f.ctx, device(), query(path.to_str().unwrap(), Some(kind)))
    };
    // The walks of a listing without links: the roots and the folder.
    list(&target, FsKind::File).unwrap();
    let base = walks.replace(0);
    let files = list(&many, FsKind::File);
    let counted = walks.replace(0);
    let dirs = list(&many, FsKind::Dir);
    podstage_core::fsx::failpoint::clear_hook();
    let files = files.unwrap();
    // One more per link, up to the budget.
    assert_eq!(counted, base + budget);
    assert_eq!(walks.get(), base + budget);
    // A link past the budget is listed, never judged: not enterable.
    let enterable = files.entries.iter().filter(|e| e.dir).count();
    assert_eq!((enterable, files.entries.len()), (budget, budget + 10));
    assert!(!files.truncated);
    // Folders only: the unjudged links may be folders, so the list is cut.
    let dirs = dirs.unwrap();
    assert_eq!((dirs.entries.len(), dirs.truncated), (budget, true));
}

#[test]
fn test_a_listing_spends_at_most_its_budget_of_opens_on_links() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    game_dirs(&f, &[&f.world.root().join("home")]);
    let long = f.world.root().join("home/long");
    let flat = f.world.root().join("home/flat");
    fs::create_dir_all(long.join("s")).unwrap();
    fs::create_dir_all(&flat).unwrap();
    // Each link's target opens `s` some 800 times: 40 such links cost
    // some 32000 opens without a budget.
    let target = format!("{}s", "s/../".repeat(800));
    for i in 0..40 {
        symlink(&target, long.join(format!("l{i:02}"))).unwrap();
    }
    let opens = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let seen = std::rc::Rc::clone(&opens);
    podstage_core::fsx::failpoint::set_hook(move |at, _| {
        if at == "walk" {
            seen.set(seen.get() + 1);
        }
    });
    let list = |path: &std::path::Path, kind| {
        host_fs::list(&f.ctx, device(), query(path.to_str().unwrap(), Some(kind)))
    };
    // The opens of a listing without links at the same depth.
    list(&flat, FsKind::File).unwrap();
    let base = opens.replace(0);
    let files = list(&long, FsKind::File).unwrap();
    let spent = opens.replace(0);
    let dirs = list(&long, FsKind::Dir).unwrap();
    podstage_core::fsx::failpoint::clear_hook();
    assert!(spent <= base + host_fs::LINK_OPENS_MAX as usize, "{spent}");
    // The links walked lead to `s`; the rest are listed as not enterable.
    let walked = files.entries.iter().filter(|e| e.dir).count() - 1;
    assert!((1..40).contains(&walked), "{walked}");
    assert_eq!(files.entries.len(), 41);
    assert!(dirs.truncated);
    assert_eq!(dirs.entries.len(), walked + 1);
}

/// The host's own Steam library is podstage's: no root to browse, where
/// the desktop's libraries are. Below cargo's target folder: a library in
/// a folder the system empties is refused.
#[test]
fn test_the_shared_steam_library_is_no_root() {
    covers!("F-PRV-12", "F-GAC-08");
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let ctx = podstage_testkit::ctx(&root);
    let desktop = ctx.paths.home.clone().unwrap().join(".local/share/Steam");
    fs::create_dir_all(desktop.join("steamapps")).unwrap();
    fs::write(desktop.join("libraryfolder.vdf"), "").unwrap();
    let shared = root.join("steam");
    steam::shared::make(&shared).unwrap();
    config::update(&ctx, |c| {
        c.host.steam_library = Some(shared.to_str().unwrap().to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(steam::libraries::host(&ctx).unwrap().folders.len(), 2);
    let roots = host_fs::roots(&ctx, &Caller::Local).unwrap();
    assert!(roots.contains(&desktop), "{roots:?}");
    assert!(!roots.contains(&shared), "{roots:?}");
}

#[test]
fn test_missing_part_then_dotdot_cannot_reach_a_home() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    let home = f.world.root().join("home");
    let homes = f.ctx.paths.data_dir.join("homes");
    fs::create_dir_all(homes.join("stream-a")).unwrap();
    for path in [
        home.join("nothing/../../data/homes/stream-a"),
        home.join("nothing/deeper/../../../data/homes/stream-a"),
        home.join("games/example/gone/../../../../data/homes/stream-a"),
    ] {
        for caller in [device(), Caller::Local] {
            let e = host_fs::list(&f.ctx, caller.clone(), query(path.to_str().unwrap(), None))
                .unwrap_err();
            assert_eq!(e.code, Code::Forbidden, "{}: {e}", path.display());
            f.no_path(&e);
            let e =
                host_fs::check_path(&f.ctx, &caller, path.to_str().unwrap(), "path").unwrap_err();
            assert_eq!(e.code, Code::Forbidden, "{}: {e}", path.display());
        }
    }
}

#[test]
fn test_device_cannot_list_the_program_folders_inside_the_home() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    // The home and the one game folder are the world's root, so data,
    // config and runtime are plain folders inside a root.
    let root = f.world.root().to_owned();
    game_dirs(&f, &[&root]);
    let mut ctx = f.ctx.clone();
    ctx.paths.home = Some(root.clone());
    fs::create_dir_all(root.join("data/own")).unwrap();
    fs::create_dir_all(root.join("data/saves")).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    assert_eq!(
        host_fs::roots(&ctx, &Caller::Local).unwrap(),
        std::slice::from_ref(&root)
    );
    let mut texts = std::collections::BTreeSet::new();
    for path in ["data", "data/own", "data/saves", "config"] {
        let p = root.join(path);
        let e = host_fs::list(&ctx, device(), query(p.to_str().unwrap(), None)).unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{path}: {e}");
        texts.insert(e.detail);
        // The local caller is not held back by this fence.
        assert!(host_fs::check_path(&ctx, &Caller::Local, p.to_str().unwrap(), "path").is_ok());
    }
    // One text for a device whatever the rule: the data folder, outside the
    // roots, a dot folder.
    fs::create_dir_all(root.join(".hidden")).unwrap();
    for p in [root.join(".hidden"), PathBuf::from("/etc")] {
        let e = host_fs::list(&ctx, device(), query(p.to_str().unwrap(), None)).unwrap_err();
        texts.insert(e.detail);
    }
    assert_eq!(texts.len(), 1, "{texts:?}");
    let listing = host_fs::list(&ctx, device(), query(root.to_str().unwrap(), None)).unwrap();
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert!(names.contains(&"home") && !names.contains(&".hidden"));
}

#[test]
fn test_local_caller_gets_the_rule_a_device_does_not() {
    covers!("F-GAC-08", "R-GAM-19");
    let f = fix();
    let home = f.ctx.paths.data_dir.join("homes/stream-a");
    fs::create_dir_all(&home).unwrap();
    let path = home.to_str().unwrap();
    let local = host_fs::list(&f.ctx, Caller::Local, query(path, None)).unwrap_err();
    let remote = host_fs::list(&f.ctx, device(), query(path, None)).unwrap_err();
    assert_eq!(
        (local.code, remote.code),
        (Code::Forbidden, Code::Forbidden)
    );
    assert!(local.detail.contains("sandbox HOME"), "{local}");
    assert!(!remote.detail.contains("HOME"), "{remote}");
    // The listing is roots-only for the local caller as well.
    let outside = f.world.root().join("elsewhere");
    fs::create_dir_all(&outside).unwrap();
    let e = host_fs::list(
        &f.ctx,
        Caller::Local,
        query(outside.to_str().unwrap(), None),
    )
    .unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
}

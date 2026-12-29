//! [`walk`]: links, the bound, refusals before the touch, missing names and
//! the seam between a judgement and the open.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;

use crate::fsx::{Kind, LINKS_MAX, Place, Stop, Walked, errno_name, failpoint, fold, walk};

fn root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::Builder::new().prefix("walk-").tempdir().unwrap();
    let real = dir.path().canonicalize().unwrap();
    (dir, real)
}

/// The walk of `path` with a judge that refuses what `refuse` says, at
/// both places, and every path the walk was about to open.
fn walk_with(
    path: &Path,
    refuse: impl Fn(&Path) -> bool,
    stop: &[PathBuf],
) -> (io::Result<Walked<&'static str>>, Vec<PathBuf>) {
    let touched = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&touched);
    failpoint::set_hook(move |at, p| {
        if at == "walk" {
            seen.borrow_mut().push(p.to_path_buf());
        }
    });
    let judge = |p: &Path, _: Place| refuse(p).then_some("refused");
    let walked = walk(path, &judge, stop);
    failpoint::clear_hook();
    let touched = touched.borrow().clone();
    (walked, touched)
}

fn found(walked: io::Result<Walked<&'static str>>) -> (PathBuf, Kind, Option<String>) {
    match walked.unwrap() {
        Walked::Found(r) => (
            r.real,
            r.kind,
            r.name.map(|n| n.to_string_lossy().into_owned()),
        ),
        other => panic!("not found: {other:?}"),
    }
}

#[test]
fn test_walk_follows_absolute_and_relative_links() {
    let (_dir, root) = root();
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir_all(root.join("x")).unwrap();
    fs::write(root.join("a/b/file"), "x").unwrap();
    symlink(root.join("a"), root.join("abs")).unwrap();
    symlink("a/b", root.join("rel")).unwrap();
    // `..` in a target returns to the folder walked, not to a text parent.
    symlink("../a/b/../b", root.join("x/up")).unwrap();
    let file = (root.join("a/b/file"), Kind::Regular, Some("file".into()));
    let dir = (root.join("a/b"), Kind::Dir, None);
    let none = |_: &Path| false;
    assert_eq!(found(walk_with(&root.join("abs/b"), none, &[]).0), dir);
    assert_eq!(found(walk_with(&root.join("rel"), none, &[]).0), dir);
    assert_eq!(found(walk_with(&root.join("x/up/file"), none, &[]).0), file);
    // The path as written is folded by text first.
    let written = root.join("abs/./b/../b/file");
    assert_eq!(found(walk_with(&written, none, &[]).0), file);
    // `..` above `/` stays at `/`.
    let deep = "../".repeat(root.components().count() + 2);
    symlink(&deep, root.join("top")).unwrap();
    assert_eq!(
        found(walk_with(&root.join("top"), none, &[]).0),
        (PathBuf::from("/"), Kind::Dir, None)
    );
    assert!(walk(Path::new("relative"), &|_, _| None::<()>, &[]).is_err());
}

#[test]
fn test_walk_follows_a_chain_and_stops_at_the_bound() {
    let (_dir, root) = root();
    fs::create_dir_all(root.join("a")).unwrap();
    symlink(root.join("l2"), root.join("l1")).unwrap();
    symlink("a", root.join("l2")).unwrap();
    let none = |_: &Path| false;
    assert_eq!(
        found(walk_with(&root.join("l1"), none, &[]).0).0,
        root.join("a")
    );
    // A loop runs into the bound.
    symlink("m2", root.join("m1")).unwrap();
    symlink("m1", root.join("m2")).unwrap();
    let (walked, _) = walk_with(&root.join("m1/x"), none, &[]);
    assert!(matches!(walked, Ok(Walked::Refused(Stop::Bound))));
    // LINKS_MAX links pass, one more does not.
    for i in 0..LINKS_MAX {
        symlink(format!("c{}", i + 1), root.join(format!("c{i}"))).unwrap();
    }
    symlink("a", root.join(format!("c{LINKS_MAX}"))).unwrap();
    assert_eq!(
        found(walk_with(&root.join("c1"), none, &[]).0).0,
        root.join("a")
    );
    let (walked, _) = walk_with(&root.join("c0"), none, &[]);
    assert!(matches!(walked, Ok(Walked::Refused(Stop::Bound))));
}

#[test]
fn test_walk_never_touches_a_refused_place() {
    let (_dir, root) = root();
    let fence = root.join("fence");
    fs::create_dir_all(fence.join("dir")).unwrap();
    fs::write(fence.join("file"), "x").unwrap();
    symlink(fence.join("dir"), root.join("link-in")).unwrap();
    symlink(fence.join("missing"), root.join("dangling-in")).unwrap();
    symlink("fence/file", root.join("rel-in")).unwrap();
    symlink(root.join("hop2"), root.join("hop1")).unwrap();
    symlink(fence.join("dir"), root.join("hop2")).unwrap();
    let fenced = |p: &Path| p.starts_with(&fence);
    for path in [
        fence.clone(),
        fence.join("dir"),
        fence.join("file"),
        fence.join("missing"),
        fence.join("dir/x"),
        root.join("link-in"),
        root.join("link-in/x"),
        root.join("dangling-in"),
        root.join("dangling-in/x"),
        root.join("rel-in"),
        root.join("hop1/x"),
        root.join("x/../fence/dir"),
    ] {
        let (walked, touched) = walk_with(&path, fenced, &[]);
        assert!(
            matches!(walked, Ok(Walked::Refused(Stop::Judged("refused")))),
            "{}: {walked:?}",
            path.display()
        );
        assert!(!touched.iter().any(|p| fenced(p)), "{touched:?}");
    }
}

#[test]
fn test_walk_refuses_a_candidate_at_any_position_before_the_touch() {
    let (_dir, root) = root();
    fs::create_dir_all(root.join("a/p/b")).unwrap();
    symlink(root.join("a/p"), root.join("l")).unwrap();
    symlink("a/p/b", root.join("l2")).unwrap();
    let first: PathBuf = root.components().take(2).collect();
    for (path, refused) in [
        (root.join("a/p/b"), root.join("a/p/b")),
        (root.join("a/p/b"), PathBuf::from("/")),
        (root.join("a/p/b"), first),
        (root.join("a/p/b"), root.join("a/p")),
        (root.join("l2"), root.join("a/p/b")),
        (root.join("l/b"), root.join("a/p")),
    ] {
        let (walked, touched) = walk_with(&path, |p| p == refused, &[]);
        assert!(
            matches!(walked, Ok(Walked::Refused(Stop::Judged(_)))),
            "{} at {}: {walked:?}",
            path.display(),
            refused.display()
        );
        assert!(
            !touched.iter().any(|p| p.starts_with(&refused)),
            "{touched:?}"
        );
    }
}

#[test]
fn test_walk_answers_missing_where_a_component_is_absent() {
    let (_dir, root) = root();
    fs::create_dir_all(root.join("a")).unwrap();
    fs::write(root.join("a/file"), "x").unwrap();
    symlink(root.join("a/gone"), root.join("dangling")).unwrap();
    let none = |_: &Path| false;
    for (path, missing) in [
        (root.join("nothing/x/y"), root.join("nothing/x/y")),
        (root.join("a/nothing/y"), root.join("a/nothing/y")),
        (root.join("a/nothing"), root.join("a/nothing")),
        (root.join("dangling/y"), root.join("a/gone/y")),
    ] {
        match walk_with(&path, none, &[]).0.unwrap() {
            Walked::Missing(p) => assert_eq!(p, missing),
            other => panic!("{}: {other:?}", path.display()),
        }
    }
    // A missing name whose whole path is refused is the refusal.
    let (walked, _) = walk_with(&root.join("dangling/y"), |p| p.ends_with("gone/y"), &[]);
    assert!(matches!(walked, Ok(Walked::Refused(Stop::Judged(_)))));
    // A file on the way is no folder.
    let e = walk_with(&root.join("a/file/x"), none, &[]).0.unwrap_err();
    assert_eq!(e.raw_os_error(), Some(Errno::NOTDIR.raw_os_error()));
    // An error on the way answers as the whole path when that is refused.
    let locked = root.join("locked");
    fs::create_dir_all(locked.join("sub")).unwrap();
    symlink("locked/sub/x", root.join("to-locked")).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&locked).is_err() {
        let e = walk_with(&root.join("to-locked"), none, &[]).0.unwrap_err();
        assert_eq!(errno_name(&e), "EACCES");
        let refuse = |p: &Path| p.starts_with(locked.join("sub/x"));
        let (walked, _) = walk_with(&root.join("to-locked"), refuse, &[]);
        assert!(matches!(walked, Ok(Walked::Refused(Stop::Judged(_)))));
    }
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn test_walk_does_not_follow_a_link_below_a_stop() {
    let (_dir, root) = root();
    let w = root.join("w");
    fs::create_dir_all(&w).unwrap();
    fs::create_dir_all(root.join("a")).unwrap();
    fs::write(w.join("f"), "x").unwrap();
    symlink(root.join("a"), w.join("l")).unwrap();
    symlink(&w, root.join("alias")).unwrap();
    let none = |_: &Path| false;
    let stop = std::slice::from_ref(&w);
    let (walked, _) = walk_with(&w.join("l/x"), none, stop);
    assert!(matches!(walked, Ok(Walked::Refused(Stop::Link))));
    assert_eq!(
        found(walk_with(&w.join("l"), none, stop).0),
        (w.join("l"), Kind::Link, Some("l".into()))
    );
    // A link in front of the folder is followed.
    assert_eq!(
        found(walk_with(&root.join("alias/f"), none, stop).0).0,
        w.join("f")
    );
    // Without the stop the link below is followed.
    assert!(matches!(
        walk_with(&w.join("l/x"), none, &[]).0,
        Ok(Walked::Missing(_))
    ));
}

#[test]
fn test_walk_judges_a_component_swapped_at_the_seam() {
    let (_dir, root) = root();
    let fence = root.join("fence");
    fs::create_dir_all(fence.join("secret")).unwrap();
    let swap = root.join("s");
    let fenced = |p: &Path| p.starts_with(&fence);
    for target in [fence.join("secret"), fence.join("missing")] {
        fs::create_dir_all(swap.join("x")).unwrap();
        let (at, to) = (swap.clone(), target.clone());
        failpoint::set_hook(move |name, p| {
            if name == "walk" && p == at && !at.is_symlink() {
                fs::remove_dir_all(&at).unwrap();
                symlink(&to, &at).unwrap();
            }
        });
        let walked = walk(&swap.join("x"), &|p, _| fenced(p).then_some(()), &[]);
        failpoint::clear_hook();
        assert!(
            matches!(walked, Ok(Walked::Refused(Stop::Judged(())))),
            "{walked:?}"
        );
        fs::remove_file(&swap).unwrap();
    }
    // A folder moved into the refused place after it was opened: the path
    // read back from the descriptor is judged.
    let moved = root.join("d");
    fs::create_dir_all(&moved).unwrap();
    fs::write(moved.join("x"), "x").unwrap();
    let (at, from, to) = (moved.join("x"), moved.clone(), fence.join("d"));
    failpoint::set_hook(move |name, p| {
        if name == "walk" && p == at && from.exists() {
            fs::rename(&from, &to).unwrap();
        }
    });
    let walked = walk(&moved.join("x"), &|p, _| fenced(p).then_some(()), &[]);
    failpoint::clear_hook();
    assert!(
        matches!(walked, Ok(Walked::Refused(Stop::Judged(())))),
        "{walked:?}"
    );
}

#[test]
fn test_walk_opens_a_component_as_a_folder_first() {
    // `O_DIRECTORY` on the first open makes the kernel trigger an automount
    // at the last component; a file and a link open on the second try, the
    // link as itself.
    let (_dir, root) = root();
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::write(root.join("file"), "x").unwrap();
    symlink(root.join("dir"), root.join("link")).unwrap();
    let parent = rustix::fs::openat(
        rustix::fs::CWD,
        &root,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap();
    for (name, kind, tries) in [
        ("dir", Some(Kind::Dir), 1),
        ("file", Some(Kind::Regular), 2),
        ("link", Some(Kind::Link), 2),
        ("missing", None, 1),
    ] {
        let flags = RefCell::new(Vec::new());
        let opened = super::open_dir_first(|f| {
            flags.borrow_mut().push(f);
            rustix::fs::openat(&parent, name, f, Mode::empty())
        });
        let flags = flags.into_inner();
        assert_eq!(flags.len(), tries, "{name}");
        assert!(flags[0].contains(OFlags::DIRECTORY | OFlags::PATH | OFlags::NOFOLLOW));
        if tries == 2 {
            assert!(!flags[1].contains(OFlags::DIRECTORY), "{name}");
            assert!(flags[1].contains(OFlags::PATH | OFlags::NOFOLLOW), "{name}");
        }
        match (opened, kind) {
            (Ok(fd), Some(kind)) => {
                let st = rustix::fs::fstat(&fd).unwrap();
                assert_eq!(super::kind_of(st.st_mode), kind, "{name}");
            }
            (Err(e), None) => assert_eq!(e, Errno::NOENT),
            (other, _) => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn test_walk_opens_every_component_as_a_folder_first() {
    // Pinned through `walk`: each component's first open asks for a folder
    // (an automount at the last component is triggered); a file and a link
    // open again without it. A plain open here reads a drive not yet
    // mounted as empty or missing, and no other test sees it.
    let (_dir, root) = root();
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::write(root.join("dir/file"), "x").unwrap();
    symlink(root.join("dir"), root.join("link")).unwrap();
    let opens = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&opens);
    failpoint::set_hook(move |at, p| {
        if at.starts_with("walk open") {
            seen.borrow_mut().push((at.to_owned(), p.to_path_buf()));
        }
    });
    let walked = walk(&root.join("link/file"), &|_, _| None::<()>, &[]);
    failpoint::clear_hook();
    assert!(matches!(walked, Ok(Walked::Found(_))), "{walked:?}");
    let opens = opens.take();
    let mut firsts = Vec::new();
    for (at, p) in &opens {
        if !firsts.iter().any(|(_, q)| q == p) {
            firsts.push((at.clone(), p.clone()));
        }
    }
    assert!(firsts.len() > 3, "{opens:?}");
    assert!(
        firsts.iter().all(|(at, _)| at == "walk open folder"),
        "{opens:?}"
    );
    for again in [root.join("link"), root.join("dir/file")] {
        let tries: Vec<&str> = opens
            .iter()
            .filter(|(_, p)| *p == again)
            .map(|(at, _)| at.as_str())
            .collect();
        assert_eq!(
            tries,
            ["walk open folder", "walk open"],
            "{}",
            again.display()
        );
    }
}

#[test]
fn test_walk_within_spends_its_budget_of_opens() {
    let (_dir, root) = root();
    fs::create_dir_all(root.join("a/b")).unwrap();
    let depth = root.components().count() as u32 + 2;
    // `/` and each component of `root/a/b`: one open each.
    let mut opens = 100;
    let walked = super::walk_within(&root.join("a/b"), &|_, _| None::<()>, &[], &mut opens);
    assert!(matches!(walked, Ok(Walked::Found(_))));
    assert_eq!(opens, 100 - depth);
    // One open short: the walk stops before it, as past the link bound.
    let mut opens = depth - 1;
    let walked = super::walk_within(&root.join("a/b"), &|_, _| None::<()>, &[], &mut opens);
    assert!(
        matches!(walked, Ok(Walked::Refused(Stop::Bound))),
        "{walked:?}"
    );
    assert_eq!(opens, 0);
}

#[test]
fn test_fold_and_errno_name() {
    for (raw, folded) in [
        ("/a/./b/../c", "/a/c"),
        ("/../..", "/"),
        ("/a/b/../../..", "/"),
        ("../a", "../a"),
    ] {
        assert_eq!(fold(Path::new(raw)), Path::new(folded), "{raw}");
    }
    let e = io::Error::from_raw_os_error(Errno::ACCESS.raw_os_error());
    assert_eq!(errno_name(&e), "EACCES");
    assert_eq!(errno_name(&io::Error::other("x")), "no errno");
}

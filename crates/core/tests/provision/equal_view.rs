//! What a session sees of a game before and after the equal files of its
//! overlay upper went: on a real overlay mount, and for random trees by the
//! rules of an overlay.

use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::os::unix::fs::{FileTypeExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use podstage_testkit::covers;
use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::equal::{World, mark, whiteout};

/// Runs `script` in the merged folder of an overlay of the game's library
/// and its upper, mounted as rootless podman mounts it, in a user and mount
/// namespace of its own; None where this process may make none.
fn in_overlay(w: &World, script: &str) -> Option<String> {
    let lower = w.desktop.ancestors().nth(2).unwrap();
    let upper = w.upper.ancestors().nth(2).unwrap();
    let work = upper.parent().unwrap().join("work");
    let merged = w.s.at("merged");
    for dir in [&work, &merged] {
        fs::create_dir_all(dir).unwrap();
    }
    let mount = "mount -t overlay overlay -o \
                 \"lowerdir=$1,upperdir=$2,workdir=$3,userxattr\" \"$4\" || exit 77; \
                 cd \"$4/common/Sample Quest\" || exit 1; ";
    let out = Command::new("unshare")
        .args(["-Urm", "sh", "-euc", &format!("{mount}{script}"), "sh"])
        .args([lower, upper, &work, &merged])
        .output()
        .unwrap();
    // The kernel leaves a folder of mode 0 there, which a removal of the
    // world cannot read.
    let left = work.join("work");
    if left.exists() {
        fs::set_permissions(&left, Permissions::from_mode(0o700)).unwrap();
    }
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    match out.status.code() {
        Some(0) => Some(text(&out.stdout)),
        _ if !w.s.at("probed").exists() => {
            eprintln!("skipped, no overlay mount here: {}", text(&out.stderr));
            None
        }
        _ => panic!("{}{}", text(&out.stdout), text(&out.stderr)),
    }
}

const LIST: &str = "find . -printf '%P %y %m %U %G %s %l\\n' | sed 's/ d \\(.*\\) [0-9]* $/ d \\1/' \
                    | sort; find . -type f -exec sha256sum {} + | sort -k 2";

/// An update made in a session of its own, then on the desktop, seen
/// through a real overlay.
#[test]
fn test_a_real_overlay_shows_the_same_before_and_after() {
    covers!("F-PRV-04", "R-PRV-02");
    let w = World::new();
    let Some(_) = in_overlay(&w, "true") else {
        return;
    };
    fs::write(w.s.at("probed"), "").unwrap();
    for (rel, text) in [
        ("a.pak", "old a"),
        ("dir/b.pak", "old b"),
        ("dir/same", "same"),
        ("gone/x", "x"),
        ("hidden/x", "x"),
        ("replaced/x", "x"),
        ("mode", "mode"),
    ] {
        super::scene::put(w.desktop.join(rel), text.as_bytes());
    }
    symlink("a.pak", w.desktop.join("link")).unwrap();
    // The update in the session, with a mod, a save and removals.
    in_overlay(
        &w,
        "printf 'new a' > a.pak; printf 'new b' > dir/b.pak; mkdir -p fresh/deep; \
         printf new > fresh/deep/c; printf new > fresh/d; rm -r gone; rm -r hidden; \
         rm -r replaced; mkdir replaced; printf y > replaced/y; printf mod > dir/mod; \
         chmod 700 mode; ln -sf dir/same link; printf 'set me' > settings; \
         printf same > dir/tmp; mv dir/tmp dir/same; mkdir saves; printf s > saves/s",
    )
    .unwrap();
    // The same update on the desktop: `gone` went, `hidden` did not.
    for (rel, text) in [
        ("a.pak", "new a"),
        ("dir/b.pak", "new b"),
        ("fresh/deep/c", "new"),
        ("fresh/d", "new"),
        ("replaced/y", "y"),
        ("settings", "set to"),
    ] {
        super::scene::put(w.desktop.join(rel), text.as_bytes());
    }
    fs::remove_dir_all(w.desktop.join("gone")).unwrap();

    let before = in_overlay(&w, LIST).unwrap();
    for shown in ["dir/mod f", "replaced/y f", "mode f 700", "link l"] {
        assert!(before.contains(shown), "{before}");
    }
    let hidden = |s: &str| !s.contains("replaced/x") && !s.contains("hidden");
    assert!(hidden(&before), "{before}");
    let (report, lines) = w.run();
    let after = in_overlay(&w, LIST).unwrap();
    assert_eq!(after, before);
    // a.pak, b.pak, same and, where the kernel does not make a new folder
    // opaque, both files of `fresh`.
    assert!(report.equal_files_dropped >= 3, "{lines:#?}");
    for gone in ["a.pak", "dir/b.pak", "dir/same", "gone"] {
        assert!(!there(&w.upper.join(gone)), "{gone}");
    }
    for kept in ["dir/mod", "hidden", "replaced/y", "mode", "settings"] {
        assert!(there(&w.upper.join(kept)), "{kept}");
    }
}

fn there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// What stands at a name of a random tree. `Whiteout` and an opaque folder
/// are a folder's or nothing in the desktop's library.
#[derive(Debug, Clone)]
enum Node {
    File(u8, bool),
    Link,
    Whiteout,
    Dir(bool, bool, Vec<(usize, Node)>),
}

const NAMES: [&str; 4] = ["a", "b", "c", "d"];

fn node() -> impl Strategy<Value = Node> {
    let leaf = prop_oneof![
        6 => (0..2u8, prop::bool::weighted(0.2)).prop_map(|(b, x)| Node::File(b, x)),
        1 => Just(Node::Link),
        2 => Just(Node::Whiteout),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        let odd = || prop::bool::weighted(0.2);
        (odd(), odd(), children(inner)).prop_map(|(o, m, c)| Node::Dir(o, m, c))
    })
}

fn children(of: impl Strategy<Value = Node>) -> impl Strategy<Value = Vec<(usize, Node)>> {
    prop::collection::vec((0..NAMES.len(), of), 0..5)
}

fn plant(dir: &Path, nodes: &[(usize, Node)], upper: bool) {
    fs::create_dir_all(dir).unwrap();
    for (name, node) in nodes {
        let path = dir.join(NAMES[*name]);
        if there(&path) {
            continue;
        }
        let mode = |odd: bool, mode: u32| Permissions::from_mode(if odd { 0o700 } else { mode });
        match node {
            Node::File(byte, odd) => {
                fs::write(&path, [*byte; 3]).unwrap();
                fs::set_permissions(&path, mode(*odd, 0o644)).unwrap();
            }
            Node::Link => symlink("a", &path).unwrap(),
            Node::Whiteout if upper => whiteout(&path),
            Node::Whiteout => {}
            Node::Dir(opaque, odd, below) => {
                plant(&path, below, upper);
                fs::set_permissions(&path, mode(*odd, 0o755)).unwrap();
                if *opaque && upper {
                    mark(&path, "user.overlay.opaque");
                }
            }
        }
    }
}

/// What an overlay shows of `upper` over `lower` below `at`: one line per
/// entry with its kind, mode and content.
fn view(upper: Option<&Path>, lower: Option<&Path>, at: &Path, out: &mut Vec<String>) {
    let mut names = BTreeSet::new();
    for dir in [upper, lower].into_iter().flatten() {
        names.extend(fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()));
    }
    let entry = |dir: Option<&Path>, name: &std::ffi::OsStr| {
        let path = dir?.join(name);
        let meta = fs::symlink_metadata(&path).ok()?;
        Some((path, meta))
    };
    for name in names {
        let (up, low) = (entry(upper, &name), entry(lower, &name));
        let Some((path, meta)) = up.as_ref().or(low.as_ref()) else {
            continue;
        };
        if meta.file_type().is_char_device() {
            continue;
        }
        let at = at.join(&name);
        let what = if meta.is_file() {
            format!("{:?}", fs::read(path).unwrap())
        } else {
            format!("{:?}", fs::read_link(path).ok())
        };
        out.push(format!("{at:?} {:o} {what}", meta.permissions().mode()));
        if meta.is_dir() {
            let dir = |e: &Option<(PathBuf, fs::Metadata)>| {
                let (path, meta) = e.as_ref()?;
                meta.is_dir().then(|| path.clone())
            };
            let opaque =
                |path: &Path| rustix::fs::getxattr_query(path, "user.overlay.opaque").is_ok();
            let up = dir(&up);
            let low = if up.as_deref().is_some_and(opaque) {
                None
            } else {
                dir(&low)
            };
            view(up.as_deref(), low.as_deref(), &at, out);
        }
    }
}

/// Random trees on both sides: the view stays, and a second run finds
/// nothing more to drop.
#[test]
fn test_the_view_of_random_trees_stays() {
    covers!("F-PRV-04");
    let w = World::new();
    let shown = || {
        let mut out = Vec::new();
        let upper = there(&w.upper).then_some(w.upper.as_path());
        view(upper, Some(&w.desktop), Path::new(""), &mut out);
        out
    };
    let config = ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::with_cases(96)
    };
    let trees = (children(node()), children(node()));
    TestRunner::new(config)
        .run(&trees, |(theirs, own)| {
            for dir in [&w.desktop, &w.upper] {
                if there(dir) {
                    fs::remove_dir_all(dir).unwrap();
                }
            }
            plant(&w.desktop, &theirs, false);
            plant(&w.upper, &own, true);
            let before = shown();
            w.run();
            prop_assert_eq!(shown(), before);
            let (again, _) = w.run();
            prop_assert_eq!(again.equal_files_dropped, 0);
            Ok(())
        })
        .unwrap();
}

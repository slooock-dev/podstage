//! The link check compares folders, not spellings: a folder another
//! sandbox's container can write is found under any spelling, and so is
//! a row, bind source or HOME below it. Each case: sandbox A writes a
//! folder, its container replaced `Example Game` there by a link to a
//! private folder, sandbox B names that game folder in another spelling.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::games::mounts::Cause;
use podstage_core::podman::argv::{Bind, Mode, Parts};
use podstage_proto::Code;
use podstage_testkit::covers;

use crate::scene::{Scene, dir, left, mounts, put, rw, scene, sid, two};

/// The link A's container planted: `games/Example Game` in `games` (as
/// it resolves) now points at `private`.
fn plant(s: &Scene, games: &Path) -> PathBuf {
    let private = dir(&s.root().join("private"));
    put(&private.join("id_key"), b"secret");
    symlink(&private, games.join("Example Game")).unwrap();
    games.join("Example Game")
}

fn gather_b(s: &Scene, parts: Parts) -> Vec<(PathBuf, Cause)> {
    left(&s.gather(&sid("stream-b"), Mode::Stream, parts).unwrap())
}

#[test]
fn test_writable_folder_is_found_in_any_spelling() {
    covers!("R-RUN-20");
    // The writable row is a link: A writes `alias`, which points at
    // `disk/Games`; B names the game below the target.
    let s = scene("amd");
    let games = dir(&s.root().join("disk/Games"));
    let alias = s.root().join("alias");
    symlink(&games, &alias).unwrap();
    let game = plant(&s, &games);
    two(&s, &rw(&alias), "");
    let inside = Cause::LinkInside(fs::canonicalize(&games).unwrap());
    assert_eq!(
        gather_b(&s, mounts(&[(&game, false)])),
        [(game.clone(), inside.clone())]
    );
    // The same folder as a bind source and below B's HOME refuses.
    let mut parts = Parts::default();
    parts.binds.push(Bind {
        host: game.join("id_key"),
        dest: "/run/podstage-saves/x".into(),
        read_only: true,
    });
    let b = sid("stream-b");
    let e = s.gather_bare(&b, Mode::Stream, parts).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    // Spelled below `disk/Games`, the HOME would make A's entry hold it:
    // no mount of A then. Through a link of its own it is B's alone.
    let to_game = s.root().join("to-game");
    symlink(&game, &to_game).unwrap();
    two(
        &s,
        &rw(&alias),
        &format!("home = {:?}", to_game.to_str().unwrap()),
    );
    let e = s.gather_bare(&b, Mode::Stream, Parts::default());
    assert_eq!(e.unwrap_err().code, Code::Invalid);

    // A link in the middle of the writable row's path: A writes
    // `via/Games`, `via` points at `disk2`.
    let s = scene("amd");
    let games = dir(&s.root().join("disk2/Games"));
    symlink(s.root().join("disk2"), s.root().join("via")).unwrap();
    let game = plant(&s, &games);
    two(&s, &rw(&s.root().join("via/Games")), "");
    let inside = Cause::LinkInside(fs::canonicalize(&games).unwrap());
    assert_eq!(gather_b(&s, mounts(&[(&game, false)])), [(game, inside)]);

    // A link in the middle of B's row: A writes `disk2/Games`, B names
    // the game through `via`.
    let s = scene("amd");
    let games = dir(&s.root().join("disk2/Games"));
    symlink(s.root().join("disk2"), s.root().join("via")).unwrap();
    plant(&s, &games);
    two(&s, &rw(&games), "");
    let game = s.root().join("via/Games/Example Game");
    let inside = Cause::LinkInside(fs::canonicalize(&games).unwrap());
    assert_eq!(gather_b(&s, mounts(&[(&game, false)])), [(game, inside)]);
}

/// `/home` links to `var/home` on image-based systems: each side may name
/// the folder in either spelling. Named through the same link on both
/// sides, it is found as well.
#[test]
fn test_home_and_var_home_name_one_folder() {
    covers!("R-RUN-20");
    for (outer, row) in [
        ("home/u/Games", "var/home/u/Games"),
        ("var/home/u/Games", "home/u/Games"),
        ("home/u/Games", "home/u/Games"),
    ] {
        let s = scene("amd");
        let host = dir(&s.root().join("h"));
        let games = dir(&host.join("var/home/u/Games"));
        symlink("var/home", host.join("home")).unwrap();
        plant(&s, &games);
        two(&s, &rw(&host.join(outer)), "");
        let game = host.join(row).join("Example Game");
        let inside = Cause::LinkInside(fs::canonicalize(&games).unwrap());
        assert_eq!(
            gather_b(&s, mounts(&[(&game, false)])),
            [(game, inside)],
            "{outer} {row}"
        );
    }
}

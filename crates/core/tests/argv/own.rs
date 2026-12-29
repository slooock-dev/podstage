//! The folders no session may see besides the program's records: another
//! sandbox's HOME (its Steam sign-in), the overlay storage and the saves.
//! A row there is left out naming the folder; a bind source there refuses
//! the start. The session's own HOME stays mountable; the saves are
//! `vaults.rs`'.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::games::mounts::Cause;
use podstage_core::podman::argv::{self, Bind, Parts};
use podstage_proto::Code;
use podstage_testkit::covers;

use crate::scene::{Scene, dir, kind_of, left, mounts, put, rw, scene, sid, two};

fn own(folder: &Path) -> Cause {
    Cause::OwnFolder(folder.to_path_buf())
}

/// Each row of stream-a's start, mounted alone: what is left out of it.
fn each(s: &Scene, rows: &[(&Path, bool)]) -> Vec<Vec<(PathBuf, Cause)>> {
    rows.iter()
        .map(|row| left(&s.stream(mounts(&[*row]))))
        .collect()
}

#[test]
fn test_other_sandbox_folders_are_never_mounted() {
    covers!("R-RUN-20");
    let s = scene("amd");
    two(&s, "", "");
    let other = s.w.homes().join("stream-b");
    let game = dir(&other.join("Games/Example Game"));
    let overlays = s.w.ctx.paths.overlays_dir();
    let in_overlays = dir(&overlays.join("x"));
    let saves = s.w.ctx.paths.saves_dir();
    let in_saves = dir(&saves.join("stream-b/demo-racer"));
    let got = each(
        &s,
        &[(&game, false), (&in_overlays, true), (&in_saves, false)],
    );
    assert_eq!(
        got,
        [
            vec![(game.clone(), own(&other))],
            vec![(in_overlays, own(&overlays))],
            vec![(in_saves.clone(), own(&saves))],
        ]
    );
    assert!(own(&other).detail().contains(other.to_str().unwrap()));

    // An extra mount that holds another sandbox's HOME: the cause names
    // that HOME, so a folder below it can be mounted instead.
    let homes = s.w.homes();
    two(
        &s,
        &format!("extra_mounts = [{:?}]", homes.to_str().unwrap()),
        "",
    );
    assert_eq!(left(&s.stream(Parts::default())), [(homes, own(&other))]);

    // Spelled through a link, the folder counts as it resolves.
    two(&s, "", "");
    let alias = s.root().join("to-b");
    symlink(&other, &alias).unwrap();
    let row = alias.join("Games");
    assert_eq!(each(&s, &[(&row, false)]), [vec![(row, own(&other))]]);

    // A bind source there refuses the start.
    for host in [game.join("x"), in_saves.join("x")] {
        put(&host, b"");
        let mut parts = Parts::default();
        parts.binds.push(Bind {
            host: host.clone(),
            dest: "/run/podstage-saves/x".into(),
            read_only: true,
        });
        let e = s.refused(parts);
        assert_eq!(e.code, Code::Invalid, "{}: {e}", host.display());
    }
}

/// The session's own HOME is no other sandbox's: a row below it is
/// mounted.
#[test]
fn test_own_home_stays_mountable() {
    covers!("R-RUN-20");
    let s = scene("amd");
    two(&s, "", "");
    let games = dir(&s.w.homes().join("stream-a/Games"));
    let spec = s.stream(mounts(&[(&games, false)]));
    assert!(left(&spec).is_empty(), "{:?}", spec.left_out);
    assert_eq!(kind_of(&argv::args(&spec), &games), Some("overlay"));
}

/// A sandbox with its own `home` outside the data folder: its HOME is
/// guarded where it lies.
#[test]
fn test_home_outside_the_data_folder_is_guarded() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let other = dir(&s.root().join("elsewhere/b-home"));
    let row = dir(&other.join("Games"));
    two(&s, "", &format!("home = {:?}", other.to_str().unwrap()));
    assert_eq!(each(&s, &[(&row, false)]), [vec![(row, own(&other))]]);
    let rows = s.root().join("elsewhere");
    assert_eq!(each(&s, &[(&rows, true)]), [vec![(rows, own(&other))]]);
}

/// An entry the owning sandbox leaves out is never mounted, so its
/// container cannot plant a link there: it is no writable folder of the
/// link check (a data folder entry, a game mount of the data folder).
#[test]
fn test_entries_left_out_by_their_sandbox_are_no_writable_folder() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let data = s.w.data();
    let target = dir(&s.root().join("elsewhere"));
    dir(&data.join("games"));
    let link = data.join("games/sample-quest");
    symlink(&target, &link).unwrap();
    let entry = rw(&data);
    let game = format!(
        "[[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"native\"\n\
         target = {:?}\nprefix_mode = \"none\"\nmounts = [{:?}]\n",
        s.root().join("games/Sample Quest/run.sh").to_str().unwrap(),
        format!("{}:rw", data.display()),
    );
    for b in [entry.clone(), game] {
        two(&s, "", &b);
        let spec = s.stream(mounts(&[(&link, false)]));
        assert!(left(&spec).is_empty(), "{b}: {:?}", spec.left_out);
    }
    // stream-b's own start leaves its entry out.
    two(&s, "", &entry);
    let spec = s
        .gather(&sid("stream-b"), argv::Mode::Stream, Parts::default())
        .unwrap();
    assert_eq!(left(&spec), [(data.clone(), own(&data.join("setup")))]);
}

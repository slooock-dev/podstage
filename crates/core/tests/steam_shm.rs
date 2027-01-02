//! The shared memory an ended Steam leaves in a session container's
//! `/dev/shm`, in a folder of the test and on a fake process table.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::Path;

use podstage_core::steam::shm;
use podstage_core::sys::Procs;
use podstage_testkit::{Facet, FakeProcs, World, covers};

fn names(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// The streamer, its app sandbox and a game of the launcher: no Steam.
fn no_steam() -> FakeProcs {
    FakeProcs::of(|t| {
        t.add_complete(1, "podstage-host");
        t.add_complete(40, "bwrap");
        t.add_complete(41, "steam.exe");
    })
}

#[test]
fn what_an_ended_steam_left_is_removed_and_nothing_else() {
    covers!("F-IMG-03");
    let world = World::new();
    let dir = world.root().join("shm");
    fs::create_dir(&dir).unwrap();
    let procs = no_steam();
    let own = procs.own_uid();
    let other = own + 1;
    let gone = [
        format!("u{own}-Shm_8e7d7b40"),
        format!("u{own}-Shm_9710e2be"),
        // Steam writes no leading zeros.
        format!("u{own}-Shm_c63a13f"),
    ];
    let stays = [
        format!("u{own}-ValveIPCSharedObj-Steam"),
        format!("u{other}-Shm_8e7d7b40"),
        format!("u{own}-Shm_"),
        format!("u{own}-Shm_8e7d7b401"),
        format!("u{own}-Shm_8E7D7B40"),
        format!("u{own}-Shm_save.dat"),
        format!("xu{own}-Shm_8e7d7b40"),
        "pulse-shm-123456".to_owned(),
        "wine-1a2b-fsync".to_owned(),
    ];
    for name in gone.iter().chain(&stays) {
        fs::write(dir.join(name), b"x").unwrap();
    }
    // Names of the pattern that are no segment.
    fs::create_dir(dir.join(format!("u{own}-Shm_abc"))).unwrap();
    let target = world.root().join("save");
    fs::write(&target, b"kept").unwrap();
    symlink(&target, dir.join(format!("u{own}-Shm_def"))).unwrap();

    assert_eq!(shm::clear(&procs, &dir).unwrap(), Some(gone.len()));

    let mut left: BTreeSet<String> = stays.into();
    left.insert(format!("u{own}-Shm_abc"));
    left.insert(format!("u{own}-Shm_def"));
    assert_eq!(names(&dir), left);
    assert_eq!(fs::read(&target).unwrap(), b"kept");
}

/// A process that looks for a removed segment of a running Steam would make
/// an empty one.
#[test]
fn a_steam_that_may_run_keeps_its_shared_memory() {
    covers!("F-IMG-03");
    let world = World::new();
    let dir = world.root().join("shm");
    fs::create_dir(&dir).unwrap();
    for (pid, name) in [(50, "steam"), (51, "steamwebhelper")] {
        let procs = no_steam();
        procs.add_complete(pid, name);
        let segment = format!("u{}-Shm_8e7d7b40", procs.own_uid());
        fs::write(dir.join(&segment), b"x").unwrap();
        assert_eq!(shm::clear(&procs, &dir).unwrap(), None, "{name}");
        assert!(dir.join(&segment).exists(), "{name}");
    }
    // A process whose name does not read may be Steam.
    let procs = no_steam();
    procs.add_complete(50, "game").unreadable(Facet::Stat);
    assert_eq!(shm::clear(&procs, &dir).unwrap(), None);
    // One that ended meanwhile is none.
    let procs = no_steam();
    procs.add_complete(50, "steam").gone(Facet::Stat);
    assert_eq!(shm::clear(&procs, &dir).unwrap(), Some(1));
}

/// A program that outlived its Steam keeps what it has mapped or open.
#[test]
fn a_removed_segment_stays_for_who_holds_it() {
    covers!("F-IMG-03");
    let world = World::new();
    let dir = world.root().join("shm");
    fs::create_dir(&dir).unwrap();
    let procs = no_steam();
    let path = dir.join(format!("u{}-Shm_8e7d7b40", procs.own_uid()));
    fs::write(&path, b"before").unwrap();
    let mut held = fs::OpenOptions::new().append(true).open(&path).unwrap();
    assert_eq!(shm::clear(&procs, &dir).unwrap(), Some(1));
    held.write_all(b" and after").unwrap();
    assert_eq!(held.metadata().unwrap().len(), 16);
    assert!(!path.exists());
}

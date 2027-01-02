//! The interim sync: when the saves of a game that left a process behind
//! reach the host before that process ends, and everything that leaves them
//! to the post. Real files, real leases and locks, a scripted process table.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use podstage_core::error::Result;
use podstage_core::prefix::lock::{self, Holder};
use podstage_core::saves::engine::{Ending, Step};
use podstage_core::saves::interim::{self, Interim, QUIET, Why};
use podstage_core::saves::liveness::GAME_ENV;
use podstage_core::saves::reconcile::Said;
use podstage_core::saves::{KEEP_SNAPSHOTS, watch};
use podstage_core::sys::ProcRead;
use podstage_proto::Code;
use podstage_testkit::{Facet, covers, fake_pid};

use super::bench::{Bench, GAME, RUNNER, files, link, message, put, tree};

pub(super) const HELPER: u32 = fake_pid(700);

/// A bench on today's clock: the interim sync compares the clock with the
/// files' `ctime`, which is the machine's.
pub(super) fn bench(pairs: usize) -> Bench {
    let b = Bench::new(pairs);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    b.clock.set_wall(now.as_secs());
    fs::create_dir_all(save_lock(&b).parent().unwrap()).unwrap();
    fs::write(save_lock(&b), "").unwrap();
    b
}

fn save_lock(b: &Bench) -> PathBuf {
    b.root.join(format!("data/locks/save-{GAME}.lock"))
}

pub(super) fn sync(b: &Bench) -> Result<Interim> {
    let holder = Holder {
        game: GAME.into(),
        session: "stream-a".into(),
        records: b.root.join("records"),
        since: "2027-01-15T08:00:00+0000".into(),
    };
    let take = || lock::hold(&b.ctx, &save_lock(b), &holder, Duration::ZERO);
    interim::sync(&b.ctx, &b.vault(), &take)
}

/// The start program returned and left a reporter of the game behind.
pub(super) fn returned(b: &Bench) {
    b.procs
        .add_child(HELPER, RUNNER, "reporter")
        .environ([(GAME_ENV, GAME)]);
    assert_eq!(b.post(Ending::Returned).step, Step::Running);
    b.runner_gone();
}

/// [`returned`] after a run that changed the save: the host holds `one`,
/// the session `two`, a minute ago.
pub(super) fn left(b: &Bench) {
    put(&b.host(0), "a.sav", "one");
    b.pre();
    put(&b.sandbox(0), "a.sav", "two");
    returned(b);
    quiet(b, QUIET.as_secs() + 1);
}

/// The newest `ctime` below `dir`, in whole seconds.
fn changed(dir: &Path) -> u64 {
    let mut newest = fs::symlink_metadata(dir).unwrap().ctime();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        newest = newest.max(meta.ctime());
        if meta.is_dir() {
            newest = newest.max(changed(&path) as i64);
        }
    }
    newest as u64
}

/// Sets the clock `secs` past the second of the last change of a side.
pub(super) fn quiet(b: &Bench, secs: u64) {
    let dirs = (0..b.vault().pairs().len()).flat_map(|i| [b.host(i), b.sandbox(i)]);
    let last = dirs.filter(|d| d.is_dir()).map(|d| changed(&d)).max();
    b.clock.set_wall(last.unwrap() + secs);
}

pub(super) fn host(b: &Bench) -> BTreeMap<String, String> {
    files(&b.host(0)).unwrap()
}

pub(super) fn lines(done: Result<Interim>) -> Vec<String> {
    match done.unwrap() {
        Interim::Synced(lines) => lines.iter().map(|l| message(l).to_owned()).collect(),
        other => panic!("not synced: {other:?}"),
    }
}

/// The interim sync waits with `why` and writes nothing.
#[track_caller]
pub(super) fn waits(b: &Bench, why: Why) {
    let (vault, sides) = (b.vault_bytes(), [host(b), files(&b.sandbox(0)).unwrap()]);
    assert_eq!(sync(b).unwrap(), Interim::Waits(why));
    assert_eq!(b.vault_bytes(), vault, "the vault is as it was");
    assert_eq!([host(b), files(&b.sandbox(0)).unwrap()], sides);
}

pub(super) fn tick(b: &Bench) -> Vec<String> {
    let roots = [b.root.join("data/saves/stream-a")];
    let out = watch::tick(&b.ctx, &roots, &mut Said::default());
    out.lines.iter().map(|l| message(l).to_owned()).collect()
}

#[test]
fn test_a_helper_that_lives_on_does_not_keep_the_saves_from_the_host() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-05", "R-SAV-13", "R-SAV-15");
    let b = bench(1);
    left(&b);
    // The watcher waits for the helper, as the post does.
    assert!(tick(&b).is_empty());
    assert_eq!(host(&b), tree(&[("a.sav", "one")]));
    assert_eq!(lines(sync(&b)), ["pair 0: sandbox -> host"]);
    assert_eq!(host(&b), tree(&[("a.sav", "two")]));
    // The host's old state is a snapshot, the marker stays as it was.
    let snaps = b.snapshots();
    assert_eq!(snaps.len(), 1);
    assert!(snaps[0].ends_with("-host-sync"), "{snaps:?}");
    let kept = b.vault_dir().join("snapshots").join(&snaps[0]).join("0");
    assert_eq!(files(&kept).unwrap(), tree(&[("a.sav", "one")]));
    let marker = b.state().running.unwrap();
    assert_eq!((marker.pid, marker.failed_at), (RUNNER, None));
    assert!(marker.tree.unwrap().is_some());
    assert!(!b.vault_dir().join("interim").exists());
    // The host's side has just changed. Once it is quiet there is nothing
    // more to do, also a minute later.
    quiet(&b, 61);
    assert_eq!(sync(&b).unwrap(), Interim::Nothing);
    b.clock.advance(QUIET);
    assert_eq!(sync(&b).unwrap(), Interim::Nothing);
    // The post at the end still runs, and counts: with a change of the
    // helper's last moments, and with the host's own.
    put(&b.sandbox(0), "a.sav", "three");
    b.procs.remove(HELPER);
    assert_eq!(tick(&b), ["pair 0: sandbox -> host"]);
    assert_eq!(host(&b), tree(&[("a.sav", "three")]));
    assert!(b.state().running.is_none());

    // Played on at the desktop after the interim sync: the host's progress
    // stays, no conflict.
    let b = bench(1);
    left(&b);
    lines(sync(&b));
    put(&b.host(0), "a.sav", "desktop");
    b.procs.remove(HELPER);
    assert_eq!(tick(&b), ["pair 0: sandbox unchanged, host changed"]);
    assert_eq!(host(&b), tree(&[("a.sav", "desktop")]));
}

/// The helper inherited the prefix lock from the game: held, it holds only
/// the post back.
#[test]
fn test_the_prefix_lock_of_the_helper_does_not_hold_it_back() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-14");
    let b = bench(1);
    let prefix = b.root.join("data/locks/0123456789abcdef.lock");
    fs::write(&prefix, "").unwrap();
    let mut pair = b.pair(0);
    pair.lock = Some(prefix.to_string_lossy().into_owned());
    b.set_pairs(&[pair]);
    let held = File::open(&prefix).unwrap();
    held.lock().unwrap();
    left(&b);
    assert_eq!(lines(sync(&b)), ["pair 0: sandbox -> host"]);
    assert_eq!(host(&b), tree(&[("a.sav", "two")]));
}

#[test]
fn test_a_game_that_is_not_known_to_have_returned_waits() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-11");
    let why = Why::Game;
    // No marker: nothing to do.
    let b = bench(1);
    assert_eq!(sync(&b).unwrap(), Interim::Nothing);
    // The runner lives: its start program, or the game, still runs.
    put(&b.host(0), "a.sav", "one");
    b.pre();
    put(&b.sandbox(0), "a.sav", "two");
    b.procs
        .add_child(HELPER, RUNNER, "game")
        .environ([(GAME_ENV, GAME)]);
    quiet(&b, 61);
    waits(&b, why);
    // The runner died without a word: no tree is on record.
    b.runner_gone();
    waits(&b, why);
    // A tree the runner could not read, one of another namespace, and an
    // own namespace that does not read.
    let b = bench(1);
    left(&b);
    let good = b.state();
    let write = |state: &podstage_proto::session_files::VaultStateFile| {
        fs::write(
            b.vault_dir().join("state.json"),
            serde_json::to_vec(state).unwrap(),
        )
        .unwrap();
    };
    let mut state = good.clone();
    state.running.as_mut().unwrap().tree = Some(None);
    write(&state);
    waits(&b, why);
    let mut state = good.clone();
    state.running.as_mut().unwrap().ns = Some("pid:[1]".into());
    write(&state);
    waits(&b, why);
    write(&good);
    b.procs
        .add_complete(std::process::id(), "podstage")
        .cmdline(["podstage", "saves", "interim"])
        .unreadable(Facet::PidNs);
    waits(&b, why);
    // Every process of the game gone: the post's turn.
    b.procs
        .add_complete(std::process::id(), "podstage")
        .cmdline(["podstage", "saves", "interim"]);
    b.procs.remove(HELPER);
    waits(&b, why);
    assert_eq!(tick(&b), ["pair 0: sandbox -> host"]);
}

#[test]
fn test_a_process_that_cannot_be_read_waits() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-11");
    let why = Why::Game;
    // The helper itself, seen in the tree the runner recorded.
    for facet in [Facet::Environ, Facet::Stat] {
        let b = bench(1);
        left(&b);
        let ProcRead::Found(stat) = b.ctx.procs.stat(HELPER) else {
            panic!("the helper is not in the table");
        };
        b.procs
            .add_child(HELPER, 1, "reporter")
            .start(stat.start_time)
            .environ([(GAME_ENV, GAME)])
            .unreadable(facet);
        waits(&b, why);
    }
    // A child the helper started since: it is on no record.
    let b = bench(1);
    left(&b);
    let child = fake_pid(701);
    b.procs
        .add_child(child, HELPER, "game")
        .unreadable(Facet::Environ);
    waits(&b, why);
    b.procs.remove(child);
    // One elsewhere in the session never counts, as for the post.
    b.procs
        .add_complete(fake_pid(983), "steamwebhelper")
        .unreadable(Facet::Environ);
    assert_eq!(lines(sync(&b)), ["pair 0: sandbox -> host"]);
    // The process list does not read.
    let b = bench(1);
    left(&b);
    b.procs.fail_listing(true);
    waits(&b, why);
}

/// A save written in parts looks quiet between two of them: while a process
/// holds a file open for writing nothing is copied, whichever process.
#[test]
fn test_a_file_open_for_writing_waits() {
    covers!("R-SAV-34", "F-SAV-05");
    let b = bench(1);
    left(&b);
    for dir in [b.sandbox(0), b.host(0)] {
        let writer = File::options()
            .append(true)
            .open(dir.join("a.sav"))
            .unwrap();
        waits(&b, Why::Writer);
        drop(writer);
    }
    // A file the agreed state does not know, half written.
    put(&b.sandbox(0), "slot/b.sav", "half");
    quiet(&b, 61);
    let writer = File::options()
        .write(true)
        .open(b.sandbox(0).join("slot/b.sav"))
        .unwrap();
    waits(&b, Why::Writer);
    drop(writer);
    // A reader (a launcher that shows the saves) does not count.
    let _reader = File::open(b.sandbox(0).join("a.sav")).unwrap();
    assert_eq!(lines(sync(&b)), ["pair 0: sandbox -> host"]);
    assert_eq!(host(&b), tree(&[("a.sav", "two"), ("slot/b.sav", "half")]));
}

#[test]
fn test_a_change_within_the_last_minute_waits() {
    covers!("R-SAV-34", "F-SAV-05");
    let b = bench(1);
    left(&b);
    // The clock counts whole seconds here: 60 past the second of the change
    // is less than a minute, 61 is more.
    quiet(&b, 60);
    waits(&b, Why::Changed);
    // A clock behind the files is no quiet minute.
    b.clock.set_wall_back(Duration::from_secs(3600));
    waits(&b, Why::Changed);
    // `mtime` is the program's to set, `ctime` is not.
    quiet(&b, 3600);
    super::bench::touch(&b.sandbox(0), "a.sav", 1_000_000_000);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    b.clock.set_wall(now.as_secs());
    waits(&b, Why::Changed);
    // A file removed in a folder below changes the folder alone.
    put(&b.sandbox(0), "d/b.sav", "x");
    quiet(&b, 61);
    lines(sync(&b));
    fs::remove_file(b.sandbox(0).join("d/b.sav")).unwrap();
    quiet(&b, 60);
    waits(&b, Why::Changed);
    quiet(&b, 61);
    assert_eq!(lines(sync(&b)), ["pair 0: sandbox -> host"]);
    assert_eq!(host(&b), tree(&[("a.sav", "two")]));
}

/// Two sandboxes play one game, each with its vault. While the other one
/// plays, its runner holds the save lock: nothing is written under it. Its
/// saves on the host are then not overwritten ahead of the post either.
#[test]
fn test_another_sandbox_that_plays_the_game_holds_it_back() {
    covers!("R-SAV-34", "F-SAV-05", "F-SAV-02");
    let b = bench(1);
    left(&b);
    let other = File::open(save_lock(&b)).unwrap();
    other.lock().unwrap();
    let before = host(&b);
    assert_eq!(sync(&b).unwrap(), Interim::Waits(Why::Elsewhere));
    assert_eq!(host(&b), before);
    assert!(b.snapshots().is_empty());
    assert!(b.state().running.unwrap().failed_at.is_none());
    put(&b.host(0), "a.sav", "from the other");
    drop(other);
    quiet(&b, 61);
    waits(&b, Why::Pair);
    b.procs.remove(HELPER);
    assert_eq!(
        tick(&b),
        [
            "pair 0: conflict, both sides changed",
            "pair 0: parallel play"
        ]
    );
    assert_eq!(host(&b), tree(&[("a.sav", "from the other")]));
    assert_eq!(b.snapshots().len(), 2);
    // A lock that does not open is no free lock.
    let b = bench(1);
    left(&b);
    fs::remove_file(save_lock(&b)).unwrap();
    assert_eq!(sync(&b).unwrap_err().code, Code::NotFound);
    assert_eq!(host(&b), tree(&[("a.sav", "one")]));
}

/// A pair that cannot sync cleanly holds the others too: a save may span
/// them, and the post takes them together.
#[test]
fn test_one_pair_that_cannot_sync_holds_all() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-01", "R-SAV-04");
    // A host folder that is not there.
    let b = bench(2);
    left(&b);
    fs::remove_dir(b.host(1)).unwrap();
    waits(&b, Why::Unread);
    // An open conflict.
    let b = bench(2);
    put(&b.host(1), "x.sav", "h");
    put(&b.sandbox(1), "x.sav", "s");
    left(&b);
    assert_eq!(b.status(1).as_deref(), Some("conflict"));
    b.clock.advance(Duration::from_secs(5));
    waits(&b, Why::Pair);
    // A link in the save folder is outside the sync and holds nothing.
    let b = bench(1);
    put(&b.host(0), "a.sav", "one");
    b.pre();
    put(&b.sandbox(0), "a.sav", "two");
    link(&b.sandbox(0), "latest", Path::new("a.sav"));
    returned(&b);
    quiet(&b, 61);
    assert_eq!(
        lines(sync(&b)),
        [
            "pair 0: skipped symlink or special file latest",
            "pair 0: sandbox -> host"
        ]
    );
    assert_eq!(host(&b), tree(&[("a.sav", "two")]));
    assert_eq!(b.agreed(0), ["a.sav"]);
}

/// A launcher that forks the game and returns makes every quiet minute of
/// the play an interim sync. The snapshots of earlier runs stay: of the
/// states between two syncs of one run only the newest is kept.
#[test]
fn test_many_interim_syncs_of_a_run_keep_the_snapshots_of_earlier_runs() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-05", "R-SAV-09");
    let b = bench(1);
    for run in 0..4 {
        put(&b.sandbox(0), "a.sav", &format!("run {run}"));
        b.procs.add_complete(RUNNER, "podstage");
        b.pre();
        put(&b.sandbox(0), "a.sav", &format!("run {run}, end"));
        b.clock.advance(Duration::from_secs(1));
        b.post(Ending::Returned);
    }
    let earlier = b.snapshots();
    assert!(earlier.len() >= 4, "{earlier:?}");
    b.procs
        .add_complete(RUNNER, "podstage")
        .cmdline(["podstage", "game-run"]);
    b.pre();
    b.clock.advance(Duration::from_secs(1));
    put(&b.sandbox(0), "a.sav", "save 0");
    returned(&b);
    for n in 1..=2 * KEEP_SNAPSHOTS {
        quiet(&b, 61 * n as u64);
        lines(sync(&b));
        put(&b.sandbox(0), "a.sav", &format!("save {n}"));
    }
    b.procs.remove(HELPER);
    assert_eq!(tick(&b), ["pair 0: sandbox -> host"]);
    let now = b.snapshots();
    for name in &earlier {
        assert!(now.contains(name), "{name} is gone: {now:?}");
    }
    let of = |name: &str| files(&b.vault_dir().join("snapshots").join(name).join("0")).unwrap();
    let fresh: Vec<_> = now.iter().filter(|n| !earlier.contains(n)).collect();
    assert_eq!(fresh.len(), 2, "{now:?}");
    // The state before the run, and the one before the last overwrite.
    assert!(fresh[0].ends_with("-host-sync"));
    assert_eq!(of(fresh[0]), tree(&[("a.sav", "run 3, end")]));
    assert!(fresh[1].ends_with("-host-interim"));
    let last = format!("save {}", 2 * KEEP_SNAPSHOTS - 1);
    assert_eq!(of(fresh[1]), tree(&[("a.sav", &last)]));
}

/// The role the host runs: over the vaults the host bound and no other, the
/// lock taken by the vault's game.
#[test]
fn test_the_role_in_the_session_takes_only_bound_vaults() {
    covers!("R-SAV-34");
    let b = bench(1);
    left(&b);
    let bound = [b.root.join("data/saves/stream-a")];
    let locks = b.root.join("data/locks");
    let records = b.root.join("records");
    let run = |roots: &[PathBuf]| {
        let sid = podstage_testkit::sid("stream-a");
        interim::inside(&b.ctx, &bound, roots, (&locks, &records), &sid)
    };
    let argv = interim::argv(&[b.vault_dir(), bound[0].join("demo-racer")]);
    assert_eq!(argv[1..3], ["saves", "interim"]);
    for foreign in ["data/saves/stream-b/example-game", "data/saves", "host"] {
        let e = run(&[b.root.join(foreign)]).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{foreign}");
    }
    let roots = watch::roots(&argv[3]);
    let busy = File::open(save_lock(&b)).unwrap();
    busy.lock().unwrap();
    assert!(run(&roots).unwrap().is_empty());
    drop(busy);
    let lines = run(&roots).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].ends_with(" interim pair 0: sandbox -> host"),
        "{lines:?}"
    );
    assert_eq!(host(&b), tree(&[("a.sav", "two")]));
    let record = fs::read_to_string(records.join(format!("save-{GAME}.json"))).unwrap();
    assert!(record.contains(r#""session":"stream-a""#), "{record}");
    // A vault that fails is named.
    fs::write(b.vault_dir().join("state.json"), "{").unwrap();
    let e = run(&roots).unwrap_err();
    assert!(e.detail.contains("example-game: "), "{e:?}");
}

//! Whether the game still runs: the recorded pid, the marker scan, engine
//! runs, the prefix lock, and what each post makes of them.

use std::fs::{self, File};

use podstage_core::saves::engine::{Ending, Step};
use podstage_core::saves::liveness::{self, GAME_ENV, Seen};
use podstage_proto::Code;
use podstage_proto::api::Side;
use podstage_proto::session_files::{RunningMarker, TreeProcess, limits};
use podstage_testkit::{Facet, covers, fake_pid};

use super::bench::{Bench, GAME, NS, RUNNER, files, put, said, tree};

fn marker(ns: Option<&str>, start: Option<&str>) -> RunningMarker {
    RunningMarker {
        error: None,
        failed_at: None,
        fingerprint: None,
        game: GAME.to_owned(),
        ns: ns.map(str::to_owned),
        pid: RUNNER,
        since: 1.0,
        start: start.map(str::to_owned),
        tree: None,
        extra: Default::default(),
    }
}

#[test]
fn test_null_ns_or_start_makes_the_pid_not_count() {
    covers!("R-SAV-11", "T-SAV-09");
    let b = Bench::new(1);
    let procs = b.procs.as_ref();
    let ns = format!("pid:[{NS}]");
    let start = (u64::from(RUNNER) + 1000).to_string();
    // The recorded process: same namespace, same start time.
    assert_eq!(
        liveness::pid_counts(procs, &marker(Some(&ns), Some(&start))),
        Seen::Yes
    );
    assert!(liveness::alive(procs, &marker(Some(&ns), Some(&start))));
    // Null or missing ns or start: the pid does not count.
    for m in [
        marker(None, Some(&start)),
        marker(Some(&ns), None),
        marker(None, None),
    ] {
        assert_eq!(liveness::pid_counts(procs, &m), Seen::No);
        assert!(!liveness::alive(procs, &m));
    }
    // Another namespace (an old container), a reused pid: dead.
    assert_eq!(
        liveness::pid_counts(procs, &marker(Some("pid:[1]"), Some(&start))),
        Seen::No
    );
    assert_eq!(
        liveness::pid_counts(procs, &marker(Some(&ns), Some("1"))),
        Seen::No
    );
    // A stat that cannot be read is unknown, and unknown is alive.
    b.procs
        .add_complete(RUNNER, "podstage")
        .unreadable(Facet::Stat);
    assert_eq!(
        liveness::pid_counts(procs, &marker(Some(&ns), Some(&start))),
        Seen::Unknown
    );
    assert!(liveness::alive(procs, &marker(Some(&ns), Some(&start))));
    // The marker pre writes names the engine's namespace and the runner's
    // start; with both unreadable it writes nulls.
    let b = Bench::new(1);
    b.pre();
    let m = b.state().running.unwrap();
    assert_eq!(
        (m.ns.as_deref(), m.start.as_deref(), m.pid),
        (Some(ns.as_str()), Some(start.as_str()), RUNNER)
    );
    b.procs
        .add_complete(std::process::id(), "podstage")
        .gone(Facet::PidNs);
    b.runner_gone();
    b.pre();
    let m = b.state().running.unwrap();
    assert_eq!((m.ns, m.start), (None, None));
    assert_eq!(
        b.post(Ending::Gone).step,
        Step::Ran,
        "a null marker counts no pid"
    );
}

#[test]
fn test_engine_run_is_never_the_game() {
    covers!("R-SAV-12", "T-SAV-11");
    let b = Bench::new(1);
    let env = [(GAME_ENV, GAME)];
    b.procs
        .add_complete(fake_pid(500), "podstage")
        .cmdline(["/run/podstage/bin/podstage", "saves", "post"])
        .environ(env);
    b.procs
        .add_complete(fake_pid(501), "python3")
        .cmdline(["/usr/bin/python3", "/opt/savesync.py", "post"])
        .environ(env);
    b.procs
        .add_complete(fake_pid(502), "python3")
        .cmdline(["python3", "-m", "podstage.core.savesync"])
        .environ(env);
    b.procs
        .add_complete(fake_pid(503), "podstage")
        .cmdline(["podstage", "game-run"])
        .environ([(GAME_ENV, "other-game")]);
    let procs = b.procs.as_ref();
    assert_eq!(liveness::marked(procs, GAME).seen(), Seen::No);
    assert!(liveness::game_pids(procs, GAME).is_empty());
    let dead = marker(None, None);
    assert!(!liveness::alive(procs, &dead));
    // The game itself, also when it is named like an engine elsewhere.
    b.procs
        .add_complete(fake_pid(504), "wine")
        .cmdline(["wine", "game.exe", "savesync.py"])
        .environ(env);
    b.procs
        .add_complete(1, "init")
        .cmdline(["/sbin/init"])
        .environ(env);
    assert_eq!(liveness::marked(procs, GAME).pids, [1, fake_pid(504)]);
    assert_eq!(
        liveness::game_pids(procs, GAME),
        [fake_pid(504)],
        "pid 1 is never signalled"
    );
    assert!(liveness::alive(procs, &dead));
    // Another user's process cannot be the game; an unreadable environment
    // of one's own might be: with the runner gone (a dead marker) and no
    // tree recorded, anywhere.
    b.procs.remove(1);
    b.procs.remove(fake_pid(504));
    b.procs
        .add_complete(fake_pid(505), "game")
        .environ(env)
        .uid(0);
    assert_eq!(liveness::marked(procs, GAME).seen(), Seen::No);
    b.procs
        .add_complete(fake_pid(506), "game")
        .unreadable(Facet::Environ);
    assert_eq!(liveness::marked(procs, GAME).seen(), Seen::Unknown);
    assert!(liveness::alive(procs, &dead));
    assert!(
        liveness::game_pids(procs, GAME).is_empty(),
        "an unknown process is never signalled"
    );
}

#[test]
fn test_post_defers_while_the_marker_runs() {
    covers!("R-SAV-13", "T-SAV-12");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "2");
    b.procs
        .add_complete(fake_pid(600), "game.exe")
        .environ([(GAME_ENV, GAME)]);
    let before = b.state();
    let out = b.post(Ending::Returned);
    assert_eq!(out.step, Step::Running);
    assert_eq!(
        said(&out),
        ["game 'example-game' still running (the launcher returned), synced when it ends"]
    );
    assert_eq!(b.state(), before, "the marker stays, nothing is written");
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "1")]));
    let log = fs::read_to_string(b.vault_dir().join("log.txt")).unwrap();
    assert!(log.ends_with("synced when it ends\n"), "{log}");
    // The watcher waits while the runner or the game lives, then posts.
    assert_eq!(b.post(Ending::Gone).step, Step::Running);
    b.procs.remove(fake_pid(600));
    assert_eq!(
        b.post(Ending::Gone).step,
        Step::Running,
        "the runner's pid still counts"
    );
    b.runner_gone();
    assert_eq!(said(&b.post(Ending::Gone)), ["pair 0: sandbox -> host"]);
    assert_eq!(
        b.post(Ending::Gone).step,
        Step::NoMarker,
        "posted exactly once"
    );
    // The final post does not ask the processes.
    b.pre();
    b.procs
        .add_complete(fake_pid(601), "game.exe")
        .state(b'Z')
        .environ([(GAME_ENV, GAME)]);
    assert_eq!(b.post(Ending::Killed).step, Step::Ran);
}

#[test]
fn test_held_prefix_lock_blocks_post() {
    covers!("R-SAV-14", "T-SAV-13");
    let b = Bench::new(1);
    let lock = b.root.join("data/locks/0123456789abcdef.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let mut pair = b.pair(0);
    pair.lock = Some(lock.to_string_lossy().into_owned());
    b.set_pairs(&[pair]);
    put(&b.host(0), "a.sav", "1");
    put(&b.sandbox(0), "a.sav", "2");
    b.pre(); // a conflict, for resolve
    b.runner_gone();
    // Missing: free. The probe never makes the file.
    assert!(!liveness::prefix_lock_held(&b.vault().pairs()));
    assert!(!lock.exists());
    fs::write(&lock, "").unwrap();
    let holder = File::open(&lock).unwrap();
    holder.lock().unwrap();
    assert!(liveness::prefix_lock_held(&b.vault().pairs()));
    let before = b.vault_bytes();
    assert_eq!(b.post(Ending::Gone).step, Step::PrefixHeld);
    assert_eq!(b.post(Ending::Killed).step, Step::PrefixHeld);
    for e in [
        b.resolve(Side::Host).unwrap_err(),
        b.restore("20270115T080000Z-host-conflict").unwrap_err(),
    ] {
        assert_eq!(e.code, Code::SaveRefused);
        assert_eq!(e.detail, "the game's prefix is in use; quit the game first");
    }
    assert_eq!(
        b.vault_bytes(),
        before,
        "the marker stays, nothing is written"
    );
    // The runner's own post does not probe it: the runner holds it.
    assert_eq!(b.post(Ending::Returned).step, Step::Ran);
    drop(holder);
    // A file in the lock's place that cannot be probed counts as held.
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    assert!(liveness::prefix_lock_held(&b.vault().pairs()));
    // A running game refuses resolve as well.
    let b = Bench::new(1);
    b.pre();
    let e = b.resolve(Side::Sandbox).unwrap_err();
    assert_eq!(e.detail, "game 'example-game' is running; quit it first");
}

/// The launcher's own walk, for the engine: an unreadable process
/// counts only in the game's launch tree, the processes below the runner
/// the marker names while it is that process. One elsewhere in the
/// session (a non-dumpable helper of Steam) never holds a post back; one
/// below the runner does and is named; an unreadable parent on the way
/// may be of the game. With the runner gone its tree is out of sight.
#[test]
fn test_an_unreadable_process_counts_only_in_the_game_tree() {
    covers!("R-SAV-11", "R-SAV-13");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "2");
    b.procs
        .add_complete(fake_pid(983), "steamwebhelper")
        .unreadable(Facet::Environ);
    b.procs.add_child(fake_pid(700), RUNNER, "sh");
    b.procs
        .add_child(fake_pid(701), fake_pid(700), "game")
        .unreadable(Facet::Environ);
    let out = b.post(Ending::Returned);
    assert_eq!(out.step, Step::Running);
    assert_eq!(
        said(&out),
        [format!(
            "game 'example-game' may still run: cannot read process {}, synced when it ends",
            fake_pid(701)
        )]
    );
    b.procs.remove(fake_pid(701));
    b.procs
        .add_complete(fake_pid(703), "x")
        .unreadable(Facet::Stat);
    b.procs
        .add_complete(fake_pid(702), "helper")
        .ppid(fake_pid(703))
        .unreadable(Facet::Environ);
    let out = b.post(Ending::Returned);
    assert_eq!(
        said(&out),
        [format!(
            "game 'example-game' may still run: cannot read process {}, synced when it ends",
            fake_pid(702)
        )],
        "a parent that cannot be read may be of the game"
    );
    b.procs.remove(fake_pid(702));
    b.procs.remove(fake_pid(703));
    assert_eq!(said(&b.post(Ending::Returned)), ["pair 0: sandbox -> host"]);

    // The watcher after a runner that ended without deferring: no tree is
    // recorded, so every unreadable process holds it.
    b.pre();
    b.runner_gone();
    let m = b.state().running.unwrap();
    assert!(liveness::alive(b.procs.as_ref(), &m));
    b.procs.remove(fake_pid(983));
    assert!(!liveness::alive(b.procs.as_ref(), &m));
    assert_eq!(b.post(Ending::Gone).step, Step::Ran);
}

/// A wrapper forks the game and returns. The runner, a subreaper,
/// adopts the game and defers its post, recording the game's tree (pid
/// and start) in the marker. Once the runner is gone the watcher holds the
/// post while a recorded process lives, also one that cannot be read or
/// carries no marker; an unreadable process outside the record and a
/// reused pid do not count.
#[test]
fn test_a_game_forked_by_a_returned_wrapper_holds_the_watcher() {
    covers!("R-SAV-11", "R-SAV-13", "R-SAV-15");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "2");
    b.procs
        .add_complete(fake_pid(983), "steamwebhelper")
        .unreadable(Facet::Environ);
    b.procs
        .add_child(fake_pid(701), RUNNER, "game")
        .start(9001)
        .unreadable(Facet::Environ);
    b.procs
        .add_child(fake_pid(702), fake_pid(701), "helper")
        .start(9002);
    let out = b.post(Ending::Returned);
    assert_eq!(out.step, Step::Running);
    let recorded = |pid: u32, start: &str| TreeProcess {
        pid,
        start: Some(start.to_owned()),
        extra: Default::default(),
    };
    let m = b.state().running.unwrap();
    assert_eq!(
        m.tree,
        Some(Some(vec![
            recorded(fake_pid(701), "9001"),
            recorded(fake_pid(702), "9002")
        ]))
    );
    // The runner exits: its orphans go to pid 1.
    b.runner_gone();
    b.procs
        .add_complete(fake_pid(701), "game")
        .start(9001)
        .unreadable(Facet::Environ);
    b.procs
        .add_child(fake_pid(702), fake_pid(701), "helper")
        .start(9002);
    let procs = b.procs.as_ref();
    assert!(liveness::alive(procs, &m));
    assert_eq!(b.post(Ending::Gone).step, Step::Running);
    b.procs.remove(fake_pid(701));
    assert!(
        liveness::alive(procs, &m),
        "702 carries no marker, it is recorded"
    );
    b.procs.remove(fake_pid(702));
    b.procs.add_complete(fake_pid(702), "other").start(9900);
    assert!(
        !liveness::alive(procs, &m),
        "a reused pid and 983 do not count"
    );
    assert_eq!(b.post(Ending::Gone).step, Step::Ran);
    assert_eq!(fs::read_to_string(b.host(0).join("a.sav")).unwrap(), "2");
}

/// A record that could not be read holds the post, as an own tree that
/// cannot be told does; an empty record holds nothing. A marker read in
/// another pid namespace than the asker's names processes the asker never
/// meets: neither its recorded tree, a null tree nor an unreadable process
/// holds it, the prefix lock decides. A null namespace keeps holding.
#[test]
fn test_a_tree_that_cannot_be_checked_holds_the_post() {
    covers!("R-SAV-11", "R-SAV-15");
    let b = Bench::new(1);
    let procs = b.procs.as_ref();
    let ns = format!("pid:[{NS}]");
    let gone = |tree| RunningMarker {
        tree,
        ..marker(Some(&ns), Some("1"))
    };
    assert!(liveness::alive(procs, &gone(Some(None))));
    assert!(!liveness::alive(procs, &gone(Some(Some(Vec::new())))));
    let entry = TreeProcess {
        pid: fake_pid(3),
        start: None,
        extra: Default::default(),
    };
    let elsewhere = |tree| RunningMarker {
        ns: Some("pid:[1]".to_owned()),
        ..gone(tree)
    };
    b.procs
        .add_complete(fake_pid(983), "steamwebhelper")
        .unreadable(Facet::Environ);
    b.procs
        .add_complete(fake_pid(3), "other")
        .unreadable(Facet::Stat);
    for tree in [None, Some(None), Some(Some(vec![entry.clone()]))] {
        let m = elsewhere(tree.clone());
        assert!(liveness::foreign(procs, &m));
        assert!(!liveness::alive(procs, &m), "{tree:?}");
        assert!(liveness::to_end(procs, &m).pids.is_empty());
        assert!(!liveness::to_end(procs, &m).unsure, "{tree:?}");
    }
    // A process of the asker's own namespace that carries the marker
    // still runs the game here.
    b.procs
        .add_complete(fake_pid(600), "game.exe")
        .environ([(GAME_ENV, GAME)]);
    assert!(liveness::alive(procs, &elsewhere(None)));
    b.procs.remove(fake_pid(600));
    // A null namespace, or an own one that cannot be read, is not foreign.
    let unknown = RunningMarker {
        ns: None,
        ..gone(Some(Some(vec![entry])))
    };
    assert!(!liveness::foreign(procs, &unknown));
    assert!(liveness::alive(procs, &unknown));
    assert!(liveness::to_end(procs, &unknown).unsure);
    b.procs
        .add_complete(std::process::id(), "podstage")
        .unreadable(Facet::PidNs);
    assert!(!liveness::foreign(procs, &elsewhere(None)));
    assert!(
        liveness::alive(procs, &elsewhere(None)),
        "983 may be the game"
    );
}

/// A post owed by a session that ended (its marker of another namespace):
/// held while a game of the vault holds its prefix lock in any session,
/// posted once nobody does. Resolve and restore wait the same way.
#[test]
fn test_a_marker_of_another_namespace_waits_for_a_live_lock_holder() {
    covers!("R-SAV-11", "R-SAV-14", "R-SAV-15");
    let b = Bench::new(1);
    let lock = b.root.join("data/locks/0123456789abcdef.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    let mut pair = b.pair(0);
    pair.lock = Some(lock.to_string_lossy().into_owned());
    b.set_pairs(&[pair]);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "2");
    // The marker another session wrote, its runner deferred with a tree.
    let mut state = b.state();
    let m = state.running.as_mut().unwrap();
    m.ns = Some("pid:[4026532999]".to_owned());
    m.tree = Some(Some(vec![TreeProcess {
        pid: fake_pid(701),
        start: Some("9001".to_owned()),
        extra: Default::default(),
    }]));
    fs::write(
        b.vault_dir().join("state.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    b.runner_gone();
    b.procs
        .add_complete(fake_pid(983), "steamwebhelper")
        .unreadable(Facet::Environ);
    // A live holder of the prefix lock: held.
    let holder = File::open(&lock).unwrap();
    holder.lock().unwrap();
    assert_eq!(b.post(Ending::Gone).step, Step::PrefixHeld);
    let e = b.resolve(Side::Host).unwrap_err();
    assert_eq!(e.detail, "the game's prefix is in use; quit the game first");
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "1")]));
    // Nobody holds it: posted.
    drop(holder);
    assert_eq!(said(&b.post(Ending::Gone)), ["pair 0: sandbox -> host"]);
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "2")]));
    assert!(b.state().running.is_none());
}

/// A session writes `state.json`: a tree past
/// `RunningMarker.tree.items` reads as null, a tree that cannot be read,
/// and holds the post without a look at its entries. The runner records a
/// longer tree as null.
#[test]
fn test_an_over_long_tree_holds_the_post() {
    covers!("R-SAV-11", "R-SAV-15");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "2");
    let most = u32::try_from(limits::RUNNING_MARKER_TREE_ITEMS).unwrap();
    for i in 0..=most {
        b.procs
            .add_child(fake_pid(10_000 + i), RUNNER, "worker")
            .unreadable(Facet::Environ);
    }
    assert_eq!(b.post(Ending::Returned).step, Step::Running);
    assert_eq!(b.state().running.unwrap().tree, Some(None));
    for i in 0..=most {
        b.procs.remove(fake_pid(10_000 + i));
    }
    b.runner_gone();
    let plant = |n: u32| {
        let mut state = b.state();
        let dead = (0..n).map(|i| TreeProcess {
            pid: fake_pid(50_000 + i),
            start: Some("1".to_owned()),
            extra: Default::default(),
        });
        state.running.as_mut().unwrap().tree = Some(Some(dead.collect()));
        let path = b.vault_dir().join("state.json");
        fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
    };
    plant(most + 1);
    assert_eq!(b.post(Ending::Gone).step, Step::Running);
    plant(most);
    assert_eq!(b.post(Ending::Gone).step, Step::Ran);
    assert_eq!(fs::read_to_string(b.host(0).join("a.sav")).unwrap(), "2");
}

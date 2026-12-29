//! The reconcile in a session: the watcher posts a dead game exactly once,
//! a failed post waits for a changed side, a pending resolution waits for
//! the game, the final reconcile ends only the game (R-SAV-15, R-SAV-16,
//! R-SAV-19).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use podstage_core::run::Ctx;
use podstage_core::sys::SystemClock;

use podstage_core::saves::engine::{Ending, Step};
use podstage_core::saves::liveness::GAME_ENV;
use podstage_core::saves::reconcile::{self, RESULTS_PREFIX, Said, VaultResult, results_line};
use podstage_core::saves::watch;
use podstage_core::sys::Signal;
use podstage_proto::session_files::TreeProcess;
use podstage_proto::session_files::VaultStateFile;
use podstage_testkit::{Facet, covers, fake_pid};

use crate::bench::*;
use crate::signals::{Signals, with_procs};

/// The vault root of the bench, as `PS_SAVES_VAULT` names it.
pub(crate) fn roots(b: &Bench) -> Vec<PathBuf> {
    vec![b.root.join("data/saves/stream-a")]
}

pub(crate) fn messages(lines: &[String]) -> Vec<&str> {
    lines.iter().map(|l| message(l)).collect()
}

/// A game marked in the vault whose sandbox side changed since pre; the
/// runner is gone, so the watcher owes the post.
pub(crate) fn ended_game(b: &Bench) {
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "two");
    b.runner_gone();
}

pub(crate) fn write_state(b: &Bench, state: &VaultStateFile) {
    fs::write(
        b.vault_dir().join("state.json"),
        serde_json::to_vec(state).unwrap(),
    )
    .unwrap();
}

#[test]
fn test_watcher_posts_once() {
    covers!("R-SAV-15", "F-SAV-05", "T-SAV-07");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "two");
    b.procs
        .add_complete(fake_pid(600), "game.exe")
        .environ([(GAME_ENV, GAME)]);
    let mut said = Said::default();
    // The game runs: nothing is posted, the marker stays.
    assert!(watch::tick(&b.ctx, &roots(&b), &mut said).lines.is_empty());
    assert!(b.state().running.is_some());
    b.procs.remove(fake_pid(600));
    b.runner_gone();
    let out = watch::tick(&b.ctx, &roots(&b), &mut said);
    assert_eq!(messages(&out.lines), ["pair 0: sandbox -> host"]);
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "two")]));
    assert!(watch::tick(&b.ctx, &roots(&b), &mut said).lines.is_empty());
    assert!(b.state().running.is_none());
    // Two reconciles at once: the vault lock serialises them (on the wall
    // clock, so the second waits), the second finds the marker cleared.
    b.procs.add_complete(RUNNER, "podstage");
    b.pre();
    put(&b.sandbox(0), "a.sav", "three");
    b.runner_gone();
    let wall = Ctx {
        clock: Arc::new(SystemClock),
        ..b.ctx.clone()
    };
    let lines: Vec<String> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..2)
            .map(|_| s.spawn(|| reconcile::explicit(&wall, &roots(&b), &[]).lines))
            .collect();
        runs.into_iter().flat_map(|r| r.join().unwrap()).collect()
    });
    assert_eq!(
        messages(&lines),
        ["pair 0: sandbox -> host"],
        "posted exactly once"
    );
    // No root, or one without a vault: a pass does nothing and the loop
    // stays up (the entrypoint would restart an exit every 5 s).
    assert!(watch::roots("").is_empty());
    assert_eq!(
        watch::roots("/a:/b::"),
        [PathBuf::from("/a"), PathBuf::from("/b")]
    );
    let mut said = Said::default();
    assert!(watch::tick(&b.ctx, &[], &mut said).lines.is_empty());
    let none = vec![b.root.join("nothing-here")];
    assert!(watch::tick(&b.ctx, &none, &mut said).lines.is_empty());
}

#[test]
fn test_failed_post_waits_for_a_changed_fingerprint() {
    covers!("R-SAV-15", "T-SAV-08");
    let b = Bench::new(1);
    ended_game(&b);
    // A file where the snapshots folder belongs: every post fails.
    fs::write(b.vault_dir().join("snapshots"), "").unwrap();
    let mut said = Said::default();
    let out = watch::tick(&b.ctx, &roots(&b), &mut said);
    let said_once = messages(&out.lines);
    assert_eq!(said_once.len(), 1, "{said_once:?}");
    assert!(
        said_once[0].starts_with("post failed, not retried until a side changes: "),
        "{said_once:?}"
    );
    let marker = b.state().running.unwrap();
    assert!(marker.failed_at.is_some() && marker.error.is_some());
    let print = marker.fingerprint.clone().unwrap();
    // Unchanged sides: not tried again, nothing written, nothing logged.
    let before = b.vault_bytes();
    b.clock.advance(Duration::from_secs(5));
    assert!(watch::tick(&b.ctx, &roots(&b), &mut said).lines.is_empty());
    assert_eq!(b.vault_bytes(), before);
    // A changed side: tried again, failing again (its snapshot name, and
    // so its line, is new).
    put(&b.sandbox(0), "a.sav", "three!");
    let out = watch::tick(&b.ctx, &roots(&b), &mut said);
    assert_eq!(out.lines.len(), 1, "{:?}", out.lines);
    assert!(message(&out.lines[0]).starts_with("post failed, not retried until a side changes: "));
    let again = b.state().running.unwrap();
    assert_ne!(again.fingerprint.unwrap(), print);
    assert!(again.failed_at.unwrap() > marker.failed_at.unwrap());
    // An explicit reconcile retries with unchanged sides.
    fs::remove_file(b.vault_dir().join("snapshots")).unwrap();
    let out = reconcile::explicit(&b.ctx, &roots(&b), &[]);
    assert_eq!(messages(&out.lines), ["pair 0: sandbox -> host"]);
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "three!")]));
    assert!(b.state().running.is_none());
}

#[test]
fn test_final_pass_never_signals_runner_engine_or_pid_1() {
    covers!("R-SAV-16", "F-SAV-06", "T-SAV-10");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "two");
    let env = [(GAME_ENV, GAME)];
    // Every one of them carries the game's marker.
    b.procs.add_complete(1, "catatonit").environ(env);
    b.procs
        .add_complete(RUNNER, "podstage")
        .cmdline(["podstage", "game-run"])
        .environ(env);
    b.procs
        .add_complete(fake_pid(650), "podstage")
        .cmdline([
            "/home/player/.local/share/podstage/bin/podstage",
            "saves",
            "post",
        ])
        .environ(env);
    b.procs
        .add_complete(std::process::id(), "podstage")
        .cmdline(["podstage", "game-run"])
        .environ(env);
    b.procs.add_complete(fake_pid(700), "game.exe").environ(env);
    b.procs
        .add_complete(fake_pid(701), "child.exe")
        .environ(env);
    let procs = Signals::over(b.procs.clone());
    procs.stubborn.lock().unwrap().insert(fake_pid(701));
    let ctx = with_procs(&b.ctx, procs.clone());
    let start = ctx.clock.monotonic();
    let out = reconcile::final_pass(&ctx, &roots(&b), &[], Duration::from_secs(10)).unwrap();
    assert_eq!(
        procs.sent(),
        [
            (fake_pid(700), Signal::Term),
            (fake_pid(701), Signal::Term),
            (fake_pid(701), Signal::Kill)
        ]
    );
    assert!(
        ctx.clock.monotonic() - start >= Duration::from_secs(10),
        "grace waited"
    );
    assert_eq!(
        messages(&out.lines),
        [
            "session stop: SIGTERM to game 'example-game'",
            "session stop: SIGKILL to game 'example-game'",
            "pair 0: sandbox -> host"
        ]
    );
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "two")]));
    assert!(b.state().running.is_none());
    // A game that is gone needs no signal; the post still runs.
    b.pre();
    b.procs.remove(RUNNER);
    b.procs.remove(1);
    b.procs
        .add_complete(std::process::id(), "podstage")
        .cmdline(["podstage", "saves", "reconcile"]);
    let procs = Signals::over(b.procs.clone());
    let ctx = with_procs(&b.ctx, procs.clone());
    reconcile::final_pass(&ctx, &roots(&b), &[], Duration::from_secs(10)).unwrap();
    assert!(procs.sent().is_empty());
    assert!(b.state().running.is_none());
}

/// The game's writer cannot be read (it is not dumpable) beside a
/// readable, marked launcher, both below the runner: the final pass ends
/// both before it posts, SIGKILL for the one that outlives SIGTERM. One it
/// may not signal keeps the vault pending; so does a tree it cannot tell
/// (no record, a process that cannot be read). A deferred runner's
/// recorded tree is ended as well. A post while the writer lives copies a
/// torn save to the host and reports it synced, silently.
#[test]
fn test_final_pass_ends_an_unreadable_process_of_the_game_before_the_post() {
    covers!("R-SAV-16", "R-SAV-11", "R-SAV-13");
    let b = Bench::new(1);
    let env = [(GAME_ENV, GAME)];
    let (launcher, writer) = (fake_pid(700), fake_pid(701));
    let game = |b: &Bench| {
        b.procs.add_child(launcher, RUNNER, "launcher").environ(env);
        b.procs
            .add_child(writer, RUNNER, "game")
            .start(9001)
            .unreadable(Facet::Environ);
    };
    let last = |out: &reconcile::Report| out.results[0].clone();
    put(&b.host(0), "a.sav", "1");
    b.pre();
    put(&b.sandbox(0), "a.sav", "two");
    game(&b);
    b.procs
        .add_complete(fake_pid(983), "steamwebhelper")
        .unreadable(Facet::Environ);
    let procs = Signals::over(b.procs.clone());
    procs.stubborn.lock().unwrap().insert(writer);
    let ctx = with_procs(&b.ctx, procs.clone());
    let out = reconcile::final_pass(&ctx, &roots(&b), &[], Duration::from_secs(10)).unwrap();
    assert_eq!(
        procs.sent(),
        [
            (launcher, Signal::Term),
            (writer, Signal::Term),
            (writer, Signal::Kill)
        ],
        "983 lies outside the game's tree"
    );
    assert_eq!(last(&out), VaultResult::synced(&b.vault_dir()));
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "two")]));

    // The writer may not be signalled: nothing posted, the vault pending.
    b.pre();
    put(&b.sandbox(0), "a.sav", "three");
    game(&b);
    let procs = Signals::over(b.procs.clone());
    procs.refusing.lock().unwrap().insert(writer);
    let ctx = with_procs(&b.ctx, procs.clone());
    let out = reconcile::final_pass(&ctx, &roots(&b), &[], Duration::from_secs(10)).unwrap();
    assert!(procs.signalled().contains(&writer));
    assert!(!last(&out).synced, "{out:?}");
    assert!(
        messages(&out.lines)
            .contains(&"session stop: a process of game 'example-game' was not ended; not posted"),
        "{:?}",
        out.lines
    );
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "two")]));
    assert!(b.state().running.is_some());

    // The runner ended without a record: every unreadable process may be
    // the game. The marked launcher is ended, the vault stays pending.
    b.procs.remove(writer);
    b.runner_gone();
    b.procs.add_complete(launcher, "launcher").environ(env);
    let procs = Signals::over(b.procs.clone());
    let ctx = with_procs(&b.ctx, procs.clone());
    let out = reconcile::final_pass(&ctx, &roots(&b), &[], Duration::from_secs(10)).unwrap();
    assert_eq!(procs.sent(), [(launcher, Signal::Term)]);
    assert!(!last(&out).synced, "{out:?}");
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "two")]));

    // A runner that deferred recorded the writer: once the runner is gone
    // the writer (start as recorded) is ended, then the vault posted.
    b.procs.add_complete(RUNNER, "podstage");
    b.pre();
    put(&b.sandbox(0), "a.sav", "four");
    b.procs
        .add_child(writer, RUNNER, "game")
        .start(9001)
        .unreadable(Facet::Environ);
    assert_eq!(b.post(Ending::Returned).step, Step::Running);
    let recorded = b.state().running.unwrap().tree;
    assert_eq!(
        recorded,
        Some(Some(vec![TreeProcess {
            pid: writer,
            start: Some("9001".to_owned()),
            extra: Default::default(),
        }]))
    );
    b.runner_gone();
    b.procs
        .add_complete(writer, "game")
        .start(9001)
        .unreadable(Facet::Environ);
    let procs = Signals::over(b.procs.clone());
    let ctx = with_procs(&b.ctx, procs.clone());
    let out = reconcile::final_pass(&ctx, &roots(&b), &[], Duration::from_secs(10)).unwrap();
    assert_eq!(procs.sent(), [(writer, Signal::Term)]);
    assert_eq!(last(&out), VaultResult::synced(&b.vault_dir()));
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "four")]));
}

#[test]
fn test_pending_resolution_waits_for_the_game() {
    covers!("R-SAV-19", "T-SAV-17", "R-SAV-18");
    let b = Bench::new(1);
    put(&b.host(0), "a.sav", "1");
    put(&b.sandbox(0), "a.sav", "2");
    b.pre(); // a conflict
    b.procs
        .add_complete(fake_pid(600), "game.exe")
        .environ([(GAME_ENV, GAME)]);
    let mut state = b.state();
    state.pending_resolution = Some("host".into());
    write_state(&b, &state);
    let mut said = Said::default();
    for _ in 0..3 {
        watch::tick(&b.ctx, &roots(&b), &mut said);
    }
    let log = fs::read_to_string(b.vault_dir().join("log.txt")).unwrap();
    assert_eq!(
        log.matches("pending resolution (host) waits until the game ends")
            .count(),
        1,
        "{log}"
    );
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "2")]));
    b.procs.remove(fake_pid(600));
    b.runner_gone();
    watch::tick(&b.ctx, &roots(&b), &mut said);
    assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("a.sav", "1")]));
    let state = b.state();
    assert!(state.pending_resolution.is_none(), "applied once");
    assert_eq!(b.status(0).as_deref(), Some("synced"));
    // A choice that cannot apply is logged once and stays.
    let mut state = b.state();
    state.pending_resolution = Some("both".into());
    write_state(&b, &state);
    let out = watch::tick(&b.ctx, &roots(&b), &mut said);
    assert_eq!(messages(&out.lines).len(), 1);
    assert!(messages(&out.lines)[0].starts_with("pending resolution (both) not applied: "));
    assert!(watch::tick(&b.ctx, &roots(&b), &mut said).lines.is_empty());
    assert_eq!(b.state().pending_resolution.as_deref(), Some("both"));
}

#[test]
fn test_skip_is_by_vault_path() {
    covers!("T-SAV-14", "R-SAV-17");
    let b = Bench::new(2);
    // A second vault of the same folder name, as a shared vault: pair 1.
    let shared = b.root.join("data/saves/_shared").join(GAME);
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("lock"), "").unwrap();
    fs::write(
        shared.join("pairs.json"),
        serde_json::to_vec(&[b.pair(1)]).unwrap(),
    )
    .unwrap();
    b.set_pairs(&[b.pair(0)]);
    put(&b.host(0), "a.sav", "1");
    put(&b.host(1), "b.sav", "1");
    let shared_vault = podstage_core::saves::vault::Vault::open(&shared).unwrap();
    b.pre();
    podstage_core::saves::engine::pre(&b.ctx, &shared_vault, GAME, RUNNER).unwrap();
    put(&b.sandbox(0), "a.sav", "two");
    put(&b.sandbox(1), "b.sav", "two");
    b.runner_gone();
    let all = vec![b.root.join("data/saves/stream-a"), shared.clone()];
    let skip = vec![b.vault_dir()];
    let out = reconcile::final_pass(&b.ctx, &all, &skip, Duration::from_secs(1)).unwrap();
    assert_eq!(messages(&out.lines), ["pair 0: sandbox -> host"]);
    assert_eq!(
        out.results,
        [VaultResult::synced(&shared)],
        "no result skipped"
    );
    assert_eq!(files(&b.host(1)).unwrap(), tree(&[("b.sav", "two")]));
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("a.sav", "1")]),
        "skipped"
    );
    assert!(
        b.state().running.is_some(),
        "the skipped vault keeps its marker"
    );
    assert_eq!(
        reconcile::vaults(&all),
        [b.vault_dir(), shared.clone()],
        "each vault as its root spells it"
    );
    // The argument list the service hands to the session.
    assert_eq!(
        reconcile::argv(&all, &skip, true)[1..],
        [
            "saves".to_owned(),
            "reconcile".into(),
            format!("{}:{}", all[0].display(), all[1].display()),
            "--final".into(),
            "--skip".into(),
            skip[0].display().to_string()
        ]
    );
}

#[test]
fn test_a_final_pass_reports_a_failed_vault_while_it_exits_0() {
    covers!("R-SAV-16", "R-SAV-30");
    let b = Bench::new(1);
    ended_game(&b);
    // A file where the snapshots folder belongs: the post fails, the pass
    // goes on and answers Ok.
    fs::write(b.vault_dir().join("snapshots"), "").unwrap();
    let root = roots(&b);
    let out = reconcile::inside(&b.ctx, &root, &root, &[], true).unwrap();
    assert!(out[0].starts_with(RESULTS_PREFIX), "{out:?}");
    let (log, results) = reconcile::results(out);
    let results = results.unwrap();
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!(results[0].vault, b.vault_dir().to_string_lossy());
    assert!(!results[0].synced);
    let marker = b.state().running.unwrap();
    assert_eq!(results[0].why, marker.error);
    assert!(
        messages(&log).iter().any(|m| m.starts_with("post failed")),
        "{log:?}"
    );
    // Posted: synced.
    fs::remove_file(b.vault_dir().join("snapshots")).unwrap();
    let out = reconcile::inside(&b.ctx, &root, &root, &[], true).unwrap();
    assert_eq!(
        reconcile::results(out).1.unwrap(),
        [VaultResult::synced(&b.vault_dir())]
    );
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "two")]));
    // Nothing due: synced again.
    let out = reconcile::inside(&b.ctx, &root, &root, &[], true).unwrap();
    assert_eq!(
        reconcile::results(out).1.unwrap(),
        [VaultResult::synced(&b.vault_dir())]
    );
    // An explicit reconcile prints no results.
    let out = reconcile::inside(&b.ctx, &root, &root, &[], false).unwrap();
    assert!(
        !out.iter().any(|l| l.starts_with(RESULTS_PREFIX)),
        "{out:?}"
    );
}

#[test]
fn test_results_read_only_from_one_leading_line() {
    covers!("R-SAV-30");
    let line = results_line(&[
        VaultResult::synced(Path::new("/v/a")),
        VaultResult::failed(Path::new("/v/b"), "locked"),
    ]);
    let log = "2026-12-26 10:00:00 reconcile pair 0: sandbox -> host".to_owned();
    let (lines, read) = reconcile::results(vec![line.clone(), log.clone()]);
    assert_eq!(lines, std::slice::from_ref(&log));
    let read = read.unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!(read[1].why.as_deref(), Some("locked"));
    // None at all, not first, twice, or not decoding: nothing reads.
    let unread = |out: Vec<String>| reconcile::results(out).1;
    assert_eq!(unread(Vec::new()), None);
    assert_eq!(unread(vec![log.clone()]), None);
    assert_eq!(unread(vec![log.clone(), line.clone()]), None);
    assert_eq!(unread(vec![line.clone(), line.clone()]), None);
    let cut = line[..line.len() - 3].to_owned();
    assert_eq!(unread(vec![cut]), None);
    let short = format!("{RESULTS_PREFIX}{{\"vaults\":[{{\"vault\":\"/v/a\"}}]}}");
    assert_eq!(unread(vec![short]), None);
    // An empty pass reads as no vault.
    assert_eq!(unread(vec![results_line(&[])]), Some(Vec::new()));
}

//! The record of saves a stop could not bring to the host: written for
//! exactly the games whose saves did not sync at a stop (the whole final
//! reconcile failed, or the pass reported their vault failed or not at
//! all), or that a session which ended without its stop left running, it
//! keeps the sandbox's HOME from every delete and the sandbox from a
//! rename until a later pass reports those games synced. A sandbox vault
//! that keeps its running marker refuses the same way. A record that
//! cannot be written keeps the session running.

use std::fs;
use std::time::Duration;

use podstage_core::games::model::{self, Roots};
use podstage_core::ops;
use podstage_core::prefix::lock::{self, Holder};
use podstage_core::run::{Caller, Ctx};
use podstage_core::sandbox;
use podstage_core::saves::pending;
use podstage_core::saves::reconcile::VaultResult;
use podstage_core::session::{lifecycle, state};
use podstage_proto::{Code, Sid};
use podstage_testkit::{Chmod, World, covers};

use crate::Quiet;
use crate::guard::{CONFIG, in_place, installed, run, with_sandboxes};
use crate::stops::{
    CONTAINER, RACER, failed, final_pass, kept_state, kept_state_with, racer_synced, racing, vault,
};

/// A second game whose saves sync.
const PUZZLE: &str = r#"
[[game]]
id = "demo-puzzle"
name = "Demo Puzzle"
kind = "native"
target = "/srv/games/puzzle/puzzle.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/.local/share/demo-puzzle"
"#;

fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

#[test]
fn test_a_failed_final_reconcile_guards_the_home_until_a_later_one_covers_it() {
    covers!("F-SET-07", "R-SAV-30", "R-SBX-06", "F-SBX-04");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let a = sid("stream-a");
    let home = ctx.paths.data_dir.join("homes/stream-a");
    racing(&w, &ctx, &p);
    w.run()
        .on("podman", ["exec"])
        .once()
        .answer(failed("the vault is locked\n"));
    w.run().on("podman", ["exec"]).ok(&racer_synced(&ctx));
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");

    // Any stop: the session ends, its state goes, the record stays.
    assert!(lifecycle::stop(&ctx, &a, None).unwrap());
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("exited"));
    let record = pending::read(&ctx, &a).unwrap().unwrap();
    assert_eq!(record.games, ["demo-racer"]);
    assert!(record.why.contains("the vault is locked"), "{record:?}");

    // Every delete of the HOME refuses, naming the sandbox; the HOME stays.
    let refused = |e: podstage_core::error::Error| {
        assert_eq!(e.code, Code::SavePending, "{e}");
        assert_eq!(e.extra["sandboxes"], serde_json::json!(["stream-a"]));
        assert!(e.detail.contains("demo-racer"), "{e}");
    };
    refused(run(&w, &ctx, &with_sandboxes()));
    in_place(&w, &ctx, &p);
    refused(ops::setup::uninstall(&ctx, Caller::Local, with_sandboxes()).unwrap_err());
    refused(sandbox::check_delete(&ctx, &a, true).unwrap_err());
    refused(sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err());
    refused(sandbox::rename(&ctx, &a, &sid("stream-c")).unwrap_err());
    assert!(home.is_dir());
    // Without its data the entry may go: the HOME stays with the saves.
    sandbox::check_delete(&ctx, &a, false).unwrap();

    // A later stop covers demo-racer; a game it did not cover stays.
    pending::mark(&ctx, &a, &["gone-game".to_owned()], "an older stop").unwrap();
    p.set_state(CONTAINER, "running");
    kept_state(&ctx);
    assert!(lifecycle::stop(&ctx, &a, None).unwrap());
    let record = pending::read(&ctx, &a).unwrap().unwrap();
    assert_eq!(record.games, ["gone-game"]);
    refused_without(sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err());
    assert!(home.is_dir());

    // The last game covered: the record goes, the delete proceeds.
    pending::settle(&ctx, &a, |g| g == "gone-game").unwrap();
    assert!(!ctx.paths.saves_pending(&a).exists());
    sandbox::delete(&ctx, &a, true, &Quiet).unwrap();
    assert!(!home.exists());
}

/// A refusal of pending saves that names no demo-racer any more.
fn refused_without(e: podstage_core::error::Error) {
    assert_eq!(e.code, Code::SavePending, "{e}");
    assert!(
        e.detail.contains("gone-game") && !e.detail.contains("demo-racer"),
        "{e}"
    );
}

#[test]
fn test_a_record_that_does_not_read_refuses_and_is_not_replaced() {
    covers!("R-SAV-30", "R-SBX-06");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let a = sid("stream-a");
    let path = ctx.paths.saves_pending(&a);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "{").unwrap();
    let e = sandbox::check_delete(&ctx, &a, true).unwrap_err();
    assert_eq!(e.code, Code::SavePending, "{e}");
    assert!(e.detail.contains("cannot be told"), "{e}");
    assert!(pending::mark(&ctx, &a, &["demo-racer".to_owned()], "x").is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    // Another sandbox is not held by it.
    sandbox::check_delete(&ctx, &sid("stream-b"), true).unwrap();

    // A stop whose game failed does not replace it either; the record in
    // the way guards the HOME, so the stop goes on.
    racing(&w, &ctx, &p);
    let lost = VaultResult::failed(&vault(&ctx, "demo-racer"), "the vault lock timed out");
    w.run().on("podman", ["exec"]).ok(&final_pass(&[lost]));
    let report = lifecycle::stop_report(&ctx, &a, None, lifecycle::STOP_GRACE_S).unwrap();
    assert!(report.stopped);
    let why = report.saves_failed.unwrap();
    assert!(why.contains("does not read"), "{why}");
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("exited"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    let e = sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::SavePending, "{e}");
}

#[test]
fn test_only_games_a_final_pass_reports_synced_leave_the_record() {
    covers!("R-SAV-30", "R-SAV-16", "R-SBX-06");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let a = sid("stream-a");
    let home = ctx.paths.data_dir.join("homes/stream-a");
    racing(&w, &ctx, &p);
    w.config(&format!("{CONFIG}{RACER}{PUZZLE}"));
    let both = ["demo-racer", "demo-puzzle"];
    kept_state_with(&ctx, &both);
    let racer = vault(&ctx, "demo-racer");
    let puzzle = vault(&ctx, "demo-puzzle");
    // 1: the pass exits 0 with the racer's vault failed.
    w.run().on("podman", ["exec"]).once().ok(&final_pass(&[
        VaultResult::failed(&racer, "the vault lock timed out"),
        VaultResult::synced(&puzzle),
    ]));
    // 2: a pass whose output carries no results.
    w.run()
        .on("podman", ["exec"])
        .once()
        .ok("2026-12-26 10:00:00 reconcile pair 0: sandbox -> host\n");
    // 3: a pass that reports the puzzle only, the racer's vault there.
    w.run()
        .on("podman", ["exec"])
        .once()
        .ok(&final_pass(&[VaultResult::synced(&puzzle)]));
    // 4: both synced.
    w.run().on("podman", ["exec"]).once().ok(&final_pass(&[
        VaultResult::synced(&racer),
        VaultResult::synced(&puzzle),
    ]));
    let again = || {
        p.set_state(CONTAINER, "running");
        kept_state_with(&ctx, &both);
    };

    // 1: exactly the failed game is held; the stop goes on.
    let report = lifecycle::stop_report(&ctx, &a, None, lifecycle::STOP_GRACE_S).unwrap();
    assert!(report.stopped);
    let why = report.saves_failed.unwrap();
    assert!(
        why.contains("demo-racer: the vault lock timed out"),
        "{why}"
    );
    assert!(!why.contains("demo-puzzle"), "{why}");
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("exited"));
    assert!(state::load(&ctx, &a).unwrap().is_none());
    assert_eq!(
        pending::read(&ctx, &a).unwrap().unwrap().games,
        ["demo-racer"]
    );
    let e = sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::SavePending, "{e}");
    assert!(e.detail.contains("demo-racer"), "{e}");
    assert!(home.is_dir());

    // 2: results that do not read fail every game.
    again();
    assert!(lifecycle::stop(&ctx, &a, None).unwrap());
    let record = pending::read(&ctx, &a).unwrap().unwrap();
    assert_eq!(record.games, ["demo-puzzle", "demo-racer"]);
    assert!(record.why.contains("reported no result"), "{record:?}");

    // 3: a partial pass settles only what it reported synced; a vault it
    // did not report stays failed.
    fs::create_dir_all(&racer).unwrap();
    fs::write(racer.join("pairs.json"), "[]\n").unwrap();
    again();
    assert!(lifecycle::stop(&ctx, &a, None).unwrap());
    let record = pending::read(&ctx, &a).unwrap().unwrap();
    assert_eq!(record.games, ["demo-racer"]);
    assert!(
        record.why.contains("did not report its vault"),
        "{record:?}"
    );
    sandbox::check_delete(&ctx, &a, true).unwrap_err();

    // 4: synced: the record goes, the delete proceeds.
    again();
    let report = lifecycle::stop_report(&ctx, &a, None, lifecycle::STOP_GRACE_S).unwrap();
    assert_eq!(report.saves_failed, None);
    assert!(!ctx.paths.saves_pending(&a).exists());
    sandbox::delete(&ctx, &a, true, &Quiet).unwrap();
    assert!(!home.exists());
}

#[test]
fn test_a_record_that_cannot_be_written_keeps_the_session_running() {
    covers!("R-SAV-30", "R-RUN-10", "R-SBX-06");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let a = sid("stream-a");
    let home = ctx.paths.data_dir.join("homes/stream-a");
    racing(&w, &ctx, &p);
    let lost = VaultResult::failed(&vault(&ctx, "demo-racer"), "the vault lock timed out");
    w.run().on("podman", ["exec"]).ok(&final_pass(&[lost]));
    let folder = ctx.paths.saves_pending(&a).parent().unwrap().to_path_buf();
    fs::create_dir_all(&folder).unwrap();
    let closed = Chmod::set(&folder, 0o500);

    // Nothing told, nothing stopped: the session and its state stay.
    let e = lifecycle::stop(&ctx, &a, None).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    assert!(e.detail.contains("demo-racer"), "{e}");
    assert!(e.detail.contains("the session keeps running"), "{e}");
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("running"));
    assert!(
        !w.run()
            .calls()
            .iter()
            .any(|c| c.args.first().is_some_and(|x| x == "stop"))
    );
    assert!(state::load(&ctx, &a).unwrap().is_some());
    assert!(pending::read(&ctx, &a).unwrap().is_none());
    // The running session refuses every delete of its HOME.
    for e in [
        sandbox::check_delete(&ctx, &a, true).unwrap_err(),
        sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err(),
    ] {
        assert_eq!(e.code, Code::SessionRunning, "{e}");
    }
    assert!(home.is_dir());

    // Writable again: the next stop records the game and goes on.
    drop(closed);
    assert!(lifecycle::stop(&ctx, &a, None).unwrap());
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("exited"));
    assert!(state::load(&ctx, &a).unwrap().is_none());
    assert_eq!(
        pending::read(&ctx, &a).unwrap().unwrap().games,
        ["demo-racer"]
    );
    let e = sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::SavePending, "{e}");
}

/// A game on a shared prefix whose saves sync: its vault is shared.
const SHARED: &str = r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
[[game.saves]]
host = "~/Documents/Example Game"
sandbox = "${PREFIX}/drive_c/users/steamuser/Documents/Example Game"
"#;

/// The vault folder at `dir` with `state.json` as `pre` leaves it while
/// the game runs: a running marker of the session's pid namespace.
fn marked_running(dir: &std::path::Path, game: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("pairs.json"), "[]\n").unwrap();
    let marker = serde_json::json!({
        "pairs": {},
        "running": {
            "game": game,
            "ns": "pid:[4026532999]",
            "pid": 7,
            "since": 1.0,
            "start": "5",
        },
    });
    fs::write(dir.join("state.json"), marker.to_string()).unwrap();
}

/// A refusal of pending saves that names demo-racer and stream-a.
fn refused_racer(e: podstage_core::error::Error) {
    assert_eq!(e.code, Code::SavePending, "{e}");
    assert_eq!(e.extra["sandboxes"], serde_json::json!(["stream-a"]));
    assert!(e.detail.contains("demo-racer"), "{e}");
}

#[test]
fn test_a_session_that_died_mid_game_keeps_its_home() {
    covers!("R-SAV-30", "R-SBX-06", "R-RUN-06", "F-SBX-04");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let a = sid("stream-a");
    let home = ctx.paths.data_dir.join("homes/stream-a");
    racing(&w, &ctx, &p);
    marked_running(&vault(&ctx, "demo-racer"), "demo-racer");

    // The container dies with the game running: no stop, no final pass.
    p.set_state(CONTAINER, "exited");
    // A record that cannot be written keeps the state for the next reap,
    // which answers the error.
    let folder = ctx.paths.saves_pending(&a).parent().unwrap().to_path_buf();
    fs::create_dir_all(&folder).unwrap();
    let closed = Chmod::set(&folder, 0o500);
    let e = lifecycle::reap(&ctx, &a, None, Duration::ZERO).unwrap_err();
    assert!(e.detail.contains("demo-racer"), "{e}");
    assert!(e.detail.contains("the session's state stays"), "{e}");
    assert!(state::load(&ctx, &a).unwrap().is_some());
    drop(closed);
    // The reap drops the state and records what the session left.
    assert!(lifecycle::reap(&ctx, &a, None, Duration::ZERO).unwrap());
    assert!(state::load(&ctx, &a).unwrap().is_none());
    let record = pending::read(&ctx, &a).unwrap().unwrap();
    assert_eq!(record.games, ["demo-racer"]);
    assert!(record.why.contains("ended without its stop"), "{record:?}");
    refused_racer(sandbox::check_delete(&ctx, &a, true).unwrap_err());
    refused_racer(sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err());
    refused_racer(sandbox::rename(&ctx, &a, &sid("stream-c")).unwrap_err());
    refused_racer(run(&w, &ctx, &with_sandboxes()));
    in_place(&w, &ctx, &p);

    // No record (the power went before any reap): the vault's marker
    // refuses on its own. It names the start, never a removal: the
    // vault's state.json also holds its agreed state.
    fs::remove_file(ctx.paths.saves_pending(&a)).unwrap();
    let e = sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err();
    refused_racer(e.clone());
    assert!(e.detail.contains("start stream-a with them once"), "{e}");
    assert!(!e.detail.contains("remove"), "{e}");
    refused_racer(run(&w, &ctx, &with_sandboxes()));
    // A state that does not read cannot tell either.
    let marker = vault(&ctx, "demo-racer").join("state.json");
    fs::write(&marker, "{").unwrap();
    let e = sandbox::check_delete(&ctx, &a, true).unwrap_err();
    assert_eq!(e.code, Code::SavePending, "{e}");
    assert!(e.detail.contains("cannot be told"), "{e}");
    let must_read = format!("{} must read first", marker.display());
    assert!(e.detail.contains(&must_read), "{e}");
    assert!(!e.detail.contains("remove"), "{e}");
    assert!(home.is_dir());

    // The next session posted it: the marker is gone, the delete proceeds.
    fs::write(&marker, "{\"pairs\": {}}").unwrap();
    sandbox::delete(&ctx, &a, true, &Quiet).unwrap();
    assert!(!home.exists());
}

#[test]
fn test_a_stop_without_a_readable_state_records_every_syncing_game() {
    covers!("R-SAV-30", "R-RUN-10", "R-SBX-06");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let a = sid("stream-a");
    racing(&w, &ctx, &p);
    let file = ctx.paths.session_dir(&a).join(state::FILE);
    fs::write(&file, "{").unwrap();
    // Which games the session kept is not known: no final pass runs, the
    // games the sandbox shows that sync are pending, the stop goes on.
    let report = lifecycle::stop_report(&ctx, &a, None, lifecycle::STOP_GRACE_S).unwrap();
    assert!(report.stopped);
    let why = report.saves_failed.unwrap();
    assert!(why.contains("no state names the session's games"), "{why}");
    assert_eq!(p.state_of(CONTAINER).as_deref(), Some("exited"));
    assert!(
        !w.run()
            .calls()
            .iter()
            .any(|c| c.args.first().is_some_and(|x| x == "exec"))
    );
    assert_eq!(
        pending::read(&ctx, &a).unwrap().unwrap().games,
        ["demo-racer"]
    );
    refused_racer(sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err());

    // The container died meanwhile: the stop records what it left and
    // says so. A record that cannot be written keeps the state.
    fs::remove_file(ctx.paths.saves_pending(&a)).unwrap();
    marked_running(&vault(&ctx, "demo-racer"), "demo-racer");
    kept_state(&ctx);
    fs::write(&file, "{").unwrap();
    let folder = ctx.paths.saves_pending(&a).parent().unwrap().to_path_buf();
    let closed = Chmod::set(&folder, 0o500);
    let e = lifecycle::stop_report(&ctx, &a, None, lifecycle::STOP_GRACE_S).unwrap_err();
    assert!(e.detail.contains("the session's state stays"), "{e}");
    assert!(file.exists());
    drop(closed);
    let report = lifecycle::stop_report(&ctx, &a, None, lifecycle::STOP_GRACE_S).unwrap();
    assert!(!report.stopped);
    let why = report.saves_failed.unwrap();
    assert!(why.contains("ended without its stop"), "{why}");
    assert!(state::load(&ctx, &a).unwrap().is_none());
    assert_eq!(
        pending::read(&ctx, &a).unwrap().unwrap().games,
        ["demo-racer"]
    );
}

/// The holder record stream-b's runner writes when it takes the lock of
/// `prefix`, and the lock held until the guard drops.
fn held_by_b(ctx: &Ctx, prefix: &std::path::Path) -> lock::Held {
    drop(lock::take(ctx, prefix).unwrap());
    let holder = Holder {
        game: "example-game".into(),
        session: "stream-b".into(),
        records: ctx.paths.share_dir(&sid("stream-b")).join("app/locks"),
        since: "2027-01-15T09:00:00+00:00".into(),
    };
    lock::hold(
        ctx,
        &lock::path(ctx, prefix),
        &holder,
        Duration::from_millis(100),
    )
    .unwrap()
}

#[test]
fn test_a_stop_leaves_a_shared_game_another_session_runs_to_it() {
    covers!("R-SAV-16", "R-SAV-30", "R-SBX-06");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let a = sid("stream-a");
    racing(&w, &ctx, &p);
    w.config(&format!("{CONFIG}{SHARED}"));
    kept_state_with(&ctx, &["example-game"]);
    // stream-b runs the game: its session state, the prefix lock held
    // with its holder record, its marker in the shared vault.
    let b_record = state::load(&ctx, &a).unwrap().unwrap();
    state::save(&ctx, &sid("stream-b"), &b_record).unwrap();
    let cfg = podstage_core::config::load(&ctx).unwrap();
    let games = model::all(&cfg, &Roots::resolve(&ctx.paths)).unwrap();
    let prefix = games[0]
        .prefix()
        .host_folder()
        .unwrap()
        .path()
        .to_path_buf();
    let held = held_by_b(&ctx, &prefix);
    let shared = ctx.paths.saves_dir().join("_shared/example-game");
    marked_running(&shared, "example-game");
    // What stream-a's pass reports of a vault it is handed: not posted.
    let busy = VaultResult::failed(
        &shared,
        "game 'example-game' runs or its prefix is in use; not posted",
    );
    w.run().on("podman", ["exec"]).ok(&final_pass(&[busy]));

    let report = lifecycle::stop_report(&ctx, &a, None, lifecycle::STOP_GRACE_S).unwrap();
    assert!(report.stopped);
    assert_eq!(report.saves_failed, None);
    assert!(pending::read(&ctx, &a).unwrap().is_none());
    let exec = w
        .run()
        .calls()
        .into_iter()
        .find(|c| c.args.first().is_some_and(|x| x == "exec"))
        .unwrap();
    let args: Vec<String> = exec
        .args
        .iter()
        .map(|x| x.to_string_lossy().into_owned())
        .collect();
    let at = args.iter().position(|x| x == "--skip").unwrap();
    assert_eq!(args[at + 1], shared.display().to_string());
    sandbox::check_delete(&ctx, &a, true).unwrap();

    // stream-b's session died with the game: its reap records it there.
    drop(held);
    assert!(lifecycle::reap(&ctx, &sid("stream-b"), None, Duration::ZERO).unwrap());
    let record = pending::read(&ctx, &sid("stream-b")).unwrap().unwrap();
    assert_eq!(record.games, ["example-game"]);
}

/// `example-game` on the shared prefix, its pair's session side spelled
/// below `${PREFIX}` and folded out of it to `${SANDBOX_HOME}/Saves`.
fn shared_out_of_prefix(ctx: &Ctx) -> String {
    let root = Roots::resolve(&ctx.paths)
        .games_dir
        .join("example-game/prefix/pfx");
    let ups = root
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count();
    let side = format!(
        "${{PREFIX}}{}{}/Saves",
        "/..".repeat(ups),
        podstage_core::config::SANDBOX_HOME
    );
    SHARED.replace(
        "${PREFIX}/drive_c/users/steamuser/Documents/Example Game",
        &side,
    )
}

#[test]
fn test_a_save_folder_outside_the_shared_prefix_guards_the_home_of_a_dead_session() {
    covers!("R-SAV-30", "R-SBX-06", "F-SAV-02");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let a = sid("stream-a");
    racing(&w, &ctx, &p);
    w.config(&format!("{CONFIG}{}", shared_out_of_prefix(&ctx)));
    kept_state_with(&ctx, &["example-game"]);
    let cfg = podstage_core::config::load(&ctx).unwrap();
    let games = model::all(&cfg, &Roots::resolve(&ctx.paths)).unwrap();
    // The folder is stream-a's own: its vault is stream-a's too.
    let dir = podstage_core::saves::plan::vault_dir(&ctx.paths, &a, &games[0]);
    marked_running(&dir, "example-game");
    // The session died with the game running, nothing reaped it yet.
    p.set_state(CONTAINER, "exited");
    let e = sandbox::delete(&ctx, &a, true, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::SavePending, "{e}");
    assert!(e.detail.contains("example-game"), "{e}");
    assert!(ctx.paths.data_dir.join("homes/stream-a").is_dir());
    assert_eq!(dir, vault(&ctx, "example-game"));
}

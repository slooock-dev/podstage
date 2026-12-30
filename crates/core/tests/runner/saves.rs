//! The engine around the game: order, marker, signals, deferral, the
//! engine's failures and a real run end to end.

use std::fs;
use std::sync::Mutex;
use std::time::Duration;

use podstage_testkit::covers;
use rustix::process::Signal;

use super::support::{PREFIX_LOCK, Scene, alive_after, finish, held, helper, signal, until, wait};

/// Real engine runs scan every process for their game's marker: the tests
/// that run them take turns, each on a game no other test starts
/// (`sample-quest`, `demo-racer`). A test on the recording engine never
/// starts these two: its game alive during a real post defers that post.
pub static REAL_ENGINE: Mutex<()> = Mutex::new(());

/// Engine runs are `podstage saves ...` of the staged binary without the
/// save marker; the game has it. Pre runs before the game, post after.
#[test]
fn test_engine_runs_never_carry_the_marker() {
    covers!("R-GRN-02", "F-GRN-08", "F-GRN-07", "R-SAV-29");
    let scene = Scene::new();
    let vault = scene.plain_vault("example-game");
    let log = scene.seat.join("engine.log");
    let mut game = scene.native(
        "example-game",
        &format!(
            "echo \"game marker=$PODSTAGE_SAVES_GAME\" >> '{}'; [ -f '{}' ] && echo playing >> '{}'; exit 0",
            log.display(),
            scene.home_file(".cache/podstage/playing.json").display(),
            log.display(),
        ),
    );
    game.vault = vault.display().to_string();
    scene.games(&[game]);
    // A runner that inherited the marker still starts the engine without.
    let child = scene
        .runner("example-game", &[])
        .env("PODSTAGE_SAVES_GAME", "example-game")
        .spawn()
        .unwrap();
    let pid = child.id();
    let ran = finish(child);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    let staged = scene.home.join(podstage_core::runner::STAGED);
    let v = vault.display();
    assert_eq!(
        scene.engine_log(),
        format!(
            "argv0={staged}\nargs=saves pre {v} --pid {pid} --game example-game\nmarker=unset\npre-done\n\
             game marker=example-game\nplaying\n\
             argv0={staged}\nargs=saves post {v}\nmarker=unset\n",
            staged = staged.display()
        )
    );
    assert!(scene.read_home(".cache/podstage/playing.json").is_none());
    let played = scene.json(&scene.home_file(".local/share/podstage/played.json"));
    assert!(
        played["example-game"].as_str().unwrap().ends_with("+00:00"),
        "{played}"
    );
    assert!(
        scene
            .read_home(".cache/podstage/saves-elsewhere.json")
            .is_none_or(|t| !t.contains("example-game"))
    );
}

/// SIGINT during pre lets the engine finish, starts no game and exits 130.
#[test]
fn test_interrupt_during_pre_waits_for_the_engine() {
    covers!("T-GRN-02", "R-GRN-03", "R-SAV-31");
    let scene = Scene::new();
    let mut game = scene.native("example-game", "touch ran");
    game.vault = scene.plain_vault("example-game").display().to_string();
    scene.games(&[game]);
    scene.control("pre.sleep", "1");
    let mut child = scene.runner("example-game", &[]).spawn().unwrap();
    until("pre to start", || !scene.engine_calls().is_empty());
    signal(child.id(), Signal::INT);
    let status = wait(&mut child);
    assert_eq!(status.code(), Some(130));
    assert!(
        scene.engine_log().contains("pre-done"),
        "{}",
        scene.engine_log()
    );
    assert_eq!(scene.engine_calls().len(), 1, "{}", scene.engine_log());
    assert!(!scene.home.join("ran").exists());
    assert!(scene.read_home(".cache/podstage/playing.json").is_none());
}

/// A stop signal after pre waits for the game and then posts; the game
/// itself stays stoppable.
#[test]
fn test_signalled_runner_waits_for_the_game_then_posts() {
    covers!("T-GRN-01", "R-GRN-03");
    let scene = Scene::new();
    let s = scene.seat.display();
    let mut game = scene.native(
        "example-game",
        &format!("echo $$ > '{s}/game.pid'; while [ ! -f '{s}/go' ]; do sleep 0.05; done; exit 5"),
    );
    game.vault = scene.plain_vault("example-game").display().to_string();
    scene.games(&[game]);

    let mut child = scene.runner("example-game", &[]).spawn().unwrap();
    until("the game to run", || scene.seat.join("game.pid").exists());
    for sig in [Signal::TERM, Signal::HUP, Signal::INT] {
        signal(child.id(), sig);
    }
    assert!(alive_after(&mut child, Duration::from_millis(300)));
    assert_eq!(scene.engine_calls().len(), 1);
    scene.control("go", "");
    assert_eq!(wait(&mut child).code(), Some(5));
    assert_eq!(scene.engine_calls().len(), 2, "{}", scene.engine_log());

    fs::remove_file(scene.seat.join("go")).unwrap();
    fs::remove_file(scene.seat.join("game.pid")).unwrap();
    let mut child = scene.runner("example-game", &[]).spawn().unwrap();
    until("the game to run", || scene.seat.join("game.pid").exists());
    let game_pid: u32 = fs::read_to_string(scene.seat.join("game.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    signal(game_pid, Signal::TERM);
    assert_eq!(wait(&mut child).code(), Some(128 + 15));
    assert_eq!(scene.engine_calls().len(), 4, "{}", scene.engine_log());
}

/// A game that cannot be spawned exits 127 and still gets its post and
/// its `played.json` entry.
#[test]
fn test_spawn_failure_exits_127_and_still_posts() {
    covers!("T-GRN-03");
    let scene = Scene::new();
    let mut game = scene.native("example-game", "");
    game.argv = vec![scene.root.join("missing/game").display().to_string()];
    game.vault = scene.plain_vault("example-game").display().to_string();
    scene.games(&[game]);
    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(127), "{ran:?}");
    assert!(
        ran.said()[0].starts_with("Example Game: cannot start "),
        "{ran:?}"
    );
    let calls = scene.engine_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[1].starts_with("post "), "{calls:?}");
    assert!(
        scene
            .read_home(".local/share/podstage/played.json")
            .is_some()
    );
}

/// The engine's failures never stop the game: a failed pre still starts
/// it and posts, and the runner exits with the game's status. A pre that
/// found the vault lock held elsewhere gets no post.
#[test]
fn test_engine_failure_never_fails_the_game() {
    covers!("R-SAV-24");
    let scene = Scene::new();
    let mut game = scene.native("example-game", "exit 0");
    game.vault = scene.plain_vault("example-game").display().to_string();
    scene.games(&[game]);
    scene.control("pre.exit", "1");
    scene.control("post.exit", "1");
    assert_eq!(scene.run("example-game", &[]).code, Some(0));
    assert_eq!(scene.engine_calls().len(), 2);

    scene.control("pre.exit", "75");
    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert_eq!(scene.engine_calls().len(), 3, "{}", scene.engine_log());
    assert_eq!(
        ran.said(),
        vec![
            "Example Game: its save vault is busy elsewhere; this run starts without save sync"
                .to_owned()
        ]
    );
    let elsewhere = scene.json(&scene.home_file(".cache/podstage/saves-elsewhere.json"));
    assert!(elsewhere.get("example-game").is_some(), "{elsewhere}");

    // The engine role itself: an error exits 1 and is printed.
    let mut engine = helper("runner::engine_helper");
    let missing = scene.root.join("no-vault");
    engine
        .env(
            super::support::ENGINE_ENV,
            format!("saves\npost\n{}", missing.display()),
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let ran = finish(engine.spawn().unwrap());
    assert_eq!(ran.code, Some(1), "{ran:?}");
    assert!(ran.stderr.contains("podstage saves post: "), "{ran:?}");
}

/// Killed during the game, the runner leaves the prefix lock with the game
/// and posts nothing: the watcher posts once the game ends.
#[test]
fn test_killed_runner_leaves_the_lock_with_the_game() {
    covers!("R-SAV-31");
    let scene = Scene::new();
    let lock = scene.lock_file(PREFIX_LOCK);
    let s = scene.seat.display();
    let mut game = scene.native(
        "example-game",
        &format!("touch '{s}/running'; while [ ! -f '{s}/go' ]; do sleep 0.05; done"),
    );
    game.lock = lock.display().to_string();
    game.vault = scene.plain_vault("example-game").display().to_string();
    scene.games(&[game]);
    let mut child = scene.runner("example-game", &[]).spawn().unwrap();
    until("the game to run", || scene.seat.join("running").exists());
    signal(child.id(), Signal::KILL);
    wait(&mut child);
    assert!(held(&lock), "the lock went with the runner");
    scene.control("go", "");
    until("the game to end", || !held(&lock));
    assert_eq!(scene.engine_calls().len(), 1, "{}", scene.engine_log());
}

/// A game whose launcher returns while a process of it still carries the
/// marker: post defers, the saves stay unmirrored until it ends.
#[test]
fn test_post_deferred_while_marker_processes_remain() {
    covers!("F-GRN-08", "R-SAV-31");
    let _engine = REAL_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let scene = Scene::new();
    scene.real_engine();
    let host = scene.root.join("host-saves/sample-quest");
    let sandbox = scene.home.join("saves/sample-quest");
    let vault = scene.vault("sample-quest", &host, &sandbox);
    let pid_file = scene.seat.join("child.pid");
    let mut game = scene.native(
        "sample-quest",
        &format!(
            "echo quest > save.dat; sleep 30 </dev/null >/dev/null 2>&1 & echo $! > '{}'",
            pid_file.display()
        ),
    );
    game.cwd = sandbox.display().to_string();
    game.vault = vault.display().to_string();
    scene.games(&[game]);
    let ran = scene.run("sample-quest", &[]);
    let child: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    signal(child, Signal::KILL);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert!(
        ran.stdout.contains(
            "game 'sample-quest' still running (the launcher returned), synced when it ends"
        ),
        "{ran:?}"
    );
    assert!(
        !host.join("save.dat").exists(),
        "post mirrored a running game"
    );
    let state = scene.json(&vault.join("state.json"));
    assert_eq!(state["running"]["game"], "sample-quest", "{state}");
}

/// A native game runs with pre and post for real: its save reaches the
/// host folder, the play state is recorded.
#[test]
fn test_native_game_end_to_end() {
    covers!("F-GRN-01", "F-GRN-07", "F-GRN-08", "R-SAV-29");
    let _engine = REAL_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let scene = Scene::new();
    scene.real_engine();
    let host = scene.root.join("host-saves/sample-quest");
    let sandbox = scene.home.join("saves/sample-quest");
    let vault = scene.vault("sample-quest", &host, &sandbox);
    fs::write(host.join("old.dat"), "from the host\n").unwrap();
    let mut game = scene.native(
        "sample-quest",
        "test -f old.dat || exit 9; echo played > save.dat",
    );
    game.cwd = sandbox.display().to_string();
    game.vault = vault.display().to_string();
    scene.games(&[game]);
    let ran = scene.run("sample-quest", &[]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert_eq!(
        fs::read_to_string(host.join("save.dat")).unwrap(),
        "played\n"
    );
    let state = scene.json(&vault.join("state.json"));
    assert!(state.get("running").is_none_or(|r| r.is_null()), "{state}");
    let played = scene.json(&scene.home_file(".local/share/podstage/played.json"));
    assert!(played.get("sample-quest").is_some(), "{played}");
    assert!(scene.read_home(".cache/podstage/playing.json").is_none());
}

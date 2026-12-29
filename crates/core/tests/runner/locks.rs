//! The prefix lock and the save lock, with real flocks between processes.

use std::fs;
use std::time::Duration;

use podstage_testkit::covers;

use super::support::{
    FDS_ENV, PREFIX_LOCK, STRAY_ENV, Scene, alive_after, fds_game, finish, held, until, wait,
};

/// A held prefix lock refuses the start with 75 before anything runs,
/// names the holder of this session's record, and leaves the notice file
/// for the service.
#[test]
fn test_busy_writes_refused_json() {
    covers!("F-GRN-05", "T-PLK-02");
    let scene = Scene::new();
    let lock = scene.lock_file(PREFIX_LOCK);
    let mut game = scene.native("example-game", "touch ran");
    game.lock = lock.display().to_string();
    game.vault = scene.plain_vault("example-game").display().to_string();
    scene.games(&[game]);
    let holder = fs::File::open(&lock).unwrap();
    holder.lock().unwrap();
    fs::create_dir_all(scene.share.join("locks")).unwrap();
    let record = serde_json::json!({
        "game": "example-game",
        "session": "stream-b",
        "since": "2026-12-20T10:00:00+0000",
        "pid": std::process::id(),
    });
    fs::write(
        scene.share.join("locks/0123456789abcdef.json"),
        record.to_string(),
    )
    .unwrap();

    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(75), "{ran:?}");
    assert_eq!(
        ran.said(),
        vec!["Example Game runs in stream-b since 2026-12-20T10:00:00+0000".to_owned()]
    );
    let refused = scene.json(&scene.home_file(".cache/podstage/refused.json"));
    assert_eq!(refused["game"], "example-game");
    assert!(
        refused["since"].as_u64().unwrap() > 1_700_000_000,
        "{refused}"
    );
    assert!(
        scene.engine_calls().is_empty(),
        "pre ran: {}",
        scene.engine_log()
    );
    assert!(scene.read_home(".cache/podstage/playing.json").is_none());
    assert!(!scene.home.join("ran").exists());

    // A record whose runner is gone names nobody.
    fs::remove_file(scene.share.join("locks/0123456789abcdef.json")).unwrap();
    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(75));
    assert_eq!(ran.said(), vec!["Example Game runs elsewhere".to_owned()]);
}

/// The game inherits the prefix lock and no other descriptor of the
/// runner: no pipe, socket or file it did not open itself.
#[test]
fn test_exactly_one_descriptor_is_inherited() {
    covers!("T-PLK-01");
    let scene = Scene::new();
    let lock = scene.lock_file(PREFIX_LOCK);
    let mut game = scene.native("example-game", "");
    game.argv = fds_game();
    game.lock = lock.display().to_string();
    scene.games(&[game]);
    let out = scene.seat.join("fds.txt");
    let mut cmd = scene.runner("example-game", &[]);
    // A descriptor the runner holds without close-on-exec.
    cmd.env(FDS_ENV, &out).env(STRAY_ENV, &scene.root);
    let ran = finish(cmd.spawn().unwrap());
    assert_eq!(ran.code, Some(0), "{ran:?}");
    let fds: Vec<String> = fs::read_to_string(&out)
        .unwrap()
        .lines()
        .filter(|l| !matches!(l.split(' ').next(), Some("0" | "1" | "2")))
        .map(str::to_owned)
        .collect();
    assert_eq!(fds.len(), 1, "{fds:?}");
    assert!(fds[0].ends_with(&lock.display().to_string()), "{fds:?}");
}

/// A process the game leaves behind keeps the prefix lock after the runner
/// exited: a Wine server still writing the prefix holds it.
#[test]
fn test_lingering_grandchild_keeps_the_lock() {
    covers!("T-PLK-01");
    let scene = Scene::new();
    let lock = scene.lock_file(PREFIX_LOCK);
    let pid_file = scene.seat.join("linger.pid");
    let mut game = scene.native(
        "example-game",
        &format!(
            "sleep 30 </dev/null >/dev/null 2>&1 & echo $! > '{}'",
            pid_file.display()
        ),
    );
    game.lock = lock.display().to_string();
    scene.games(&[game]);
    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    let pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(held(&lock), "the lock went with the runner");
    super::support::signal(pid, rustix::process::Signal::KILL);
    until("the lock to be free", || !held(&lock));
}

/// A missing lock folder exits 1: nothing is created and nothing runs.
#[test]
fn test_missing_lock_folder_exits_1_and_starts_nothing() {
    covers!("T-PLK-03");
    let scene = Scene::new();
    let mut game = scene.native("example-game", "touch ran");
    let missing = scene.data.join("gone");
    game.lock = missing.join(PREFIX_LOCK).display().to_string();
    game.vault = scene.plain_vault("example-game").display().to_string();
    scene.games(&[game]);
    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(1), "{ran:?}");
    assert!(
        ran.said()[0].starts_with("Example Game: prefix lock "),
        "{ran:?}"
    );
    assert!(!missing.exists());
    assert!(scene.engine_calls().is_empty());
    assert!(!scene.home.join("ran").exists());
    assert!(scene.read_home(".cache/podstage/playing.json").is_none());

    // The same for a save lock the service did not make.
    let mut game = scene.native("example-game", "touch ran");
    game.vault = scene.plain_vault("example-game").display().to_string();
    scene.games(&[game]);
    fs::remove_file(scene.data.join("locks/save-example-game.lock")).unwrap();
    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(1), "{ran:?}");
    assert!(
        ran.said()[0].starts_with("Example Game: save lock "),
        "{ran:?}"
    );
    assert!(!scene.home.join("ran").exists());
}

/// A host probe holds the lock for an instant: a start in that instant
/// waits it out instead of refusing.
#[test]
fn test_start_waits_out_a_host_probe() {
    covers!("T-PLK-04");
    let scene = Scene::new();
    let lock = scene.lock_file(PREFIX_LOCK);
    let mut game = scene.native("example-game", "exit 0");
    game.lock = lock.display().to_string();
    scene.games(&[game]);
    let probe = fs::File::open(&lock).unwrap();
    probe.lock().unwrap();
    let mut child = scene.runner("example-game", &[]).spawn().unwrap();
    assert!(alive_after(&mut child, Duration::from_millis(200)));
    probe.unlock().unwrap();
    assert_eq!(wait(&mut child).code(), Some(0));
}

/// Two sessions on one game: the first holds the save lock from pre to
/// post, the second runs its game without pre and post and says so. Both
/// vaults mirror one host folder; only the first one is mirrored.
#[test]
fn test_second_session_runs_the_game_without_save_sync() {
    covers!("F-GRN-08", "R-SAV-29");
    let _engine = super::saves::REAL_ENGINE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let first = Scene::new();
    let second = first.other("stream-b");
    let host = first.root.join("host-saves/demo-racer");
    let mut vaults = Vec::new();
    for (scene, script) in [
        (
            &first,
            format!(
                "echo first > save.dat; touch '{0}/running'; while [ ! -f '{0}/go' ]; do sleep 0.05; done",
                first.seat.display()
            ),
        ),
        (&second, "echo second > save.dat".to_owned()),
    ] {
        scene.real_engine();
        let sandbox = scene.home.join("saves/demo-racer");
        let vault = scene.vault("demo-racer", &host, &sandbox);
        let mut game = scene.native("demo-racer", &script);
        game.cwd = sandbox.display().to_string();
        game.vault = vault.display().to_string();
        scene.games(&[game]);
        vaults.push(vault);
    }

    let a = first.runner("demo-racer", &[]).spawn().unwrap();
    until("the first game to run", || {
        first.seat.join("running").exists()
    });
    let ran = second.run("demo-racer", &[]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert_eq!(
        ran.said(),
        vec![
            "Demo Racer: its saves sync in another session; this run starts without save sync"
                .to_owned()
        ]
    );
    let elsewhere = second.json(&second.home_file(".cache/podstage/saves-elsewhere.json"));
    assert_eq!(elsewhere["demo-racer"]["started"], super::support::STARTED);
    let mut untouched: Vec<String> = fs::read_dir(&vaults[1])
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    untouched.sort();
    assert_eq!(untouched, ["lock", "pairs.json"]);
    assert!(
        !host.join("save.dat").exists(),
        "the second session mirrored"
    );

    fs::write(first.seat.join("go"), "").unwrap();
    let a = finish(a);
    assert_eq!(a.code, Some(0), "{a:?}");
    assert_eq!(
        fs::read_to_string(host.join("save.dat")).unwrap(),
        "first\n"
    );
    assert!(
        first
            .read_home(".cache/podstage/saves-elsewhere.json")
            .is_none_or(|t| !t.contains("demo-racer"))
    );
}

//! Paths in the games list are claims: the game can rewrite the
//! list, so every check runs against what the host set and the game
//! cannot: the session's sid (`PS_SESSION`), the bound vaults
//! (`PS_SAVES_VAULT`), the lock and build record folders.

use std::fs;
use std::os::unix::fs::symlink;
use std::time::Duration;

use podstage_proto::api::GameKind;
use podstage_proto::session_files::ManifestGame;
use podstage_testkit::covers;

use super::support::{PREFIX_LOCK, Scene, held, script, wait};

/// The line of a refused vault claim.
fn not_ours(vault: &str) -> String {
    format!("Example Game: the save vault {vault} is no vault of this game; saves are not synced")
}

/// A vault that is not one the host bound for this session starts the
/// game without the engine, with one line and no notice: another
/// session's vault, a made-up folder that links to the session's vault
/// root, a shared vault of a game the host does not share, any other
/// shape.
#[test]
fn test_foreign_vault_runs_without_save_sync() {
    covers!("F-GRN-08");
    let scene = Scene::new();
    let foreign = scene.other("stream-b").plain_vault("example-game");
    let own = scene.plain_vault("example-game");
    let unshared = scene.shared_vault("example-game", false);
    let alt = scene.root.join("alt/saves");
    fs::create_dir_all(&alt).unwrap();
    symlink(scene.data.join("saves/stream-a"), alt.join("stream-a")).unwrap();
    fs::create_dir_all(scene.root.join("alt/locks")).unwrap();
    fs::write(scene.root.join("alt/locks/save-example-game.lock"), "").unwrap();
    let data = scene.data.display().to_string();
    for vault in [
        foreign.display().to_string(),
        alt.join("stream-a/example-game").display().to_string(),
        unshared.display().to_string(),
        format!("{data}/saves/stream-a/demo"),
        format!("{data}/vaults/stream-a/example-game"),
        format!("{data}/saves/stream-a/../stream-a/example-game"),
        "data/saves/stream-a/example-game".to_owned(),
    ] {
        let mut game = scene.native("example-game", "touch ran");
        game.vault = vault.clone();
        scene.games(&[game]);
        let ran = scene.run("example-game", &[]);
        assert_eq!(ran.code, Some(0), "{vault}: {ran:?}");
        assert_eq!(ran.said(), vec![not_ours(&vault)], "{vault}");
        assert!(
            scene.engine_calls().is_empty(),
            "{vault}: {}",
            scene.engine_log()
        );
        assert!(
            scene
                .read_home(".cache/podstage/saves-elsewhere.json")
                .is_none(),
            "{vault}: a refused claim is no save sync elsewhere"
        );
        assert!(scene.home.join("ran").exists(), "{vault}");
        fs::remove_file(scene.home.join("ran")).unwrap();
    }

    // The session's own vault and a shared one the host bound sync.
    let shared = scene.shared_vault("example-game", true);
    for vault in [own, shared] {
        let mut game = scene.native("example-game", "exit 0");
        game.vault = vault.display().to_string();
        scene.games(&[game]);
        let before = scene.engine_calls().len();
        let ran = scene.run("example-game", &[]);
        assert_eq!(ran.code, Some(0), "{ran:?}");
        assert!(ran.said().is_empty(), "{ran:?}");
        assert_eq!(
            scene.engine_calls().len(),
            before + 2,
            "{}",
            scene.engine_log()
        );
    }
}

/// A games list of another sandbox, with vault and build record rewritten
/// to match it, is refused with 2: nothing runs, nothing is written. So is
/// any start without the host's sid.
#[test]
fn test_list_of_another_sandbox_is_refused() {
    covers!("F-GRN-02");
    let scene = Scene::new();
    let other = scene.other("stream-b");
    let (mut game, proton) = proton_game(&scene);
    game.vault = other.plain_vault("example-game").display().to_string();
    let mut record = scene.build_record("example-game", "GE-Proton9-20");
    record.sandbox = podstage_proto::Sid::parse("stream-b").unwrap();
    game.build_record = Some(record);
    scene.games_of("stream-b", &[game]);
    let ran = scene.run("example-game", &["--", &proton]);
    assert_eq!(ran.code, Some(2), "{ran:?}");
    assert_eq!(
        ran.said(),
        vec![format!(
            "the game list {} is of sandbox stream-b, this session is stream-a",
            scene
                .home_file(".local/share/podstage/games.json")
                .display()
        )]
    );
    assert!(scene.engine_calls().is_empty());
    assert!(!scene.data.join("games/example-game/proton-build").exists());
    assert!(scene.read_home(".cache/podstage/playing.json").is_none());

    scene.anchors.borrow_mut().session = String::new();
    let ran = scene.run("example-game", &["--", &proton]);
    assert_eq!(ran.code, Some(2), "{ran:?}");
    assert_eq!(
        ran.said(),
        vec!["no session sandbox is set (PS_SESSION); the game list cannot be checked".to_owned()]
    );
}

/// The data folder is the anchor of every lock and record path: without it
/// set, or set relative, no start is checked and none runs.
#[test]
fn test_start_without_the_data_folder_is_refused() {
    covers!("T-PLK-03", "F-GRN-06");
    let scene = Scene::new();
    let lock = scene.lock_file(PREFIX_LOCK);
    let mut game = scene.native("example-game", "touch ran");
    game.lock = lock.display().to_string();
    scene.games(&[game]);
    let line = "no data folder is set (PS_DATA_DIR); the game's locks cannot be found";
    for data in ["", "data"] {
        scene.anchors.borrow_mut().data = data.to_owned();
        let ran = scene.run("example-game", &[]);
        assert_eq!(ran.code, Some(2), "{data:?}: {ran:?}");
        assert_eq!(ran.said(), vec![line.to_owned()], "{data:?}");
        assert!(scene.read_home(".cache/podstage/playing.json").is_none());
        assert!(!scene.home.join("ran").exists(), "{data:?}: the game ran");
    }
}

/// The prefix lock is the session's lock of the claimed name, never a file
/// elsewhere, also for a game without a vault; a name that is no prefix
/// lock's refuses the start with 1.
#[test]
fn test_prefix_lock_comes_from_the_session_locks_folder() {
    covers!("T-PLK-03", "F-GRN-05");
    let scene = Scene::new();
    let elsewhere = scene.root.join("elsewhere/locks");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join(PREFIX_LOCK), "").unwrap();
    let foreign = fs::File::open(elsewhere.join(PREFIX_LOCK)).unwrap();
    foreign.lock().unwrap();
    let own = scene.lock_file(PREFIX_LOCK);
    let s = scene.seat.display();
    let mut game = scene.native(
        "example-game",
        &format!("touch '{s}/running'; while [ ! -f '{s}/go' ]; do sleep 0.05; done"),
    );
    game.lock = elsewhere.join(PREFIX_LOCK).display().to_string();
    scene.games(&[game]);
    let mut child = scene.runner("example-game", &[]).spawn().unwrap();
    while !scene.seat.join("running").exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the runner ended before its game ran: {status}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(held(&own), "the session's lock is not held");
    scene.control("go", "");
    assert_eq!(wait(&mut child).code(), Some(0));
    drop(foreign);

    for name in [
        "prefix.lock",
        "0123456789ABCDEF.lock",
        "save-example-game.lock",
    ] {
        let lock = scene.lock_file(name);
        let mut game = scene.native("example-game", "touch ran");
        game.lock = lock.display().to_string();
        scene.games(&[game]);
        let ran = scene.run("example-game", &[]);
        assert_eq!(ran.code, Some(1), "{name}: {ran:?}");
        assert_eq!(
            ran.said(),
            vec![format!(
                "Example Game: prefix lock {} is no lock of this session; the game does not run unlocked",
                lock.display()
            )]
        );
        assert!(!scene.home.join("ran").exists());
    }

    // A link at the lock's name is no lock: opened with no link followed,
    // it fails, and the game does not run unlocked.
    let target = scene.root.join("elsewhere/target.lock");
    fs::write(&target, "").unwrap();
    let lock = scene.data.join("locks").join(PREFIX_LOCK);
    fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(&target, &lock).unwrap();
    let mut game = scene.native("example-game", "touch ran");
    game.lock = lock.display().to_string();
    scene.games(&[game]);
    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(1), "{ran:?}");
    let said = ran.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with(&format!(
            "Example Game: prefix lock {} cannot be opened",
            lock.display()
        )),
        "{said:?}"
    );
    assert!(!scene.home.join("ran").exists());
}

fn proton_game(scene: &Scene) -> (ManifestGame, String) {
    let tool = scene.tool("GE-Proton9-20", b"1700000000 GE-Proton9-20\n");
    script(&tool.join("proton"), "#!/bin/sh\nexit 0\n");
    let mut game = scene.native("example-game", "");
    game.kind = GameKind::Proton;
    game.proton = tool.display().to_string();
    game.proton_pinned = true;
    (game, tool.join("proton").display().to_string())
}

/// The build record goes only to the session's record folder: never for
/// another session, never to the folder the claim names, never through a
/// link.
#[test]
fn test_foreign_build_record_is_not_written() {
    covers!("F-GRN-06");
    let scene = Scene::new();
    let (mut game, proton) = proton_game(&scene);
    let record = scene.data.join("games/example-game/proton-build");

    // Another session's record.
    let mut other_session = scene.build_record("example-game", "GE-Proton9-20");
    other_session.sandbox = podstage_proto::Sid::parse("stream-b").unwrap();
    game.build_record = Some(other_session);
    scene.games(&[game.clone()]);
    assert_eq!(scene.run("example-game", &["--", &proton]).code, Some(0));
    assert!(!record.exists(), "another session's record was written");

    // A record claimed in another folder goes to the session's.
    let mut other_data = scene.build_record("example-game", "GE-Proton9-20");
    let foreign = scene.root.join("elsewhere/games/example-game");
    fs::create_dir_all(&foreign).unwrap();
    other_data.path = foreign.join("proton-build").display().to_string();
    game.build_record = Some(other_data);
    scene.games(&[game.clone()]);
    assert_eq!(scene.run("example-game", &["--", &proton]).code, Some(0));
    assert!(!foreign.join("proton-build").exists());
    assert!(record.exists(), "the session's record was not written");
    fs::remove_file(&record).unwrap();

    // The game's folder is a link to a folder elsewhere.
    let target = scene.root.join("target");
    fs::create_dir_all(&target).unwrap();
    fs::remove_dir(scene.data.join("games/example-game")).unwrap();
    symlink(&target, scene.data.join("games/example-game")).unwrap();
    game.build_record = Some(scene.build_record("example-game", "GE-Proton9-20"));
    scene.games(&[game.clone()]);
    assert_eq!(scene.run("example-game", &["--", &proton]).code, Some(0));
    assert!(
        !target.join("proton-build").exists(),
        "written through a link"
    );

    // Its own record is written.
    fs::remove_file(scene.data.join("games/example-game")).unwrap();
    game.build_record = Some(scene.build_record("example-game", "GE-Proton9-20"));
    scene.games(&[game]);
    assert_eq!(scene.run("example-game", &["--", &proton]).code, Some(0));
    assert!(record.exists());
}

/// The claim checks alone, against the host's sid and bound vaults.
#[test]
fn test_claim_shapes() {
    covers!("F-GRN-08", "T-PLK-03");
    use std::path::PathBuf;
    let scene = Scene::new();
    let sid = podstage_proto::Sid::parse("stream-a").unwrap();
    let bound = [
        PathBuf::from("/d/saves/stream-a"),
        PathBuf::from("/d/saves/_shared/example-game"),
    ];
    let mut game = scene.native("example-game", "");
    let mut accepts = |vault: &str, bound: &[PathBuf]| {
        game.vault = vault.to_owned();
        podstage_core::runner::claims::vault(&game, &sid, bound)
    };
    assert!(accepts("/d/saves/stream-a/example-game", &bound));
    assert!(accepts("/d/saves/_shared/example-game", &bound));
    assert!(!accepts("/d/saves/_shared/example-game", &bound[..1]));
    assert!(!accepts("/d/saves/stream-a/example-game", &[]));
    for refused in [
        "/d/saves/stream-b/example-game",
        "/e/saves/stream-a/example-game",
        "/d/saves/stream-a/demo",
        "/d/saves/stream-a/../stream-a/example-game",
        "d/saves/stream-a/example-game",
        "",
    ] {
        assert!(!accepts(refused, &bound), "{refused}");
    }
    // A bound root of another sandbox gives no vault.
    assert!(!accepts(
        "/d/saves/stream-b/example-game",
        &[PathBuf::from("/d/saves/stream-b")]
    ));

    let name = |lock: &str| {
        let mut g = scene.native("example-game", "");
        g.lock = lock.to_owned();
        podstage_core::runner::claims::prefix_lock_name(&g).map(str::to_owned)
    };
    assert_eq!(
        name("/anywhere/0123456789abcdef.lock").as_deref(),
        Some("0123456789abcdef.lock")
    );
    for refused in [
        "/d/locks/0123456789ABCDEF.lock",
        "/d/locks/0123456789abcde.lock",
        "/d/locks/save-example-game.lock",
        "",
    ] {
        assert_eq!(name(refused), None, "{refused}");
    }
}

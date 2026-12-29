//! Starting a game: refusals and exit statuses, Steam's chain, umu-run,
//! the environment and the build record.

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use podstage_core::run::Cmd;
use podstage_core::runner::{self, Inside, chain, umu};
use podstage_core::sys::{ProcRead, Procs, SystemProcs};
use podstage_proto::api::GameKind;
use podstage_proto::session_files::Ordered;
use podstage_testkit::covers;

use super::support::{PREFIX_LOCK, Scene, finish, script, until};

fn env_of(cmd: &Cmd, key: &str) -> Option<String> {
    cmd.env
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.to_string_lossy().into_owned())
}

fn nowhere() -> Inside {
    Inside {
        share: PathBuf::from("/nonexistent"),
        pv_rw: None,
        pv_ro: None,
        libraries: Vec::new(),
        root: PathBuf::from("/"),
        session: None,
        vaults: Vec::new(),
        data: None,
    }
}

/// A refused start prints its reason and exits 2 with nothing else done;
/// the game's status comes back as it is.
#[test]
fn test_exit_codes() {
    covers!("F-GRN-02", "R-GRN-04", "T-GRN-05");
    let scene = Scene::new();
    let mut quest = scene.native("example-game", "exit 3");
    quest.cwd = scene.root.display().to_string();
    let mut left_out = scene.native("game-two", "exit 0");
    left_out.startable = false;
    left_out.reason = "Game Two: its folder is missing".into();
    let mut big_picture = scene.native("game-three", "exit 0");
    big_picture.startable_nosteam = false;
    big_picture.reason = "Game Three needs Big Picture".into();
    let mut no_command = scene.native("game-four", "");
    no_command.argv.clear();
    let mut no_proton = scene.native("game-five", "");
    no_proton.kind = GameKind::Umu;
    no_proton.proton = scene.root.join("tools/GE-Proton9-20").display().to_string();
    let mut no_folder = scene.native("game-six", "exit 0");
    no_folder.cwd = scene.root.join("missing").display().to_string();
    let signalled = scene.native("game-seven", "kill -TERM $$");
    let not_executable = scene.root.join("not-executable");
    fs::write(&not_executable, "").unwrap();
    let mut no_exec = scene.native("game-eight", "");
    no_exec.argv = vec![not_executable.display().to_string()];
    scene.games(&[
        quest,
        left_out,
        big_picture,
        no_command,
        no_proton,
        no_folder,
        signalled,
        no_exec,
    ]);

    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(3), "{ran:?}");
    for (id, line) in [
        ("game-two", "Game Two: its folder is missing"),
        ("game-three", "Game Three needs Big Picture"),
        ("game-four", "Game Four has no command"),
        (
            "game-five",
            "Proton GE-Proton9-20 is not installed on the host",
        ),
        ("unknown-game", "no such game: unknown-game"),
    ] {
        let ran = scene.run(id, &[]);
        assert_eq!(ran.code, Some(2), "{id}: {ran:?}");
        assert_eq!(ran.said(), vec![line.to_owned()], "{id}");
    }
    // `startable_nosteam` refuses only the start without Steam's chain.
    let ran = scene.run("game-three", &["--", "/bin/sh", "-c", "exit 4"]);
    assert_eq!(ran.code, Some(4), "{ran:?}");
    let ran = scene.run("game-six", &[]);
    assert_eq!(ran.code, Some(1), "{ran:?}");
    assert!(
        ran.said()[0].starts_with("Game Six: cannot enter "),
        "{ran:?}"
    );
    assert_eq!(scene.run("game-seven", &[]).code, Some(128 + 15));
    assert_eq!(scene.run("game-eight", &[]).code, Some(126));
    // A refused start writes nothing.
    assert!(scene.read_home(".cache/podstage/playing.json").is_none());
    assert!(scene.engine_calls().is_empty());

    fs::write(
        scene.home_file(".local/share/podstage/games.json"),
        "{not json",
    )
    .unwrap();
    let ran = scene.run("example-game", &[]);
    assert_eq!(ran.code, Some(2), "{ran:?}");
    assert!(
        ran.said()[0].starts_with("cannot read the game list "),
        "{ran:?}"
    );
}

/// Steam's chain runs as given, even without a Proton in it; the runner
/// says so in one line for a pinned game. Unpinned, Steam's pick is the
/// choice and the runner says nothing.
#[test]
fn test_chain_without_proton_runs_and_prints_one_line() {
    covers!("F-GRN-03", "R-GRN-05");
    let scene = Scene::new();
    let pinned_tool = scene.tool("GE-Proton9-20", b"1700000000 GE-Proton9-20\n");
    let other_tool = scene.tool("proton_experimental", b"1700000001 experimental\n");
    script(
        &other_tool.join("proton"),
        &format!(
            "#!/bin/sh\necho \"compat=$STEAM_COMPAT_DATA_PATH args=$*\" > '{}/chain.out'\n",
            scene.seat.display()
        ),
    );
    let mut pinned = scene.native("example-game", "");
    pinned.kind = GameKind::Proton;
    pinned.proton = pinned_tool.display().to_string();
    pinned.proton_pinned = true;
    pinned.compat_external = true;
    pinned.compat_dir = scene.root.join("prefix").display().to_string();
    let mut unpinned = pinned.clone();
    unpinned.id = "game-two".into();
    unpinned.name = "Game Two".into();
    unpinned.proton_pinned = false;
    unpinned.compat_external = false;
    scene.games(&[pinned, unpinned]);

    let ran = scene.run("example-game", &["--", "/bin/sh", "-c", "exit 0"]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert_eq!(
        ran.said(),
        vec!["Example Game: Steam runs no Proton, the entry names GE-Proton9-20".to_owned()]
    );

    let proton = other_tool.join("proton").display().to_string();
    let ran = scene.run(
        "example-game",
        &["--", &proton, "waitforexitandrun", "game.exe"],
    );
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert_eq!(
        ran.said(),
        vec![
            "Example Game: Steam runs proton_experimental, the entry names GE-Proton9-20"
                .to_owned()
        ]
    );
    let out = fs::read_to_string(scene.seat.join("chain.out")).unwrap();
    assert_eq!(
        out.trim(),
        format!(
            "compat={} args=waitforexitandrun game.exe",
            scene.root.join("prefix").display()
        )
    );

    let ran = scene.run("game-two", &["--", &proton, "waitforexitandrun"]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert!(ran.said().is_empty(), "{ran:?}");
    let out = fs::read_to_string(scene.seat.join("chain.out")).unwrap();
    assert!(out.starts_with("compat= "), "no compat path: {out}");
    let ran = scene.run("game-two", &["--", "/bin/sh", "-c", "exit 0"]);
    assert_eq!(
        ran.said(),
        vec!["Game Two: Steam runs no Proton".to_owned()]
    );

    // One tool: the same folder name under another path.
    let game = runner_game(&scene, &pinned_tool);
    assert!(!chain::differs(&game, "/elsewhere/GE-Proton9-20"));
    assert!(chain::differs(&game, &other_tool.display().to_string()));
    assert!(chain::differs(&game, ""));
}

fn runner_game(
    scene: &Scene,
    tool: &std::path::Path,
) -> podstage_proto::session_files::ManifestGame {
    let mut game = scene.native("example-game", "");
    game.kind = GameKind::Proton;
    game.proton = tool.display().to_string();
    game.proton_pinned = true;
    game
}

/// The build record names the build that runs the prefix, measured at
/// each start, and the tool Steam ran when it is another one.
#[test]
fn test_build_record_written() {
    covers!("F-GRN-06", "T-GRN-04", "R-GRN-06");
    let scene = Scene::new();
    let pinned_tool = scene.tool("GE-Proton9-20", b"1700000000 GE-Proton9-20\n");
    let other_tool = scene.tool(
        "proton_experimental",
        b" \"17000\\00001 exp\x01\"  \nsecond\n",
    );
    script(&other_tool.join("proton"), "#!/bin/sh\nexit 0\n");
    script(&pinned_tool.join("proton"), "#!/bin/sh\nexit 0\n");
    let mut game = runner_game(&scene, &pinned_tool);
    // The prefix lock names the session's data folder for the record.
    let lock = scene.lock_file(PREFIX_LOCK).display().to_string();
    game.lock = lock.clone();
    game.build_record = Some(scene.build_record("example-game", "GE-Proton9-20"));
    let mut claim = scene.native("game-two", "exit 0");
    claim.kind = GameKind::Proton;
    claim.proton = pinned_tool.display().to_string();
    let mut wrong = scene.build_record("game-two", "GE-Proton9-20");
    wrong.path = scene
        .data
        .join("elsewhere/proton-build")
        .display()
        .to_string();
    claim.build_record = Some(wrong);
    claim.lock = lock;
    scene.games(&[game, claim]);
    let record = scene.data.join("games/example-game/proton-build");

    let pinned = pinned_tool.join("proton").display().to_string();
    assert_eq!(scene.run("example-game", &["--", &pinned]).code, Some(0));
    let first = scene.json(&record);
    assert_eq!(first["build"], "1700000000 GE-Proton9-20");
    assert_eq!(first["tool"], "GE-Proton9-20");
    assert_eq!(first["sandbox"], "stream-a");
    assert!(first["at"].as_str().unwrap().ends_with("+0000"), "{first}");

    // Steam updated the tool in the session: the next start records it.
    fs::write(pinned_tool.join("version"), "1700000500 GE-Proton9-20\n").unwrap();
    assert_eq!(scene.run("example-game", &["--", &pinned]).code, Some(0));
    assert_eq!(scene.json(&record)["build"], "1700000500 GE-Proton9-20");

    // Steam ran another tool: the record names it, normalised.
    let other = other_tool.join("proton").display().to_string();
    assert_eq!(scene.run("example-game", &["--", &other]).code, Some(0));
    let ran_other = scene.json(&record);
    assert_eq!(ran_other["build"], "1700000001 exp");
    assert_eq!(ran_other["tool"], "proton_experimental");

    // A record path outside the game's own folder is a claim: not written.
    assert_eq!(scene.run("game-two", &["--", &pinned]).code, Some(0));
    assert!(!scene.data.join("elsewhere").exists());
}

/// Without Steam's chain a proton or umu game runs through umu-run on the
/// host's prefix and Proton.
#[test]
fn test_umu_command() {
    covers!("F-GRN-04");
    let scene = Scene::new();
    let tool = scene.tool("GE-Proton9-20", b"1\n");
    let mut game = runner_game(&scene, &tool);
    game.argv = vec!["/games/example/game.exe".into(), "-windowed".into()];
    game.compat_dir = "/prefixes/example-game".into();
    let env = vec![(OsString::from("A"), OsString::from("1"))];
    let cmd = umu::command(&game, &["-extra".into()], env.clone()).unwrap();
    assert_eq!(cmd.program, OsString::from("umu-run"));
    assert_eq!(
        cmd.args,
        ["/games/example/game.exe", "-windowed", "-extra"].map(OsString::from)
    );
    assert_eq!(env_of(&cmd, "A").as_deref(), Some("1"));
    assert_eq!(
        env_of(&cmd, "WINEPREFIX").as_deref(),
        Some("/prefixes/example-game")
    );
    assert_eq!(env_of(&cmd, "PROTONPATH"), Some(tool.display().to_string()));
    assert_eq!(
        env_of(&cmd, "GAMEID").as_deref(),
        Some("podstage-example-game")
    );

    game.gameid = "umu-1234".into();
    let cmd = umu::command(&game, &[], Vec::new()).unwrap();
    assert_eq!(env_of(&cmd, "GAMEID").as_deref(), Some("umu-1234"));
    // The entry's own GAMEID wins: the runner's environment carries it.
    game.env = Ordered(vec![("GAMEID".into(), "own".into())]);
    let cmd = umu::command(&game, &[], Vec::new()).unwrap();
    assert_eq!(env_of(&cmd, "GAMEID"), None);

    game.proton = scene.root.join("tools/missing").display().to_string();
    game.proton_name = "GE-Proton9-20".into();
    assert_eq!(
        umu::command(&game, &[], Vec::new()).unwrap_err(),
        "Proton GE-Proton9-20 is not installed on the host"
    );
}

/// The game's environment: its own variables in order, the pressure-vessel
/// lists appended to what came in, and the save marker.
#[test]
fn test_environment_appends_pressure_vessel_lists() {
    covers!("R-GRN-02");
    let scene = Scene::new();
    let mut game = scene.native("example-game", "");
    game.env = Ordered(vec![
        ("B".into(), "2".into()),
        ("PRESSURE_VESSEL_FILESYSTEMS_RW".into(), "/entry".into()),
        ("A".into(), "1".into()),
    ]);
    game.pv_rw = vec!["/record-a".into(), "/record-b".into()];
    game.pv_ro = vec!["/ro".into()];
    let mut inside = nowhere();
    inside.pv_rw = Some("/inherited".into());
    let env = runner::environment(&game, &inside);
    let pairs: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    let s = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    assert_eq!(
        pairs,
        vec![
            s("B", "2"),
            s("PRESSURE_VESSEL_FILESYSTEMS_RW", "/entry"),
            s("A", "1"),
            s(
                "PRESSURE_VESSEL_FILESYSTEMS_RW",
                "/inherited:/entry:/record-a:/record-b"
            ),
            s("PRESSURE_VESSEL_FILESYSTEMS_RO", "/ro"),
            s("PODSTAGE_SAVES_GAME", "example-game"),
        ]
    );
}

/// The runner is a child subreaper (`sys::adopt_orphans`, as
/// `podstage game-run`): an orphan of the game stays below it, in the
/// game's tree the save engine walks, and is reaped once it ended while
/// the game runs on. Below init it would leave the tree, and an
/// unreadable one would no longer hold a post back, silently.
#[test]
fn test_the_runner_keeps_and_reaps_the_games_orphans() {
    covers!("R-SAV-13", "F-GRN-01");
    let s = Scene::new();
    s.games(&[s.native("example-game", "( sleep 1 & ); exec sleep 5")]);
    let mut child = s.runner("example-game", &[]).spawn().unwrap();
    let runner = child.id();
    let procs = SystemProcs::new();
    let orphan = || {
        let short = [b"sleep".to_vec(), b"1".to_vec()];
        procs.pids().unwrap().into_iter().find(|p| {
            matches!(procs.stat(*p), ProcRead::Found(st) if st.ppid == runner)
                && matches!(procs.cmdline(*p), ProcRead::Found(c) if c == short)
        })
    };
    until("the orphan below the runner", || orphan().is_some());
    let pid = orphan().unwrap();
    until("the orphan reaped", || {
        matches!(procs.stat(pid), ProcRead::Gone)
    });
    assert!(child.try_wait().unwrap().is_none(), "the game runs on");
    assert_eq!(finish(child).code, Some(0));
}

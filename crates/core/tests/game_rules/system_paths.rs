//! The system paths no mount may hide, as written and as resolved.

use serde_json::{Value, json};

use super::*;

#[test]
fn test_resolved_system_paths_are_never_bound() {
    covers!("R-GAM-13", "F-GAM-07");
    // Home forms pass the file's rules: only the host home decides where
    // they land. Resolved into a system tree they leave the game out and
    // are never a row, whatever the caller ran first.
    let at = |home: &str| Roots {
        home: Some(PathBuf::from(home)),
        host_home: Some(PathBuf::from(home)),
        ..roots()
    };
    let mount = |m: &str| RawGame {
        mounts: vec![m.to_owned(), "/srv/games/shared".to_owned()],
        ..native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh")
    };
    let desktop = RawGame {
        prefix_path: "~/desktop/compatdata/4242".to_owned(),
        ..proton(
            "example-game",
            "Example Game",
            "/srv/games/example/Game.exe",
            PrefixMode::Desktop,
        )
    };
    let cases = [
        (
            mount("~/../../etc"),
            at("/home/user1"),
            "/home/user1/../../etc",
        ),
        (
            mount("/srv/${HOST_HOME}/../../../etc:rw"),
            at("/home/user1"),
            "/srv/home/user1/../../../etc",
        ),
        (mount("~/Games"), at("/home/player"), "/home/player/Games"),
        (
            desktop.clone(),
            at("/home/player"),
            "/home/player/desktop/compatdata/4242",
        ),
    ];
    for (raw, roots, hidden) in cases {
        let g = Game::parse(&raw, &roots).unwrap_or_else(|e| panic!("{hidden}: {e}"));
        let out = model::left_out(&sandbox("stream-a", 47989), slice::from_ref(&g), &facts());
        assert_eq!(out, [(g.id.clone(), vec![Reason::HidesSystem])], "{hidden}");
        let rows = mounts::rows(&g);
        assert!(
            rows.iter().all(|r| !config::is_system_path(&r.path)),
            "{hidden}: {rows:?}"
        );
        assert_eq!(mounts::hidden(&g), [PathBuf::from(hidden)]);
        let (bound, missing) = mounts::for_session(slice::from_ref(&g));
        assert!(bound.iter().all(|r| r.path != Path::new(hidden)));
        assert!(
            missing.contains(&Missing {
                game: g.id.clone(),
                path: PathBuf::from(hidden),
                cause: Cause::HidesSystem,
            }),
            "{hidden}: {missing:?}"
        );
    }
    // The other rows stay: the own mount beside it, the lock folder beside
    // the refused prefix.
    let g = Game::parse(&mount("~/Games"), &at("/home/player")).unwrap();
    assert_eq!(
        rows_json(&mounts::rows(&g)),
        json!([
            {"origin": "target", "path": "/srv/games/racer", "writable": false},
            {"origin": "added", "path": "/srv/games/shared", "writable": false},
        ])
    );
    let g = Game::parse(&desktop, &at("/home/player")).unwrap();
    assert_eq!(
        rows_json(&mounts::rows(&g)),
        json!([
            {"origin": "target", "path": "/srv/games/example", "writable": false},
            {"origin": "lock", "path": "/srv/data/locks", "writable": true},
        ])
    );

    // A host user named like the session's: the default data folder lies
    // below /home/player, so the lock folder and every shared prefix
    // folder are hidden. A game that would run without its prefix or its
    // lock is left out; one without either is kept.
    let player = Roots {
        games_dir: PathBuf::from("/home/player/.local/share/podstage/games"),
        locks_dir: PathBuf::from("/home/player/.local/share/podstage/locks"),
        ..at("/home/player")
    };
    let ex = "/srv/games/example/Game.exe";
    let shared = proton("example-game", "Example Game", ex, PrefixMode::Shared);
    let takeover = RawGame {
        prefix_path: "/srv/desktop/compatdata/4242".to_owned(),
        ..proton("sample-quest", "Sample Quest", ex, PrefixMode::Desktop)
    };
    let parallel = proton("demo-racer-2", "Demo Racer 2", ex, PrefixMode::Parallel);
    let plain = native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh");
    let games: Vec<Game> = [&shared, &takeover, &parallel, &plain]
        .into_iter()
        .map(|raw| Game::parse(raw, &player).unwrap())
        .collect();
    assert_eq!(
        mounts::hidden(&games[0]),
        [
            PathBuf::from("/home/player/.local/share/podstage/games/example-game"),
            PathBuf::from("/home/player/.local/share/podstage/locks"),
        ]
    );
    assert_eq!(
        mounts::hidden(&games[1]),
        [PathBuf::from("/home/player/.local/share/podstage/locks")]
    );
    let mut f = facts();
    f.games.insert(
        id("sample-quest"),
        GameFacts {
            prefix: Some(PathBuf::from("/srv/desktop/compatdata/4242")),
            ..GameFacts::default()
        },
    );
    let out = model::left_out(&sandbox("stream-a", 47989), &games, &f);
    assert_eq!(
        out,
        [
            (id("example-game"), vec![Reason::HidesSystem]),
            (id("sample-quest"), vec![Reason::HidesSystem]),
        ]
    );
}

#[test]
fn test_system_paths_refused_as_mounts() {
    covers!("R-GAM-13", "R-GAM-15", "F-GAM-05");
    let game = |mount: &str| {
        let mut g = native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh");
        g.mounts = vec![mount.to_owned()];
        g
    };
    // Trees: the folder and everything below it.
    for tree in [
        "/usr",
        "/etc",
        "/bin",
        "/sbin",
        "/lib",
        "/lib32",
        "/lib64",
        "/proc",
        "/sys",
        "/dev",
        "/run",
        "/var/run",
        "/var/lock",
        "/boot",
        "/home/player",
    ] {
        for path in [
            tree.to_owned(),
            format!("{tree}/x"),
            format!("{tree}/x/y:rw"),
            format!("{tree}/"),
        ] {
            assert_eq!(refused(&game(&path)), ["mounts[0]"], "{path}");
        }
        // A sibling that only starts alike is no system path.
        Game::parse(&game(&format!("{tree}x/games")), &roots()).unwrap();
    }
    // Roots that also hold user data: the folder itself only.
    for root in [
        "/", "/home", "/var", "/opt", "/mnt", "/media", "/srv", "/tmp",
    ] {
        assert_eq!(refused(&game(root)), ["mounts[0]"], "{root}");
        assert_eq!(
            refused(&game(&format!("{root}:rw"))),
            ["mounts[0]"],
            "{root}"
        );
        let below = format!("{}/games", root.trim_end_matches('/'));
        Game::parse(&game(&below), &roots()).unwrap_or_else(|e| panic!("{below}: {e}"));
    }
    // Lexically: `..` cannot climb into a system tree, the session HOME is
    // one, a relative path or an empty one is no mount.
    for bad in [
        "/srv/../usr/share",
        "${SANDBOX_HOME}/Games",
        "games/relative",
        "",
        ":rw",
        " /srv/x",
    ] {
        assert_eq!(refused(&game(bad)), ["mounts[0]"], "{bad:?}");
    }
    // The error names the key, never the path.
    let e = Game::parse(&game("/usr/share/example-secret"), &roots()).unwrap_err();
    assert!(!e.to_string().contains("example-secret"), "{e}");
    assert!(
        !Value::Object(e.extra.clone())
            .to_string()
            .contains("example-secret")
    );
    // Home forms are host folders, expanded to the resolved home.
    let g = Game::parse(&game("~/Games/shared:rw"), &roots()).unwrap();
    assert_eq!(
        (g.mounts[0].path.as_path(), g.mounts[0].writable),
        (Path::new("/srv/real/user1/Games/shared"), true)
    );
    let g = Game::parse(&game("${HOST_HOME}/Games/shared/"), &roots()).unwrap();
    assert_eq!(g.mounts[0].path, Path::new("/srv/real/user1/Games/shared"));

    // Derived folders inside the session's system (target, workdir, tool
    // folder) are skipped, not refused: read-only, so never hidden, and
    // the game is kept.
    let mut workdir = native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh");
    workdir.workdir = "${SANDBOX_HOME}/racer".to_owned();
    let tool = RawGame {
        compat_tool: "/usr/share/steam/compatibilitytools.d/GE-Proton9-20".to_owned(),
        ..proton(
            "example-game",
            "Example Game",
            "/srv/games/example/Game.exe",
            PrefixMode::Parallel,
        )
    };
    let usr = native("sample-quest", "Sample Quest", "/usr/bin/true");
    let kept: Vec<Game> = [&usr, &workdir, &tool]
        .into_iter()
        .map(|raw| Game::parse(raw, &roots()).unwrap())
        .collect();
    let target = |dir: &str| json!([{"origin": "target", "path": dir, "writable": false}]);
    let rows: Vec<Value> = kept.iter().map(|g| rows_json(&mounts::rows(g))).collect();
    let want = [
        json!([]),
        target("/srv/games/racer"),
        target("/srv/games/example"),
    ];
    assert_eq!(rows, want);
    assert!(kept.iter().all(|g| mounts::hidden(g).is_empty()));
    assert_eq!(
        model::left_out(&sandbox("stream-a", 47989), &kept, &facts()),
        []
    );
    // A relative workdir fails silently in the session: refused.
    workdir.workdir = "racer".to_owned();
    assert_eq!(refused(&workdir), ["workdir"]);

    // The desktop prefix: absolute, no `:`, no system path (R-GAM-15).
    let desktop = |path: &str| RawGame {
        prefix_path: path.to_owned(),
        ..proton(
            "example-game",
            "Example Game",
            "/srv/games/example/Game.exe",
            PrefixMode::Desktop,
        )
    };
    for bad in [
        "compatdata/4242",
        "/srv/compat:data/4242",
        "/usr/share/compatdata",
        "/var",
        "${SANDBOX_HOME}/pfx",
        "/srv/../etc/x",
        "/var/run/compatdata",
        "/var/lock/../lock/x",
    ] {
        assert_eq!(refused(&desktop(bad)), ["prefix_path"], "{bad}");
    }
    Game::parse(&desktop("/var/compatdata/4242"), &roots()).unwrap();

    // Merge: `:rw` wins, a folder inside a writable one goes, a writable
    // folder inside a read-only one stays; pv lists skip paths with `:`.
    let merged = mounts::merge(vec![
        extra("/srv/games/a"),
        extra("/srv/games/a/saves:rw"),
        extra("/srv/games/b:rw"),
        extra("/srv/games/b/c"),
        extra("/srv/games/b"),
        extra("/srv/games/x:y"),
    ]);
    let pv = mounts::pv_lists(&merged, None);
    assert_eq!(
        paths_json(&pv.rw),
        json!(["/srv/games/a/saves", "/srv/games/b"])
    );
    assert_eq!(paths_json(&pv.ro), json!(["/srv/games/a"]));

    // At the start a missing folder is left out with its game, an existing
    // one mounted; nothing fails.
    let dir = tempfile::tempdir().unwrap();
    let games = dir.path().join("games");
    fs::create_dir_all(games.join("quest")).unwrap();
    let mut quest = native(
        "sample-quest",
        "Sample Quest",
        &format!("{}/quest/run.sh", games.display()),
    );
    quest.mounts = vec![format!("{}/gone:rw", games.display())];
    let quest = Game::parse(&quest, &roots()).unwrap();
    let racer = Game::parse(
        &native(
            "demo-racer",
            "Demo Racer",
            &format!("{}/racer/run.sh", games.display()),
        ),
        &roots(),
    )
    .unwrap();
    let (rows, missing) = mounts::for_session(&[quest, racer]);
    assert_eq!(
        rows.iter().map(|r| r.path.clone()).collect::<Vec<_>>(),
        [games.join("quest")]
    );
    let missing: Vec<(&str, PathBuf, Cause)> = missing
        .iter()
        .map(|m| (m.game.as_str(), m.path.clone(), m.cause.clone()))
        .collect();
    assert_eq!(
        missing,
        [
            ("sample-quest", games.join("gone"), Cause::Absent),
            ("demo-racer", games.join("racer"), Cause::Absent)
        ]
    );
}

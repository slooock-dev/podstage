use super::*;

// ------------------------------------------------- entry rules, registry

#[test]
fn test_registry_and_entry_rules() {
    covers!("F-SRC-01");
    let reg = sources::registry();
    assert_eq!(
        reg.iter().map(|s| s.name).collect::<Vec<_>>(),
        ["desktop-steam", "heroic", "lutris", "scan"]
    );
    assert!(reg.iter().find(|s| s.name == "scan").unwrap().reads_dirs);
    assert!(!reg.iter().find(|s| s.name == "heroic").unwrap().reads_dirs);
    assert!(
        !reg.iter()
            .find(|s| s.name == "desktop-steam")
            .unwrap()
            .reads_dirs
    );

    // A row offered as startable is one the entry rules accept: a name
    // with a control character is blocked, not offered.
    let w = World::new();
    let root = home(&w).join(".config/heroic");
    let exe = home(&w).join("games/run.sh");
    script(&exe);
    write(
        &root.join("sideload_apps/library.json"),
        &json!({"games": [
            {"app_name": "ok", "title": "Demo Racer",
             "install": {"executable": exe, "platform": "linux"}},
            {"app_name": "bad", "title": "Bad\u{7}Name",
             "install": {"executable": exe, "platform": "linux"}},
        ]})
        .to_string(),
    );
    let rows = sources::rows(&w.ctx(), "heroic").unwrap();
    assert_eq!(by_name(&rows, "Demo Racer").blocked, "");
    let bad = rows.iter().find(|r| r.name.contains("Bad")).unwrap();
    assert!(
        bad.blocked.starts_with("not a valid game entry: name"),
        "{}",
        bad.blocked
    );
    assert!(!bad.default_pick);
    // The startable row parses as a game through the model's own rules.
    let ok = by_name(&rows, "Demo Racer");
    let mut raw: RawGame = game_support::native("demo-racer", &ok.name, &ok.entry.target);
    raw.workdir = ok.entry.workdir.clone().unwrap_or_default();
    assert_eq!(raw.kind, GameKind::Native);
    assert_eq!(raw.prefix_mode, PrefixMode::None);
    let roots = Roots::resolve(&w.paths());
    Game::parse(&raw, &roots).unwrap();
}

// ------------------------------------------------- Proton without Steam

pub(crate) fn game(kind: GameKind, tool: &str, env: &[(&str, &str)]) -> Game {
    let mode = if kind == GameKind::Native {
        PrefixMode::None
    } else {
        PrefixMode::Parallel
    };
    let mut raw = game_support::raw(
        "example-game",
        "Example Game",
        kind,
        "/home/player/g/e.exe",
        mode,
    );
    raw.compat_tool = tool.to_owned();
    raw.env = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let roots = Roots {
        home: Some(PathBuf::from("/home/player")),
        host_home: Some(PathBuf::from("/home/player")),
        games_dir: PathBuf::from("/data/games"),
        locks_dir: PathBuf::from("/data/locks"),
    };
    Game::parse(&raw, &roots).unwrap()
}

#[test]
fn test_proton_resolution_without_steam() {
    covers!("F-SRC-06");
    let w = World::new();
    let host = w
        .host_steam()
        .compat_tool("GE-Proton9-20")
        .proton_experimental();
    let sb = w.sandbox("stream-a");
    let ctx = w.ctx();
    let sbhome = sb.home().to_path_buf();
    let session = "/home/player/.local/share/Steam";
    let r = |g: &Game| sources::resolve(&ctx, g, &sbhome).unwrap();

    // A native game has no Proton.
    let n = r(&game(GameKind::Native, "", &[]));
    assert_eq!(
        (n.path.as_str(), n.name.as_str(), n.problem.as_str()),
        ("", "Linux", "")
    );

    // umu PROTONPATH: an absolute folder is the tool, a keyword is umu-run's to resolve.
    let p = r(&game(
        GameKind::Umu,
        "GE-Proton9-20",
        &[("PROTONPATH", "/opt/tools/GE-Proton9-20/")],
    ));
    assert_eq!(
        (p.path.as_str(), p.name.as_str(), p.problem.as_str()),
        ("/opt/tools/GE-Proton9-20/", "GE-Proton9-20", "")
    );
    let p = r(&game(GameKind::Umu, "", &[("PROTONPATH", "GE-Proton")]));
    assert_eq!(
        (p.path.as_str(), p.name.as_str(), p.problem.as_str()),
        ("", "GE-Proton", "")
    );
    // Steam never reads PROTONPATH: a proton entry ignores it.
    let p = r(&game(
        GameKind::Proton,
        "GE-Proton9-20",
        &[("PROTONPATH", "/opt/x")],
    ));
    assert_eq!(p.name, "GE-Proton9-20");

    // An absolute compat_tool: the folder, or the reason it is not there.
    let tool_dir = w.root().join("opt/GE-Proton9-20");
    fs::create_dir_all(&tool_dir).unwrap();
    let p = r(&game(GameKind::Umu, tool_dir.to_str().unwrap(), &[]));
    assert_eq!(
        (p.path.as_str(), p.problem.as_str()),
        (tool_dir.to_str().unwrap(), "")
    );
    let p = r(&game(GameKind::Umu, "/opt/missing/GE-Proton1-1", &[]));
    assert_eq!(
        p.problem,
        "Proton GE-Proton1-1 is not installed on the host"
    );

    // A custom tool of the host's compatibilitytools.d, at the session's path.
    let p = r(&game(GameKind::Proton, "GE-Proton9-20", &[]));
    assert_eq!(
        p.path,
        format!("{session}/compatibilitytools.d/GE-Proton9-20")
    );
    assert_eq!(p.problem, "");
    let p = r(&game(GameKind::Proton, "GE-Proton1-1", &[]));
    assert_eq!(
        p.problem,
        "Proton GE-Proton1-1 is not installed on the host"
    );

    // An official tool: the host library folder, at its own path.
    let p = r(&game(GameKind::Umu, "proton_experimental", &[]));
    assert_eq!(
        p.path,
        host.steam()
            .join("steamapps/common/Proton - Experimental")
            .to_str()
            .unwrap()
    );
    assert_eq!(p.problem, "");
    // Not installed: a umu game has a problem, a proton game is left to Steam.
    let p = r(&game(GameKind::Umu, "proton_9", &[]));
    assert_eq!(p.problem, "Proton proton_9 is not installed on the host");
    assert_eq!(
        p.path,
        format!("{session}/steamapps/common/Proton 9.0 (Beta)")
    );
    let p = r(&game(GameKind::Proton, "proton_9", &[]));
    assert_eq!(
        (p.path.as_str(), p.problem.as_str()),
        (
            format!("{session}/steamapps/common/Proton 9.0 (Beta)").as_str(),
            ""
        )
    );

    // No tool: umu-run's own for umu; the sandbox's default for a proton entry.
    let p = r(&game(GameKind::Umu, "", &[]));
    assert_eq!((p.path.as_str(), p.name.as_str()), ("", "UMU-Proton"));
    let p = r(&game(GameKind::Proton, "", &[]));
    assert_eq!(
        p.name, "proton_experimental",
        "no mapping anywhere: the pin's default"
    );
    assert_eq!(sources::default_pin(&ctx).unwrap(), "proton_experimental");
    fs::remove_dir_all(&sbhome).ok();
    let w2 = World::new();
    let _host2 = w2
        .host_steam()
        .compat_tool("GE-Proton9-20")
        .proton_experimental()
        .compat_mapping(0, "GE-Proton9-20");
    let sb2 = w2
        .sandbox("stream-b")
        .compat_mapping(0, "proton_experimental");
    let ctx2 = w2.ctx();
    // The sandbox's own mapping decides, the host's default is the pin.
    assert_eq!(
        sources::default_tool(&ctx2, sb2.home()).unwrap(),
        "proton_experimental"
    );
    assert_eq!(sources::default_pin(&ctx2).unwrap(), "GE-Proton9-20");
    let p = sources::resolve(&ctx2, &game(GameKind::Proton, "", &[]), sb2.home()).unwrap();
    assert_eq!(p.name, "proton_experimental");
    // A sandbox without a mapping follows the host's default.
    let sb3 = w2.sandbox("stream-c");
    assert_eq!(
        sources::default_tool(&ctx2, sb3.home()).unwrap(),
        "GE-Proton9-20"
    );

    // The sandbox's own copy of an official tool wins over the host's.
    let sb4 = w2.sandbox("stream-d").app(1493710, "Proton - Experimental");
    let p = sources::resolve(
        &ctx2,
        &game(GameKind::Umu, "proton_experimental", &[]),
        sb4.home(),
    )
    .unwrap();
    assert_eq!(
        p.path,
        format!("{session}/steamapps/common/Proton - Experimental")
    );

    // Only folders were read: no program ran (an undeclared call fails the world).
    assert!(w.run().calls().is_empty());
    assert!(w2.run().calls().is_empty());
}

#[test]
fn test_proton_errors_name_roles_not_paths() {
    covers!("F-SRC-06");
    let w = World::new();
    let ctx = w.ctx();
    let tools = home(&w).join(".local/share/Steam/compatibilitytools.d");
    fs::create_dir_all(&tools).unwrap();
    let host = home(&w).join(".local/share/Steam");
    let sandbox = home(&w).join("sandbox-home");
    fs::create_dir_all(&sandbox).unwrap();
    let g = game(GameKind::Umu, "GE-Proton9-20", &[]);
    let closed = Chmod::set(&tools, 0);
    let e = sources::resolve(&ctx, &g, &sandbox).unwrap_err();
    drop(closed);
    assert_eq!(e.code, Code::NoAnswer);
    assert!(e.detail.contains("tools folder"), "{}", e.detail);
    no_host_path(&ctx, &e);
    assert!(!e.detail.contains(host.to_str().unwrap()));
    let named = game(GameKind::Umu, "/home/player/missing", &[]);
    assert!(sources::resolve(&ctx, &named, &sandbox).is_ok());
}

#[test]
fn test_every_unblocked_row_passes_the_entry_rules() {
    covers!("F-SRC-01", "F-SRC-03", "F-SRC-05");
    let mut all = Vec::new();
    let w = World::new();
    heroic_tree(&w);
    lutris_tree(&w);
    scan_config(&w, "");
    write(&home(&w).join("Games/Example Game/a.exe"), "MZ");
    script(&home(&w).join("Games/Demo Racer/run.sh"));
    write(&home(&w).join("Games/Sample Quest/setup.exe"), "MZ");
    let ctx = w.ctx();
    for source in ["heroic", "lutris", "scan"] {
        all.extend(sources::rows(&ctx, source).unwrap());
    }
    assert!(all.len() > 6);
    let mut checked = 0;
    for row in all.iter().filter(|r| r.blocked.is_empty()) {
        let mode = match row.prefix {
            Some(ApiMode::Desktop) => PrefixMode::Desktop,
            Some(ApiMode::Shared) => PrefixMode::Shared,
            _ => PrefixMode::None,
        };
        if mode == PrefixMode::Desktop {
            assert!(row.entry.prefix_path.is_some(), "{}", row.name);
        } else {
            assert!(row.entry.prefix_path.is_none(), "{}", row.name);
        }
        let raw = RawGame {
            prefix_base: Default::default(),
            id: podstage_proto::GameId::parse("example").unwrap(),
            name: row.entry.name.clone(),
            kind: match row.entry.kind {
                Some(podstage_proto::api::GameKind::Native) => GameKind::Native,
                Some(podstage_proto::api::GameKind::Umu) => GameKind::Umu,
                _ => GameKind::Proton,
            },
            target: row.entry.target.clone(),
            args: row.entry.args.clone().unwrap_or_default(),
            workdir: row.entry.workdir.clone().unwrap_or_default(),
            env: row.entry.env.clone().unwrap_or_default(),
            compat_tool: row.entry.compat_tool.clone().unwrap_or_default(),
            prefix_mode: mode,
            prefix_path: row.entry.prefix_path.clone().unwrap_or_default(),
            mounts: row.entry.mounts.clone().unwrap_or_default(),
            art: Default::default(),
            host_lock: String::new(),
            saves: Vec::new(),
            own_files: Vec::new(),
            desktop_appid: 0,
            source: String::new(),
            source_ref: String::new(),
            proton_drift_ok: false,
            save_sync: true,
        };
        assert!(
            raw.problems().is_empty(),
            "{}: {:?}",
            row.name,
            raw.problems()
        );
        checked += 1;
    }
    assert!(checked >= 4, "{checked}");
}

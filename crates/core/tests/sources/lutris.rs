use super::*;

// ---------------------------------------------------------------- Lutris

pub(crate) struct LutrisGame<'a> {
    pub(crate) id: i64,
    pub(crate) name: &'a str,
    pub(crate) slug: &'a str,
    pub(crate) runner: &'a str,
    pub(crate) directory: &'a str,
    pub(crate) installed: i64,
    pub(crate) configpath: &'a str,
}

pub(crate) fn lutris_db(path: &Path, games: &[LutrisGame], wal: bool) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let con = Connection::open(path).unwrap();
    if wal {
        con.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
            .unwrap();
    }
    con.execute_batch(
        "CREATE TABLE games (id INTEGER PRIMARY KEY, name TEXT, slug TEXT, runner TEXT, \
         directory TEXT, installed INTEGER, configpath TEXT);",
    )
    .unwrap();
    for g in games {
        con.execute(
            "INSERT INTO games VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                g.id,
                g.name,
                g.slug,
                g.runner,
                g.directory,
                g.installed,
                g.configpath
            ],
        )
        .unwrap();
    }
    drop(con);
}

/// A Lutris install: a Linux game, two Wine games (a GE-Proton one and a
/// Wine build one), an uninstalled game, an unsupported runner and a game
/// with a game file the YAML reader does not read.
pub(crate) fn lutris_tree(w: &World) -> PathBuf {
    let home = home(w);
    let data = home.join(".local/share/lutris");
    let conf = home.join(".config/lutris");
    let games = home.join("games");
    let steam_tools = home.join(".local/share/Steam/compatibilitytools.d");
    script(&steam_tools.join("GE-Proton9-20/proton"));
    script(&steam_tools.join("GE-Proton10-1/proton"));
    let linux = games.join("Demo Racer");
    script(&linux.join("run.sh"));
    let wine = games.join("Example Game");
    write(wine.join("Game.exe"), "x");
    let prefix = games.join("prefix-a");
    fs::create_dir_all(prefix.join("drive_c")).unwrap();
    write(prefix.join("user.reg"), "WINE REGISTRY");
    let quest = games.join("Sample Quest");
    write(quest.join("Quest.EXE"), "x");
    // The Wine game of a prefix found above the exe.
    let own = games.join("Own Prefix");
    write(own.join("bin/go.exe"), "x");
    fs::create_dir_all(own.join("pfx/drive_c")).unwrap();
    write(own.join("pfx/user.reg"), "x");
    lutris_db(
        &data.join("pga.db"),
        &[
            LutrisGame {
                id: 1,
                name: "Demo Racer",
                slug: "demo-racer",
                runner: "linux",
                directory: linux.to_str().unwrap(),
                installed: 1,
                configpath: "demo-racer-1",
            },
            LutrisGame {
                id: 2,
                name: "Example Game",
                slug: "example-game",
                runner: "wine",
                directory: wine.to_str().unwrap(),
                installed: 1,
                configpath: "example-game-2",
            },
            LutrisGame {
                id: 3,
                name: "Sample Quest",
                slug: "sample-quest",
                runner: "wine",
                directory: quest.to_str().unwrap(),
                installed: 1,
                configpath: "sample-quest-3",
            },
            LutrisGame {
                id: 4,
                name: "Gone Game",
                slug: "gone",
                runner: "linux",
                directory: "",
                installed: 0,
                configpath: "gone-4",
            },
            LutrisGame {
                id: 5,
                name: "Odd Runner",
                slug: "odd",
                runner: "dosbox",
                directory: "",
                installed: 1,
                configpath: "odd-5",
            },
            LutrisGame {
                id: 6,
                name: "Broken File",
                slug: "broken",
                runner: "linux",
                directory: "",
                installed: 1,
                configpath: "broken-6",
            },
            LutrisGame {
                id: 7,
                name: "Own Prefix",
                slug: "own",
                runner: "wine",
                directory: own.to_str().unwrap(),
                installed: 1,
                configpath: "own-7",
            },
        ],
        false,
    );
    let g = |name: &str, body: &str| write(conf.join("games").join(format!("{name}.yml")), body);
    g(
        "demo-racer-1",
        "game:\n  exe: run.sh\n  args: --fast\nsystem:\n  env:\n    DEMO_FLAG: '1'\n    WINEPREFIX: /elsewhere\n",
    );
    g(
        "example-game-2",
        &format!(
            "game:\n  exe: game.exe\n  prefix: {}\nwine:\n  version: ge-proton\n",
            prefix.display()
        ),
    );
    g(
        "sample-quest-3",
        &format!(
            "game:\n  exe: quest.exe\n  prefix: {}\nwine:\n  version: lutris-9.0-x86_64\n",
            prefix.display()
        ),
    );
    g("broken-6", "game:\n  exe: run.sh\n  args:\n    - one\n");
    g(
        "own-7",
        "game:\n  exe: bin/go.exe\nwine:\n  version: GE-Proton9-20\n",
    );
    write(data.join("coverart/demo-racer.jpg"), "jpg");
    data
}

#[test]
fn test_lutris_rows() {
    covers!("F-SRC-01", "F-SRC-03");
    let w = World::new();
    lutris_tree(&w);
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "lutris").unwrap();
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Broken File",
            "Demo Racer",
            "Example Game",
            "Odd Runner",
            "Own Prefix",
            "Sample Quest"
        ],
        "an uninstalled game is not listed"
    );

    let linux = by_name(&rows, "Demo Racer");
    assert_eq!(linux.blocked, "", "{linux:?}");
    assert_eq!(linux.r#ref.key.as_deref(), Some("lutris:1"));
    assert_eq!(linux.kind, podstage_proto::api::GameKind::Native);
    assert!(linux.entry.target.ends_with("/games/Demo Racer/run.sh"));
    assert_eq!(linux.entry.args.as_deref(), Some("--fast"));
    assert_eq!(
        linux.entry.env.as_ref().unwrap().keys().collect::<Vec<_>>(),
        ["DEMO_FLAG"]
    );
    assert!(linux.entry.art.as_ref().unwrap()["grid"].ends_with("coverart/demo-racer.jpg"));

    // ge-proton: the newest GE-Proton folder by version, not by name.
    let ge = by_name(&rows, "Example Game");
    assert_eq!(ge.blocked, "", "{ge:?}");
    assert_eq!(ge.runs_with, "GE-Proton10-1");
    assert!(
        ge.entry
            .compat_tool
            .as_deref()
            .unwrap()
            .ends_with("/GE-Proton10-1")
    );
    assert_eq!(ge.prefix_choices, [ApiMode::Desktop, ApiMode::Shared]);
    assert_eq!(ge.prefix, Some(ApiMode::Desktop));

    // A Wine build runs the prefix: a copy only.
    let wine = by_name(&rows, "Sample Quest");
    assert_eq!(wine.blocked, "");
    assert_eq!(wine.runs_with, "UMU-Proton");
    assert_eq!(wine.prefix_choices, [ApiMode::Shared]);
    assert_eq!(wine.entry.compat_tool, None);
    // The exe's case is matched as Lutris matches it.
    assert!(
        wine.entry.target.ends_with("/Sample Quest/Quest.EXE"),
        "{}",
        wine.entry.target
    );

    // The prefix above the exe, a named tool folder.
    let own = by_name(&rows, "Own Prefix");
    assert_eq!(own.blocked, "", "{own:?}");
    assert!(
        own.entry
            .prefix_path
            .as_deref()
            .unwrap()
            .ends_with("/Own Prefix/pfx")
    );
    assert_eq!(own.runs_with, "GE-Proton9-20");

    assert_eq!(
        by_name(&rows, "Odd Runner").blocked,
        "runner dosbox not supported"
    );
    // A game file in a form the YAML reader does not read blocks its row only.
    assert_eq!(by_name(&rows, "Broken File").blocked, "config not readable");
}

#[test]
fn test_lutris_missing_and_unreadable_game_configs_are_told_apart() {
    covers!("F-SRC-03");
    let w = World::new();
    let data = lutris_tree(&w);
    let conf = home(&w).join(".config/lutris/games/demo-racer-1.yml");
    let ctx = w.ctx();
    let blocked = || {
        let rows = sources::rows(&ctx, "lutris").unwrap();
        by_name(&rows, "Demo Racer").blocked.clone()
    };
    fs::remove_file(&conf).unwrap();
    assert_eq!(blocked(), "game config missing");
    fs::create_dir_all(&conf).unwrap();
    assert_eq!(blocked(), "config not readable");
    let named = |configpath: &str| {
        Connection::open(data.join("pga.db"))
            .unwrap()
            .execute(
                "UPDATE games SET configpath = ?1 WHERE id = 1",
                [configpath],
            )
            .unwrap();
        blocked()
    };
    assert_eq!(named(""), "game config missing", "no name");
    // A readable file outside `games/` is not followed to.
    write(
        home(&w).join(".config/lutris/outside.yml"),
        "game:\n  exe: run.sh\n",
    );
    assert_eq!(named("../outside"), "config not readable");
}

#[test]
fn test_lutris_yaml_forms() {
    covers!("F-SRC-03");
    let w = World::new();
    lutris_tree(&w);
    let conf = home(&w).join(".config/lutris/games");
    let ctx = w.ctx();
    let cases = [
        // (file body, row is readable)
        (
            "game:\n  exe: \"run.sh\"   # comment\n  args: 'it''s'\n",
            true,
        ),
        ("game:\n  exe: run.sh\n  args: >\n    folded\n", false),
        ("game:\n  exe: run.sh\n  args: [a, b]\n", false),
        ("game:\n  exe: &anchor run.sh\n", false),
        ("game:\n  exe: run.sh\n  args: *anchor\n", false),
        ("game:\n  exe: !!str run.sh\n", false),
        ("game:\n\texe: run.sh\n", false),
        ("---\ngame:\n  exe: run.sh\n", false),
        (
            "a:\n  b:\n    c:\n      d: deep\ngame:\n  exe: run.sh\n",
            false,
        ),
        ("game:\n  exe: run.sh\n  args: a: b\n", false),
        ("game:\n  exe: run.sh\n  args: 'unclosed\n", false),
        (
            "game:\n  exe: run.sh\n  empty: {}\n  nothing: ~\n  none:\n",
            true,
        ),
    ];
    for (body, readable) in cases {
        write(conf.join("demo-racer-1.yml"), body);
        let rows = sources::rows(&ctx, "lutris").unwrap();
        let row = by_name(&rows, "Demo Racer");
        if readable {
            assert_eq!(row.blocked, "", "{body:?}");
            assert!(row.entry.target.ends_with("/Demo Racer/run.sh"), "{body:?}");
        } else {
            assert_eq!(row.blocked, "config not readable", "{body:?}");
        }
    }
}

#[test]
fn test_lutris_database_changes_during_the_read() {
    covers!("F-SRC-03", "F-SRC-01");
    let w = World::new();
    let data = lutris_tree(&w);
    let ctx = w.ctx();
    let db = data.join("pga.db");
    assert!(sources::rows(&ctx, "lutris").is_ok());

    // A pending write that appears after the last row.
    let wal = data.join("pga.db-wal");
    let path = wal.clone();
    sources::failpoint::after_read(move || write(&path, "frames"));
    let e = err_of(&ctx, "lutris");
    assert_eq!(e.code, Code::SourceUnreadable);
    assert!(
        e.detail.contains("changed while it was read"),
        "{}",
        e.detail
    );
    fs::remove_file(&wal).unwrap();
    assert!(sources::rows(&ctx, "lutris").is_ok(), "the hook ran once");

    // A commit after the last row changes the file's identity.
    let path = db.clone();
    sources::failpoint::after_read(move || {
        let con = Connection::open(&path).unwrap();
        con.execute("UPDATE games SET name = 'Renamed' WHERE id = 1", [])
            .unwrap();
    });
    let e = err_of(&ctx, "lutris");
    assert!(
        e.detail.contains("changed while it was read"),
        "{}",
        e.detail
    );
    assert!(sources::rows(&ctx, "lutris").is_ok());
}

#[test]
fn test_lutris_database_behind_a_link() {
    covers!("F-SRC-03");
    let w = World::new();
    let data = lutris_tree(&w);
    let ctx = w.ctx();
    let real = home(&w).join("elsewhere/pga.db");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    fs::rename(data.join("pga.db"), &real).unwrap();
    symlink(&real, data.join("pga.db")).unwrap();
    assert!(sources::rows(&ctx, "lutris").is_ok());
    // The side files lie beside the link target, not beside the link.
    write(home(&w).join("elsewhere/pga.db-wal"), "frames");
    assert!(err_of(&ctx, "lutris").detail.contains("pending writes"));
    fs::remove_file(home(&w).join("elsewhere/pga.db-wal")).unwrap();
    write(home(&w).join("elsewhere/pga.db-journal"), "hot");
    assert!(err_of(&ctx, "lutris").detail.contains("pending writes"));
}

#[test]
fn test_lutris_games_must_be_a_table() {
    covers!("F-SRC-03");
    let w = World::new();
    let data = lutris_tree(&w);
    let ctx = w.ctx();
    let db = data.join("pga.db");
    fs::remove_file(&db).unwrap();
    let con = Connection::open(&db).unwrap();
    con.execute_batch(
        "CREATE TABLE other (id INTEGER, name TEXT, slug TEXT, runner TEXT, directory TEXT, \
         installed INTEGER, configpath TEXT); CREATE VIEW games AS SELECT * FROM other;",
    )
    .unwrap();
    drop(con);
    let e = err_of(&ctx, "lutris");
    assert_eq!(e.code, Code::SourceUnreadable);
    assert!(e.detail.contains("not a table"), "{}", e.detail);
}

#[test]
fn test_lutris_runner_file_unreadable_blocks() {
    covers!("F-SRC-03", "F-SRC-06");
    let w = World::new();
    lutris_tree(&w);
    let ctx = w.ctx();
    let runner = home(&w).join(".config/lutris/runners/wine.yml");
    // The game names no version: the runner's file decides.
    let conf = home(&w).join(".config/lutris/games/example-game-2.yml");
    let prefix = home(&w).join("games/prefix-a");
    write(
        &conf,
        format!("game:\n  exe: game.exe\n  prefix: {}\n", prefix.display()),
    );
    let blocked = |ctx: &Ctx| {
        let rows = sources::rows(ctx, "lutris").unwrap();
        by_name(&rows, "Example Game").blocked.clone()
    };
    assert_eq!(blocked(&ctx), "", "no runner file: the default");
    write(&runner, "wine:\n  version: [a, b]\n");
    assert_eq!(blocked(&ctx), "config not readable", "a refused form");
    fs::remove_file(&runner).unwrap();
    fs::create_dir_all(&runner).unwrap();
    assert_eq!(blocked(&ctx), "config not readable", "not a file");
    fs::remove_dir(&runner).unwrap();
    File::create(&runner).unwrap().set_len(2 << 20).unwrap();
    assert_eq!(blocked(&ctx), "config not readable", "over the bound");
}

#[test]
fn test_yaml_multiline_scalars_and_repeated_keys() {
    covers!("F-SRC-03");
    let w = World::new();
    lutris_tree(&w);
    let conf = home(&w).join(".config/lutris/games/demo-racer-1.yml");
    let ctx = w.ctx();
    let target = |body: &str| {
        write(&conf, body);
        let rows = sources::rows(&ctx, "lutris").unwrap();
        let row = by_name(&rows, "Demo Racer");
        (
            row.blocked.clone(),
            row.entry.args.clone().unwrap_or_default(),
        )
    };
    // A plain scalar continues over deeper-indented lines, folded with a space.
    assert_eq!(
        target("game:\n  exe: run.sh\n  args: one\n    two\n    three\n"),
        (String::new(), "one two three".to_owned())
    );
    // A double quoted scalar folds its lines and reads its escapes.
    assert_eq!(
        target("game:\n  exe: run.sh\n  args: \"one\n    two\\x21\"\n"),
        (String::new(), "one two!".to_owned())
    );
    // A key twice: the last one wins.
    assert_eq!(
        target("game:\n  exe: run.sh\n  args: first\n  args: second\n"),
        (String::new(), "second".to_owned())
    );
}

#[test]
fn test_lutris_query_past_its_step_bound_is_unreadable() {
    covers!("F-SRC-03", "F-SRC-01");
    let w = World::new();
    lutris_tree(&w);
    let ctx = w.ctx();
    // The product's bound is not reached by the fixture; the build for
    // tests lowers it to one call of the handler per VM instruction.
    sources::failpoint::step_bound(1, 2);
    let e = err_of(&ctx, "lutris");
    assert_eq!(e.code, Code::SourceUnreadable, "never a short list");
    assert!(e.detail.contains("step bound"), "{}", e.detail);
    assert_eq!(
        sources::rows(&ctx, "lutris").unwrap().len(),
        6,
        "the bound applied to one read only"
    );
}

#[test]
fn test_find_gives_the_desktop_prefix_the_row_does_not_carry() {
    covers!("F-SRC-01", "F-SRC-03");
    let w = World::new();
    lutris_tree(&w);
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "lutris").unwrap();
    let wine = by_name(&rows, "Sample Quest");
    assert_eq!(wine.prefix_choices, [ApiMode::Shared]);
    assert_eq!(wine.entry.prefix_path, None, "the row names no prefix");

    let found = sources::find(&ctx, "lutris", &wine.r#ref).unwrap().unwrap();
    assert_eq!(&found.row, wine);
    let path = found.desktop_prefix.expect("the candidate's prefix");
    assert!(path.ends_with("/games/prefix-a"), "{path}");

    // The row's entry passes the entry rules as shared.
    let raw = RawGame {
        prefix_base: Default::default(),
        id: podstage_proto::GameId::parse("example").unwrap(),
        name: wine.entry.name.clone(),
        kind: GameKind::Umu,
        target: wine.entry.target.clone(),
        args: String::new(),
        workdir: wine.entry.workdir.clone().unwrap_or_default(),
        env: wine.entry.env.clone().unwrap_or_default(),
        compat_tool: wine.entry.compat_tool.clone().unwrap_or_default(),
        prefix_mode: PrefixMode::Shared,
        prefix_path: String::new(),
        mounts: wine.entry.mounts.clone().unwrap_or_default(),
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
    assert!(raw.problems().is_empty(), "{:?}", raw.problems());

    // A row with no prefix of the desktop has none to give.
    let linux = by_name(&rows, "Demo Racer");
    let found = sources::find(&ctx, "lutris", &linux.r#ref)
        .unwrap()
        .unwrap();
    assert_eq!(found.desktop_prefix, None);
}

#[test]
fn test_lutris_unreadable_lookups_block_the_row() {
    covers!("F-SRC-03", "F-SRC-06");
    let w = World::new();
    lutris_tree(&w);
    let ctx = w.ctx();
    // A tools folder without access: the Proton is unknown, not another one.
    let tool = home(&w).join(".local/share/Steam/compatibilitytools.d/GE-Proton9-20");
    let closed = Chmod::set(&tool, 0);
    let rows = sources::rows(&ctx, "lutris").unwrap();
    let unknown = "Proton could not be looked up";
    assert_eq!(by_name(&rows, "Own Prefix").blocked, unknown);
    assert_eq!(by_name(&rows, "Example Game").blocked, unknown);
    drop(closed);
    assert_eq!(
        by_name(&sources::rows(&ctx, "lutris").unwrap(), "Own Prefix").blocked,
        ""
    );

    // A game folder that cannot be listed for the case match.
    let folder = home(&w).join("games/Sample Quest");
    let closed = Chmod::set(&folder, 0);
    let rows = sources::rows(&ctx, "lutris").unwrap();
    assert_eq!(by_name(&rows, "Sample Quest").blocked, "could not be read");
    drop(closed);
}

#[test]
fn test_lutris_counter_and_find_prefix_rules() {
    covers!("F-SRC-03", "F-SRC-01");
    let w = World::new();
    let data = lutris_tree(&w);
    let ctx = w.ctx();
    // A change that keeps size and mtime but raises the header's counter.
    let db = data.join("pga.db");
    let path = db.clone();
    sources::failpoint::after_read(move || {
        use std::os::unix::fs::FileExt;
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        let mtime = file.metadata().unwrap().modified().unwrap();
        let mut counter = [0u8; 4];
        File::open(&path)
            .unwrap()
            .read_exact_at(&mut counter, 24)
            .unwrap();
        let next = u32::from_be_bytes(counter).wrapping_add(1).to_be_bytes();
        file.write_all_at(&next, 24).unwrap();
        file.set_modified(mtime).unwrap();
    });
    let e = err_of(&ctx, "lutris");
    assert!(
        e.detail.contains("changed while it was read"),
        "{}",
        e.detail
    );

    // A blocked row gives no prefix to copy.
    fs::remove_dir_all(home(&w).join("games/prefix-a")).unwrap();
    let rows = sources::rows(&ctx, "lutris").unwrap();
    let wine = by_name(&rows, "Sample Quest");
    assert_eq!(wine.blocked, "not found on disk");
    let found = sources::find(&ctx, "lutris", &wine.r#ref).unwrap().unwrap();
    assert_eq!(found.desktop_prefix, None);
}

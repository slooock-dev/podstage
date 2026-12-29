//! The prefix a game runs in, per mode and kind; what two shown entries
//! cannot share in one session (a shortcut, a desktop shortcut, an own
//! file); which take-overs need `library_rw`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use podstage_core::config::{GameKind, PrefixMode, RawGame, SavePair};
use podstage_core::games::model::{self, Game, GameFacts, Reason};
use podstage_core::games::mounts::{self, Origin};
use podstage_testkit::covers;

mod game_support;
use game_support::*;

/// The folders a parsed entry must have, written out: the host folder it
/// runs on with "owned", the compat folder, the Wine prefix root, the
/// prefix row mounted, and for the sandbox HOME `/srv/homes/stream-a` the
/// folder this program owns (`prefix_dir`) and the folder of a parallel
/// prefix (`parallel_dir`).
#[derive(Debug)]
struct Want {
    runs_on: Option<(&'static str, bool)>,
    compat: Option<&'static str>,
    root: Option<&'static str>,
    mounted: Option<&'static str>,
    owned_dir: Option<&'static str>,
    parallel: Option<&'static str>,
    from_env: bool,
}

const NONE: Want = Want {
    runs_on: None,
    compat: None,
    root: None,
    mounted: None,
    owned_dir: None,
    parallel: None,
    from_env: false,
};

/// The parallel proton prefix of Example Game in stream-a: crc32 of
/// `"/srv/games/example/Game.exe"Example Game`, top bit set.
const EX_PARALLEL: &str = "/srv/homes/stream-a/.local/share/Steam/steamapps/compatdata/3729786817";
const EX_COMPAT: &str = "/home/player/.local/share/Steam/steamapps/compatdata/3729786817";
const EX_ROOT: &str = "/home/player/.local/share/Steam/steamapps/compatdata/3729786817/pfx";
const QUEST_PARALLEL: &str = "/srv/homes/stream-a/Games/umu/podstage-sample-quest";
const QUEST_COMPAT: &str = "/home/player/Games/umu/podstage-sample-quest";

#[test]
fn test_prefix_mode_table() {
    covers!("F-GAM-04", "R-GAM-12", "R-GAM-15", "R-GAM-04", "F-CFG-11");
    let roots = roots();
    let ex = "/srv/games/example/Game.exe";
    let env = |key: &str, value: &str| BTreeMap::from([(key.to_owned(), value.to_owned())]);
    let pr = |mode| proton("example-game", "Example Game", ex, mode);
    let umu = |mode| RawGame {
        compat_tool: String::new(),
        ..raw(
            "sample-quest",
            "Sample Quest",
            GameKind::Umu,
            "/srv/games/quest/Quest.exe",
            mode,
        )
    };
    let shared_ex = || Want {
        runs_on: Some(("/srv/data/games/example-game/prefix", true)),
        compat: Some("/srv/data/games/example-game/prefix"),
        root: Some("/srv/data/games/example-game/prefix/pfx"),
        mounted: Some("/srv/data/games/example-game"),
        owned_dir: Some("/srv/data/games/example-game/prefix"),
        parallel: Some(EX_PARALLEL),
        from_env: false,
    };
    let parallel_ex = || Want {
        compat: Some(EX_COMPAT),
        root: Some(EX_ROOT),
        owned_dir: Some(EX_PARALLEL),
        parallel: Some(EX_PARALLEL),
        ..NONE
    };
    let parallel_quest = || Want {
        compat: Some(QUEST_COMPAT),
        root: Some(QUEST_COMPAT),
        owned_dir: Some(QUEST_PARALLEL),
        parallel: Some(QUEST_PARALLEL),
        ..NONE
    };
    let desktop_ex = RawGame {
        prefix_path: "~/desktop/compatdata/4242/".to_owned(),
        ..pr(PrefixMode::Desktop)
    };
    let rows: Vec<(RawGame, Result<Want, &str>)> = vec![
        (
            native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh"),
            Ok(NONE),
        ),
        (
            raw(
                "demo-racer",
                "Demo Racer",
                GameKind::Native,
                "/srv/r.sh",
                PrefixMode::Shared,
            ),
            Err("prefix_mode"),
        ),
        (pr(PrefixMode::None), Err("prefix_mode")),
        (umu(PrefixMode::None), Err("prefix_mode")),
        // Shared: one prefix for every sandbox under the data dir, owned.
        (pr(PrefixMode::Shared), Ok(shared_ex())),
        (
            RawGame {
                compat_tool: String::new(),
                ..pr(PrefixMode::Shared)
            },
            Err("compat_tool"),
        ),
        (
            RawGame {
                compat_tool: String::new(),
                proton_drift_ok: true,
                ..pr(PrefixMode::Shared)
            },
            Ok(shared_ex()),
        ),
        (
            umu(PrefixMode::Shared),
            Ok(Want {
                runs_on: Some(("/srv/data/games/sample-quest/prefix", true)),
                compat: Some("/srv/data/games/sample-quest/prefix"),
                root: Some("/srv/data/games/sample-quest/prefix/pfx"),
                mounted: Some("/srv/data/games/sample-quest"),
                owned_dir: Some("/srv/data/games/sample-quest/prefix"),
                ..NONE
            }),
        ),
        (
            RawGame {
                env: env("STEAM_COMPAT_DATA_PATH", "/srv/prefixes/x"),
                ..pr(PrefixMode::Shared)
            },
            Err("env.STEAM_COMPAT_DATA_PATH"),
        ),
        // Desktop: the user's folder in place, ~ to the resolved home; not
        // owned, so no folder this program may move or delete. The same
        // entry parsed as shared owns `games/<id>/prefix`: the flag follows
        // the folder the parse chose.
        (
            desktop_ex.clone(),
            Ok(Want {
                runs_on: Some(("/srv/real/user1/desktop/compatdata/4242", false)),
                compat: Some("/srv/real/user1/desktop/compatdata/4242"),
                root: Some("/srv/real/user1/desktop/compatdata/4242/pfx"),
                mounted: Some("/srv/real/user1/desktop/compatdata/4242"),
                parallel: Some(EX_PARALLEL),
                ..NONE
            }),
        ),
        (
            RawGame {
                prefix_mode: PrefixMode::Shared,
                prefix_path: String::new(),
                ..desktop_ex
            },
            Ok(shared_ex()),
        ),
        (pr(PrefixMode::Desktop), Err("prefix_path")),
        (
            RawGame {
                prefix_path: "/srv/desktop/compatdata/4242".to_owned(),
                saves: vec![SavePair {
                    host: "/srv/saves".to_owned(),
                    sandbox: String::new(),
                }],
                ..pr(PrefixMode::Desktop)
            },
            Err("saves"),
        ),
        (
            RawGame {
                prefix_path: "/srv/desktop/compatdata/4242".to_owned(),
                env: env("STEAM_COMPAT_DATA_PATH", ""),
                ..pr(PrefixMode::Desktop)
            },
            Err("env.STEAM_COMPAT_DATA_PATH"),
        ),
        (
            RawGame {
                prefix_path: "/srv/prefixes/quest".to_owned(),
                ..umu(PrefixMode::Desktop)
            },
            Ok(Want {
                runs_on: Some(("/srv/prefixes/quest", false)),
                compat: Some("/srv/prefixes/quest"),
                root: Some("/srv/prefixes/quest"),
                mounted: Some("/srv/prefixes/quest"),
                ..NONE
            }),
        ),
        (
            RawGame {
                prefix_path: "/srv/prefixes/quest".to_owned(),
                env: env("WINEPREFIX", "/srv/prefixes/other"),
                ..umu(PrefixMode::Desktop)
            },
            Err("env.WINEPREFIX"),
        ),
        // Parallel: one prefix per sandbox, podstage's folder below the
        // sandbox HOME; an env prefix names it, and the user's folder is
        // never one `prefix_dir` or `parallel_dir` names.
        (pr(PrefixMode::Parallel), Ok(parallel_ex())),
        (
            RawGame {
                env: env("STEAM_COMPAT_DATA_PATH", "  "),
                ..pr(PrefixMode::Parallel)
            },
            Ok(parallel_ex()),
        ),
        (
            RawGame {
                env: env("STEAM_COMPAT_DATA_PATH", "${SANDBOX_HOME}/prefixes/x"),
                ..pr(PrefixMode::Parallel)
            },
            Ok(Want {
                compat: Some("/home/player/prefixes/x"),
                root: Some("/home/player/prefixes/x/pfx"),
                from_env: true,
                ..NONE
            }),
        ),
        (
            RawGame {
                env: env("STEAM_COMPAT_DATA_PATH", "/srv/prefixes/x"),
                ..pr(PrefixMode::Parallel)
            },
            Ok(Want {
                compat: Some("/srv/prefixes/x"),
                root: Some("/srv/prefixes/x/pfx"),
                from_env: true,
                ..NONE
            }),
        ),
        (
            RawGame {
                prefix_path: "/srv/prefixes/x".to_owned(),
                ..pr(PrefixMode::Parallel)
            },
            Err("prefix_path"),
        ),
        (umu(PrefixMode::Parallel), Ok(parallel_quest())),
        (
            RawGame {
                env: env("WINEPREFIX", "~/prefixes/quest"),
                ..umu(PrefixMode::Parallel)
            },
            Ok(Want {
                compat: Some("/srv/real/user1/prefixes/quest"),
                root: Some("/srv/real/user1/prefixes/quest"),
                from_env: true,
                ..NONE
            }),
        ),
        // STEAM_COMPAT_DATA_PATH names no prefix of a umu game.
        (
            RawGame {
                env: env("STEAM_COMPAT_DATA_PATH", "/srv/prefixes/x"),
                ..umu(PrefixMode::Parallel)
            },
            Ok(parallel_quest()),
        ),
    ];
    assert_eq!(rows.len(), 24);
    let home = Path::new("/srv/homes/stream-a");
    let path = |v: Option<&str>| v.map(PathBuf::from);
    for (i, (g, want)) in rows.into_iter().enumerate() {
        let want = match want {
            Err(key) => {
                assert_eq!(refused(&g), [key], "row {i}");
                continue;
            }
            Ok(want) => want,
        };
        let game = Game::parse(&g, &roots).unwrap_or_else(|e| panic!("row {i}: {e}"));
        let prefix = game.prefix();
        assert_eq!(prefix.mode(), g.prefix_mode, "row {i}");
        let runs_on = prefix.host_folder().map(|h| (h.path(), h.owned()));
        let want_runs_on = want.runs_on.map(|(p, o)| (Path::new(p), o));
        assert_eq!(runs_on, want_runs_on, "row {i}");
        assert_eq!(prefix.compat_dir(), want.compat, "row {i}");
        assert_eq!(prefix.root(), want.root, "row {i}");
        let prefix_row = mounts::rows(&game)
            .into_iter()
            .find(|r| r.origin == Origin::Prefix)
            .map(|r| r.path);
        assert_eq!(prefix_row, path(want.mounted), "row {i}");
        assert_eq!(
            model::prefix_dir(home, &game),
            path(want.owned_dir),
            "row {i}"
        );
        assert_eq!(
            model::parallel_dir(home, &game),
            path(want.parallel),
            "row {i}"
        );
        assert_eq!(prefix.from_env(), want.from_env, "row {i}");
    }
}

#[test]
fn test_equal_name_and_target_leaves_the_later_out() {
    covers!("R-GAM-02", "F-GAM-07");
    let ex = "/srv/games/example/Game.exe";
    let first = proton("example-game", "Example Game", ex, PrefixMode::Parallel);
    let second = RawGame {
        args: "-windowed".to_owned(),
        ..proton("example-game-2", "Example Game", ex, PrefixMode::Parallel)
    };
    let natives = [
        native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh"),
        native("demo-racer-2", "Demo Racer", "/srv/games/racer/run.sh"),
    ];
    let parse = |g: &RawGame| Game::parse(g, &roots()).unwrap();
    let shown: Vec<Game> = [&first, &second, &natives[0], &natives[1]]
        .into_iter()
        .map(parse)
        .collect();
    // Args never move the appid; native and umu hash the stub, by id.
    assert_eq!(shown[0].appid(), shown[1].appid());
    assert_ne!(shown[2].appid(), shown[3].appid());
    let out = model::left_out(&sandbox("stream-a", 47989), &shown, &facts());
    assert_eq!(
        out,
        [(
            id("example-game-2"),
            vec![Reason::SameShortcut {
                other: id("example-game")
            }]
        )]
    );
    assert_eq!(out[0].1[0].detail(), "same Steam shortcut as example-game");
    // Where the first is hidden the second is the only one: kept.
    let out = model::left_out(&sandbox("stream-b", 48289), &shown[1..], &facts());
    assert_eq!(out, []);
    // The name moves the appid for every kind, the target only for proton.
    let renamed = parse(&RawGame {
        name: "Example Game Remastered".to_owned(),
        ..first.clone()
    });
    assert_ne!(renamed.appid(), shown[0].appid());
    let moved = parse(&RawGame {
        target: "/srv/games/other/Game.exe".to_owned(),
        ..first.clone()
    });
    assert_ne!(moved.appid(), shown[0].appid());
    let native_moved = parse(&native(
        "demo-racer",
        "Demo Racer",
        "/srv/games/other/run.sh",
    ));
    assert_eq!(native_moved.appid(), shown[2].appid());
    // A desktop shortcut taken over by two kept games: the later goes.
    let takeover = |gid: &str| RawGame {
        prefix_path: format!("/srv/desktop/{gid}"),
        desktop_appid: 4242,
        ..proton(
            gid,
            gid,
            &format!("/srv/games/{gid}/Game.exe"),
            PrefixMode::Desktop,
        )
    };
    let both = [
        parse(&takeover("sample-quest")),
        parse(&takeover("demo-racer")),
    ];
    let mut resolved = facts();
    for g in &both {
        resolved.games.insert(
            g.id.clone(),
            GameFacts {
                prefix: g.prefix().host_folder().map(|h| h.path().to_path_buf()),
                ..GameFacts::default()
            },
        );
    }
    let out = model::left_out(&sandbox("stream-a", 47989), &both, &resolved);
    assert_eq!(
        out,
        [(
            id("demo-racer"),
            vec![Reason::DesktopShortcutTwice {
                appid: 4242,
                other: id("sample-quest")
            }]
        )]
    );
    // One own file of two kept games, in two spellings of the home (one
    // bind destination): the later goes. A blank line names no file.
    let own = |gid: &str, files: &[&str]| {
        parse(&RawGame {
            own_files: files.iter().map(|f| (*f).to_owned()).collect(),
            ..native(gid, gid, &format!("/srv/games/{gid}/run.sh"))
        })
    };
    let a = own("sample-quest", &["~/cfg/settings.ini", " "]);
    assert_eq!(
        a.own_files,
        [PathBuf::from("/srv/real/user1/cfg/settings.ini")]
    );
    let b = own("demo-racer", &["/srv/home/user1/cfg/../cfg/settings.ini"]);
    let c = own("example-game", &["/srv/a.ini", "/srv/x/../a.ini"]);
    let out = model::left_out(
        &sandbox("stream-a", 47989),
        &[a.clone(), b.clone(), c],
        &facts(),
    );
    assert_eq!(
        out,
        [
            (
                id("demo-racer"),
                vec![Reason::OwnFileKeptBy {
                    other: id("sample-quest")
                }]
            ),
            (id("example-game"), vec![Reason::OwnFileTwice]),
        ]
    );
    // A game left out for another reason holds no own file.
    let mut held = facts();
    held.games.insert(
        id("sample-quest"),
        GameFacts {
            saves: Some("a save pair has no host folder".to_owned()),
            ..GameFacts::default()
        },
    );
    let out = model::left_out(&sandbox("stream-a", 47989), &[a, b], &held);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, id("sample-quest"));
}

#[test]
fn test_take_over_on_steams_own_tool_needs_library_rw() {
    covers!("F-GAM-07");
    // Steam's own tools need library_rw for a take-over; any other tool,
    // the sandbox's default (empty) and a tool folder do not.
    for (tool, own) in [
        ("proton_experimental", true),
        ("proton_9", true),
        ("proton_hotfix_2", true),
        ("steamlinuxruntime", true),
        ("steamlinuxruntime_sniper", true),
        ("proton_", false),
        ("Proton_9", false),
        ("proton_9-1", false),
        ("steamlinuxruntime_", false),
        ("steamlinuxruntime_a_b", false),
        ("GE-Proton9-20", false),
        ("", false),
        ("/srv/tools/proton_9", false),
    ] {
        let g = Game::parse(
            &RawGame {
                compat_tool: tool.to_owned(),
                prefix_path: "~/desktop/compatdata/4242".to_owned(),
                ..proton(
                    "example-game",
                    "Example Game",
                    "/srv/games/example/Game.exe",
                    PrefixMode::Desktop,
                )
            },
            &roots(),
        )
        .unwrap_or_else(|e| panic!("{tool}: {e}"));
        let out = model::left_out(&sandbox("stream-a", 47989), &[g], &desktop_facts());
        let want = if own {
            vec![(id("example-game"), vec![Reason::NeedsLibraryRw])]
        } else {
            vec![]
        };
        assert_eq!(out, want, "{tool:?}");
    }
}

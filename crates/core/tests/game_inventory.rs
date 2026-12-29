//! Game rules of the inventory written as one case each: the shortcut
//! identity, ids and names, the mount merge, what a locked or taken-over
//! game leaves out, and the prefix an env value names.

use std::collections::{BTreeMap, BTreeSet};

use podstage_core::config::{GameKind, PrefixMode, RawGame};
use podstage_core::games::model::{self, Game, GameFacts, Kind, Reason};
use podstage_core::games::mounts;
use podstage_testkit::covers;

mod game_support;
use game_support::*;

fn parse(raw: &RawGame) -> Game {
    Game::parse(raw, &roots()).unwrap_or_else(|e| panic!("{}: {e}", raw.id))
}

#[test]
fn test_shortcut_appid_is_steams() {
    covers!("T-GAM-01");
    let exe = model::shortcut_exe(Kind::Proton, "/games/SomeGame/game.exe", &id("some-game"));
    assert_eq!(model::shortcut_appid(&exe, "Some Game"), 0xED45_443C);
    let at = |target: &str| parse(&native("demo-racer", "Demo Racer", target));
    assert_eq!(
        at("/srv/games/racer/run.sh").appid(),
        at("/srv/games/elsewhere/run.sh").appid()
    );
}

#[test]
fn test_args_never_move_the_appid() {
    covers!("T-GAM-02");
    let ex = proton(
        "example-game",
        "Example Game",
        "/srv/games/example/Game.exe",
        PrefixMode::Parallel,
    );
    let with_args = RawGame {
        args: "-windowed %command%".to_owned(),
        ..ex.clone()
    };
    assert_eq!(parse(&with_args).appid(), parse(&ex).appid());
    // Native and umu hash the stub, whose path is the one 0.9 wrote: the
    // appid, and with it play time and Steam Input, stays.
    let umu = RawGame {
        args: "-windowed".to_owned(),
        ..raw(
            "sample-quest",
            "Sample Quest",
            GameKind::Umu,
            "/srv/games/quest/Quest.exe",
            PrefixMode::Parallel,
        )
    };
    assert_eq!(parse(&umu).appid(), 0xCA5E_533E);
    let racer = RawGame {
        args: "--fast".to_owned(),
        ..native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh")
    };
    assert_eq!(parse(&racer).appid(), 0xD4D3_FEB0);
}

#[test]
fn test_slug_drops_non_ascii_and_a_format_character_is_refused() {
    covers!("T-GAM-05");
    assert_eq!(
        model::slug("\u{dc}n\u{ef}code Game", &BTreeSet::new()).as_str(),
        "n-code-game"
    );
    let marked = native("demo-racer", "Demo\u{200e}Racer", "/srv/games/racer/run.sh");
    assert_eq!(refused(&marked), ["name"]);
}

#[test]
fn test_mount_merge() {
    covers!("T-GAM-07");
    let merged = mounts::merge(
        [
            "/srv/games",
            "/srv/games:rw",
            "/srv/games/covered",
            "/srv/tools",
            "/srv/tools/inner",
            "/srv/tools/prefix:rw",
        ]
        .map(extra)
        .to_vec(),
    );
    let got: Vec<(&str, bool)> = merged
        .iter()
        .map(|r| (r.path.to_str().unwrap(), r.writable))
        .collect();
    // `:rw` wins, a covered folder is dropped, a writable one inside a
    // read-only one stays.
    assert_eq!(
        got,
        [
            ("/srv/games", true),
            ("/srv/tools", false),
            ("/srv/tools/prefix", true),
        ]
    );
}

/// A take-over of the desktop prefix of `gid`.
fn takeover(gid: &str) -> RawGame {
    RawGame {
        prefix_path: format!("/srv/desktop/{gid}"),
        ..proton(
            gid,
            gid,
            &format!("/srv/games/{gid}/Game.exe"),
            PrefixMode::Desktop,
        )
    }
}

#[test]
fn test_locked_leaves_out_outside_prefixes_and_a_missing_pfx_only_a_take_over() {
    covers!("T-GAM-21");
    let games: Vec<Game> = [
        takeover("sample-quest"),
        proton(
            "example-game",
            "Example Game",
            "/srv/games/example/Game.exe",
            PrefixMode::Parallel,
        ),
        native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh"),
        proton(
            "new-shared",
            "New Shared",
            "/srv/games/new/Game.exe",
            PrefixMode::Shared,
        ),
    ]
    .iter()
    .map(parse)
    .collect();
    let facts_of = |locked: bool, pfx_missing: bool| {
        let mut f = facts();
        for g in &games {
            f.games.insert(
                g.id.clone(),
                GameFacts {
                    prefix: g.prefix().host_folder().map(|h| h.path().to_path_buf()),
                    on_desktop: locked,
                    pfx_missing,
                    ..GameFacts::default()
                },
            );
        }
        f
    };
    let out =
        |locked, pfx| model::left_out(&sandbox("stream-a", 47989), &games, &facts_of(locked, pfx));
    // Locked: only the prefixes outside the sandbox HOMEs.
    assert_eq!(
        out(true, false),
        [
            (id("sample-quest"), vec![Reason::OnDesktop]),
            (id("new-shared"), vec![Reason::OnDesktop]),
        ]
    );
    // No `pfx/`: a take-over is left out; a new shared prefix has none yet
    // and is kept.
    assert_eq!(
        out(false, true),
        [(id("sample-quest"), vec![Reason::PrefixMissing])]
    );
}

#[test]
fn test_take_over_on_official_proton_is_left_out_in_overlay_sandboxes_only() {
    covers!("T-GAM-22");
    let game = parse(&RawGame {
        compat_tool: "proton_experimental".to_owned(),
        prefix_path: "~/desktop/compatdata/4242".to_owned(),
        ..takeover("example-game")
    });
    let mut sb = sandbox("stream-a", 47989);
    let out = |sb: &_| model::left_out(sb, std::slice::from_ref(&game), &desktop_facts());
    assert_eq!(
        out(&sb),
        [(id("example-game"), vec![Reason::NeedsLibraryRw])]
    );
    sb.library_rw = true;
    assert_eq!(out(&sb), []);
}

#[test]
fn test_env_value_names_the_prefix_of_a_parallel_entry() {
    covers!("T-GAM-23");
    let env = |value: &str| BTreeMap::from([("WINEPREFIX".to_owned(), value.to_owned())]);
    let umu = |mode, value: &str| RawGame {
        env: env(value),
        ..raw(
            "sample-quest",
            "Sample Quest",
            GameKind::Umu,
            "/srv/games/quest/Quest.exe",
            mode,
        )
    };
    // A blank value names none: the entry has its default folder.
    let blank = parse(&umu(PrefixMode::Parallel, "  "));
    assert_eq!(
        blank.prefix().compat_dir(),
        Some("/home/player/Games/umu/podstage-sample-quest")
    );
    // A value wins over that folder.
    let named = parse(&umu(PrefixMode::Parallel, "/srv/prefixes/quest"));
    assert_eq!(named.prefix().compat_dir(), Some("/srv/prefixes/quest"));
    // Every other mode would replace the folder the user named: refused.
    for mode in [PrefixMode::Shared, PrefixMode::Desktop] {
        let raw = RawGame {
            prefix_path: if mode == PrefixMode::Desktop {
                "/srv/prefixes/other".to_owned()
            } else {
                String::new()
            },
            ..umu(mode, "/srv/prefixes/quest")
        };
        assert_eq!(refused(&raw), ["env.WINEPREFIX"], "{mode:?}");
    }
}

#[test]
fn test_relative_workdir_and_an_unclean_tool_folder_are_refused() {
    covers!("R-GAM-04");
    let ex = proton(
        "example-game",
        "Example Game",
        "/srv/games/example/Game.exe",
        PrefixMode::Parallel,
    );
    let workdir = RawGame {
        workdir: "bin".to_owned(),
        ..ex.clone()
    };
    assert_eq!(refused(&workdir), ["workdir"]);
    for tool in ["/srv/tools/../proton", "/srv/tools:proton", "/srv/tools/"] {
        let raw = RawGame {
            compat_tool: tool.to_owned(),
            ..ex.clone()
        };
        assert_eq!(refused(&raw), ["compat_tool"], "{tool}");
    }
}

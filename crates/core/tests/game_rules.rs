//! What refuses a config (a problem of the file) and what only leaves a
//! game out of one sandbox's start (a problem of that sandbox or the
//! machine). The system paths no mount may hide: `game_rules/system_paths.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::slice;

use podstage_core::config::{self, Config, GameKind, PrefixMode, RawGame, SandboxConfig};
use podstage_core::games::model::{self, Game, GameFacts, Reason, Roots, Status};
use podstage_core::games::mounts::{self, Cause, Missing};
use podstage_proto::Code;
use podstage_testkit::covers;

mod game_support;
use game_support::*;

#[path = "game_rules/system_paths.rs"]
mod system_paths;

#[test]
fn test_global_problem_refuses_the_write_per_sandbox_problem_leaves_out() {
    covers!(
        "R-GAM-03", "R-GAM-01", "R-GAM-15", "F-GAM-01", "F-GAM-07", "F-GAM-15"
    );
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());

    // Global problems refuse the write, every one named by its key, and
    // nothing is written.
    let e = config::update(&ctx, |c| {
        c.sandboxes = vec![sandbox("stream-a", 47989)];
        let mut unpinned = proton(
            "example-game",
            "Example Game",
            "/srv/games/example/Game.exe",
            PrefixMode::Shared,
        );
        unpinned.compat_tool.clear();
        c.games.push(unpinned);
        c.games.push(native(
            "example-game",
            "Demo Racer",
            "/srv/games/racer/run.sh",
        ));
        let mut mount = native("sample-quest", "Sample Quest", "/srv/games/quest/run.sh");
        mount.mounts = vec!["games/relative".to_owned()];
        c.games.push(mount);
        Ok(())
    })
    .unwrap_err();
    assert_eq!(
        keys(&e),
        ["game[0].compat_tool", "game[1].id", "game[2].mounts[0]"]
    );
    assert!(!ctx.paths.config_file().exists());

    // The same in a hand-written file refuses the load.
    fs::create_dir_all(&ctx.paths.config_dir).unwrap();
    fs::write(
        ctx.paths.config_file(),
        "schema = 1\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"native\"\n\
         target = \"/srv/games/example/run.sh\"\nprefix_mode = \"shared\"\n",
    )
    .unwrap();
    let e = config::load(&ctx).unwrap_err();
    assert_eq!(e.code, Code::ConfigInvalid);
    assert!(e.detail.contains("game[0].prefix_mode"), "{}", e.detail);
    fs::remove_file(ctx.paths.config_file()).unwrap();

    // Per-sandbox problems are written and leave the game out there only.
    // A take-over on Steam's own Proton needs library_rw (stream-b has it).
    // A target that does not exist is no problem of the file: the load
    // reads no folder.
    config::update(&ctx, |c| {
        c.sandboxes = vec![
            SandboxConfig {
                hidden_games: vec![id("sample-quest")],
                autostart_game: Some(id("example-game")),
                ..sandbox("stream-a", 47989)
            },
            SandboxConfig {
                library_rw: true,
                autostart_game: Some(id("example-game")),
                ..sandbox("stream-b", 48289)
            },
        ];
        let mut takeover = proton(
            "example-game",
            "Example Game",
            "/srv/games/example/Game.exe",
            PrefixMode::Desktop,
        );
        takeover.compat_tool = "proton_experimental".to_owned();
        takeover.prefix_path = "~/desktop/compatdata/4242".to_owned();
        c.games.push(takeover);
        c.games.push(native(
            "demo-racer",
            "Demo Racer",
            "/srv/missing/racer/run.sh",
        ));
        c.games.push(proton(
            "sample-quest",
            "Sample Quest",
            "/srv/games/quest/Quest.exe",
            PrefixMode::Shared,
        ));
        Ok(())
    })
    .unwrap();
    let cfg: Config = config::load(&ctx).unwrap();
    let roots = roots();
    assert_eq!(
        ids(&model::all(&cfg, &roots).unwrap()),
        ["example-game", "demo-racer", "sample-quest"]
    );
    // A sandbox shows the global list in its order minus its hidden games.
    let a = model::shown(&cfg, &roots, &sid("stream-a")).unwrap();
    let b = model::shown(&cfg, &roots, &sid("stream-b")).unwrap();
    assert_eq!(ids(&a), ["example-game", "demo-racer"]);
    assert_eq!(ids(&b), ["example-game", "demo-racer", "sample-quest"]);
    assert_eq!(
        model::shown(&cfg, &roots, &sid("stream-c"))
            .unwrap_err()
            .code,
        Code::NotFound
    );
    // The desktop prefix's resolved spelling is a fact the caller must
    // give: without it the take-over is left out (closed, not open).
    let out_a = model::left_out(&cfg.sandboxes[0], &a, &facts());
    assert_eq!(
        out_a,
        [(
            id("example-game"),
            vec![Reason::PrefixUnresolved, Reason::NeedsLibraryRw]
        )]
    );
    let out_b = model::left_out(&cfg.sandboxes[1], &b, &facts());
    assert_eq!(
        out_b,
        [(id("example-game"), vec![Reason::PrefixUnresolved])]
    );
    assert_eq!(
        out_b[0].1[0].detail(),
        "the desktop prefix was not resolved"
    );
    let resolved = desktop_facts();
    let out_a = model::left_out(&cfg.sandboxes[0], &a, &resolved);
    assert_eq!(out_a, [(id("example-game"), vec![Reason::NeedsLibraryRw])]);
    assert_eq!(out_a[0].1[0].detail(), "needs library_rw in this sandbox");
    let out_b = model::left_out(&cfg.sandboxes[1], &b, &resolved);
    assert_eq!(out_b, []);
    // Only a kept game autostarts.
    let kept_a: Vec<Game> = a
        .iter()
        .filter(|g| g.id.as_str() != "example-game")
        .cloned()
        .collect();
    assert_eq!(model::autostart(&cfg.sandboxes[0], &kept_a), None);
    assert_eq!(model::autostart(&cfg.sandboxes[1], &b), Some(b[0].id64()));
    // The missing target: the game's status says so, the session start
    // leaves the folder out and goes on.
    let racer = &b[1];
    assert_eq!(
        racer.host_target(),
        Some(Path::new("/srv/missing/racer/run.sh"))
    );
    assert_eq!(model::status(true, true, false), Status::PathMissing);
    assert_eq!(model::status(false, false, true), Status::NeedsLogin);
    assert_eq!(model::status(false, true, true), Status::Autostart);
    assert_eq!(model::status(false, true, false), Status::Ready);
    let (rows, missing) = mounts::for_session(slice::from_ref(racer));
    assert_eq!(rows, []);
    assert_eq!(
        missing,
        [Missing {
            game: id("demo-racer"),
            path: PathBuf::from("/srv/missing/racer"),
            cause: Cause::Absent,
        }]
    );

    // The desktop prefix: inside this sandbox's HOME or the folder of the
    // HOMEs (resolved, from the caller) it is left out; the shared prefixes
    // folder inside the HOMEs leaves out every shared game.
    let shared = &b[2];
    let mut f = facts();
    f.games.insert(
        id("example-game"),
        GameFacts {
            prefix: Some(PathBuf::from("/srv/homes/stream-a/desktop/compatdata/4242")),
            ..GameFacts::default()
        },
    );
    f.games_dir = PathBuf::from("/srv/homes/.games");
    let out = model::left_out(&cfg.sandboxes[1], &b, &f);
    assert_eq!(
        out,
        [
            (id("example-game"), vec![Reason::PrefixInHome]),
            (shared.id.clone(), vec![Reason::GamesDirInHomes]),
        ]
    );
    f.home = PathBuf::from("/srv/elsewhere/stream-b");
    let out = model::left_out(&cfg.sandboxes[1], &b, &f);
    assert_eq!(out[0], (id("example-game"), vec![Reason::PrefixInHomes]));

    // Facts of the host and of the other areas: a game running on the
    // desktop, desktop Steam on the same account, a take-over without
    // pfx/, a stopped prefix change.
    let mut f = desktop_facts();
    f.same_account = true;
    f.games.insert(
        id("example-game"),
        GameFacts {
            on_desktop: true,
            pfx_missing: true,
            ..desktop_facts().games[&id("example-game")].clone()
        },
    );
    f.games.insert(
        id("sample-quest"),
        GameFacts {
            move_unfinished: Some("the prefix change stopped".to_owned()),
            ..GameFacts::default()
        },
    );
    let out = model::left_out(&cfg.sandboxes[1], &b, &f);
    assert_eq!(
        out,
        [
            (
                id("example-game"),
                vec![
                    Reason::OnDesktop,
                    Reason::SameAccount,
                    Reason::PrefixMissing
                ]
            ),
            (
                id("sample-quest"),
                vec![Reason::MoveUnfinished(
                    "the prefix change stopped".to_owned()
                )]
            ),
        ]
    );

    // The other areas' problems come through as given.
    let mut f = desktop_facts();
    f.games.insert(
        id("demo-racer"),
        GameFacts {
            saves: Some("a save pair has no host folder".to_owned()),
            own_files: Some("an own file is a folder".to_owned()),
            ..GameFacts::default()
        },
    );
    let out = model::left_out(&cfg.sandboxes[1], &b, &f);
    assert_eq!(
        out,
        [(
            id("demo-racer"),
            vec![
                Reason::Saves("a save pair has no host folder".to_owned()),
                Reason::OwnFiles("an own file is a folder".to_owned()),
            ]
        )]
    );
    assert_eq!(out[0].1[0].detail(), "a save pair has no host folder");
    assert_eq!(out[0].1[1].detail(), "an own file is a folder");
}

/// The lock folder and a shared prefix's game folder are rows of the game
/// (the pressure-vessel lists, the own folder checks) but no session rows:
/// `podman::argv` binds both, the lock folder read-only. A desktop prefix
/// stays a writable session row.
#[test]
fn test_session_rows_leave_the_data_binds_to_the_arguments() {
    covers!("R-RUN-20", "F-GRN-05");
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let desktop = dir.path().join("desktop/compatdata/4242");
    for d in ["games/demo-racer/prefix", "locks", "games/run"] {
        fs::create_dir_all(data.join(d)).unwrap();
    }
    fs::create_dir_all(&desktop).unwrap();
    let roots = Roots {
        games_dir: data.join("games"),
        locks_dir: data.join("locks"),
        ..roots()
    };
    let target = format!("{}/games/run/game.exe", data.display());
    let shared = proton("demo-racer", "Demo Racer", &target, PrefixMode::Shared);
    let own = RawGame {
        prefix_path: desktop.display().to_string(),
        ..proton("sample-quest", "Sample Quest", &target, PrefixMode::Desktop)
    };
    let shared = Game::parse(&shared, &roots).unwrap();
    let own = Game::parse(&own, &roots).unwrap();
    let folder = data.join("games/demo-racer");
    let all: Vec<PathBuf> = [&shared, &own]
        .iter()
        .flat_map(|g| mounts::rows(g))
        .map(|r| r.path)
        .collect();
    for want in [&folder, &data.join("locks"), &desktop] {
        assert!(all.contains(want), "{} in {all:?}", want.display());
    }
    let (rows, missing) = mounts::for_session(&[shared, own]);
    assert!(missing.is_empty(), "{missing:?}");
    let session: Vec<(PathBuf, bool)> = rows.into_iter().map(|r| (r.path, r.writable)).collect();
    assert!(
        !session
            .iter()
            .any(|(p, _)| p == &folder || p == &data.join("locks")),
        "{session:?}"
    );
    assert!(session.contains(&(desktop, true)), "{session:?}");
}

/// A umu entry in a desktop prefix, as a batch add from `source` leaves it
/// when its copy did not finish.
fn umu_in_place(source: &str, tool: &str) -> Game {
    let mut entry = raw(
        "example-game",
        "Example Game",
        GameKind::Umu,
        "/srv/games/example/Game.exe",
        PrefixMode::Desktop,
    );
    entry.prefix_path = "/srv/real/user1/desktop/compatdata/4242".to_owned();
    entry.source = source.to_owned();
    entry.compat_tool = tool.to_owned();
    Game::parse(&entry, &roots()).unwrap()
}

#[test]
fn test_start_leaves_out_a_wine_prefix_in_place() {
    covers!("R-GAM-24", "R-GAM-03");
    for source in ["heroic", "lutris"] {
        let game = umu_in_place(source, "");
        let out = model::left_out(&sandbox("stream-a", 47989), &[game], &desktop_facts());
        assert_eq!(
            out,
            [(id("example-game"), vec![Reason::WinePrefix])],
            "{source}"
        );
        assert!(out[0].1[0].detail().contains("Detach from the desktop"));
    }
}

#[test]
fn test_start_keeps_a_proton_made_prefix_in_place() {
    covers!("R-GAM-24", "R-GAM-03");
    // The desktop runs it with a Proton: the entry carries that tool.
    for source in ["heroic", "lutris"] {
        let game = umu_in_place(source, "/srv/tools/GE-Proton9-20");
        let out = model::left_out(&sandbox("stream-a", 47989), &[game], &desktop_facts());
        assert_eq!(out, [], "{source}");
    }
    // A prefix the user names by hand is the user's choice.
    for source in ["", "manual", "scan"] {
        let game = umu_in_place(source, "");
        let out = model::left_out(&sandbox("stream-a", 47989), &[game], &desktop_facts());
        assert_eq!(out, [], "{source}");
    }
}

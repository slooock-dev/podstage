//! The library query (`library`): every installed game once, the sandboxes
//! that contain it, and what a start can go straight into.

use std::fs;
use std::time::Instant;

use podstage_core::ops::{games, play};
use podstage_core::run::Caller;
use podstage_core::steam::shared;
use podstage_proto::api::{EntryStatus, GameLibrary, LibraryGame, LibrarySource, LibraryUpdate};
use podstage_testkit::{Chmod, World, covers};

/// A native `[[game]]` entry with its target below the world.
fn own(world: &World, id: &str, name: &str) -> String {
    let target = world.root().join("games").join(id).join("run.sh");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "#!/bin/sh\n").unwrap();
    format!(
        "\n[[game]]\nid = \"{id}\"\nname = \"{name}\"\nkind = \"native\"\n\
         target = \"{}\"\nprefix_mode = \"none\"\n",
        target.display()
    )
}

fn sandbox(name: &str, port: u16, rest: &str) -> String {
    format!("\n[[sandbox]]\nname = \"{name}\"\nport_base = {port}\n{rest}")
}

fn library(world: &World) -> GameLibrary {
    play::library(&world.ctx(), Caller::Local).unwrap()
}

fn named<'a>(library: &'a GameLibrary, id: &str) -> &'a LibraryGame {
    library.games.iter().find(|g| g.id == id).expect(id)
}

/// The sandboxes of a game as `name` or `name!` where a start goes
/// straight into it.
fn held(game: &LibraryGame) -> Vec<String> {
    game.sandboxes
        .iter()
        .map(|s| format!("{}{}", s.name, if s.direct { "!" } else { "" }))
        .collect()
}

#[test]
fn test_every_game_once_with_its_sandboxes() {
    covers!("F-SES-11");
    let world = World::new();
    let steam = world
        .host_steam()
        .app(1001, "Zeta Game")
        .app(1002, "Alpha Game")
        .app(228_980, "Steamworks Shared")
        .proton_experimental();
    let config = [
        "schema = 1\n".to_owned(),
        sandbox("all", 47000, ""),
        sandbox(
            "some",
            47300,
            "apps = [1002]\nhidden_games = [\"demo-racer\"]\n",
        ),
        sandbox("bare", 47600, "steam = false\n"),
        sandbox("own", 47900, "surface = \"podstage\"\n"),
        own(&world, "demo-racer", "Demo Racer"),
        own(&world, "example-game", "Example Game"),
    ]
    .concat();
    world.config(&config);
    let found = library(&world);
    let ids: Vec<&str> = found.games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(
        ids,
        ["steam:1002", "demo-racer", "example-game", "steam:1001"],
        "by name, Proton and the redistributables left out"
    );
    let alpha = named(&found, "steam:1002");
    assert_eq!(alpha.source, LibrarySource::Steam);
    assert_eq!(alpha.size_bytes, Some(1024));
    assert_eq!(alpha.update, Some(LibraryUpdate::Current));
    assert_eq!(held(alpha), ["all!", "some!", "own"]);
    assert_eq!(held(named(&found, "steam:1001")), ["all!", "own"]);
    let racer = named(&found, "demo-racer");
    assert_eq!(racer.source, LibrarySource::Own);
    assert_eq!((racer.size_bytes, racer.update), (None, None));
    // Steam takes either game, the launcher own ones alone.
    assert_eq!(held(racer), ["all!", "bare!", "own!"]);
    assert_eq!(
        held(named(&found, "example-game")),
        ["all!", "some!", "bare!", "own!"]
    );
    let text = serde_json::to_string(&found).unwrap();
    let root = world.root().to_str().unwrap().to_owned();
    assert!(!text.contains(&root), "no path of the host: {text}");
    drop(steam);
}

/// The games of the host's own Steam library are listed like the
/// desktop's, without a desktop Steam.
#[test]
fn test_the_games_of_the_shared_library_are_listed() {
    covers!("F-SES-11", "F-PRV-12");
    let world = World::new();
    world.config(&["schema = 1\n".to_owned(), sandbox("all", 47000, "")].concat());
    let folder = world.paths().default_steam_library();
    shared::ready(&world.ctx(), &folder).unwrap();
    let game = "\"AppState\" { \"appid\" \"1001\" \"name\" \"Example Game\" \
                \"StateFlags\" \"4\" \"installdir\" \"Example\" }";
    podstage_testkit::put(folder.join("steamapps/appmanifest_1001.acf"), game);
    std::fs::create_dir_all(folder.join("steamapps/common/Example")).unwrap();
    let found = library(&world);
    assert_eq!(held(named(&found, "steam:1001")), ["all!"]);
}

/// Where an own game was added from, as its entry says it; a Steam game and
/// an entry without a word have none.
#[test]
fn test_an_own_game_says_where_it_was_added_from() {
    covers!("F-SES-11");
    let world = World::new();
    let steam = world.host_steam().app(1001, "Zeta Game");
    let mut config = ["schema = 1\n".to_owned(), sandbox("all", 47000, "")].concat();
    let sources = ["heroic", "lutris", "scan", "manual", "desktop-steam", ""];
    for source in sources {
        config += &own(&world, &format!("game-{source}x"), "Demo Racer");
        if !source.is_empty() {
            config += &format!("source = \"{source}\"\n");
        }
    }
    world.config(&config);
    let found = library(&world);
    let origin = |id: &str| {
        let game = serde_json::to_value(named(&found, id)).unwrap();
        game.get("origin").map(|o| o.as_str().unwrap().to_owned())
    };
    for source in sources {
        let want = Some(source.to_owned()).filter(|s| !s.is_empty());
        assert_eq!(origin(&format!("game-{source}x")), want, "{source:?}");
    }
    assert_eq!(origin("steam:1001"), None);
    drop(steam);
}

/// What the manifest does not say is absent, never zero, and no start goes
/// into a game it does not call installed; a library that is
/// not there and an own game without its target cost themselves only.
#[test]
fn test_unknown_is_absent_and_a_missing_drive_costs_its_games() {
    covers!("F-SES-11");
    let world = World::new();
    let steam = world
        .host_steam()
        .library("second")
        .app(1001, "Example Game")
        .app(1002, "Demo Racer");
    let manifest = |appid: u32, rest: &str| {
        let name = if appid == 1001 {
            "Example Game"
        } else {
            "Demo Racer"
        };
        fs::write(
            steam
                .steam()
                .join(format!("steamapps/appmanifest_{appid}.acf")),
            format!(
                "\"AppState\"\n{{\n\t\"name\" \"{name}\"\n\t\"installdir\" \"{name}\"\n{rest}}}\n"
            ),
        )
        .unwrap();
    };
    manifest(1001, "\t\"SizeOnDisk\" \"0\"\n");
    manifest(1002, "\t\"StateFlags\" \"1026\"\n");
    fs::remove_dir_all(steam.library_path("second")).unwrap();
    let gone = own(&world, "gone-game", "Gone Game");
    fs::remove_dir_all(world.root().join("games/gone-game")).unwrap();
    world.config(
        &[
            "schema = 1\n".to_owned(),
            sandbox("stream-a", 47000, ""),
            own(&world, "example-game", "Own Game"),
            gone,
        ]
        .concat(),
    );
    let found = library(&world);
    let ids: Vec<&str> = found.games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["steam:1002", "steam:1001", "example-game"]);
    let unknown = named(&found, "steam:1001");
    assert_eq!((unknown.size_bytes, unknown.update), (None, None));
    assert_eq!(held(unknown), ["stream-a"]);
    assert_eq!(held(named(&found, "steam:1002")), ["stream-a"]);
    let json = serde_json::to_value(unknown).unwrap();
    assert!(json.get("size_bytes").is_none() && json.get("update").is_none());
    assert_eq!(
        named(&found, "steam:1002").update,
        Some(LibraryUpdate::Running)
    );
}

/// The library and the games list judge a missing start file as a session
/// start does: gone is gone, a folder that cannot be looked at is not.
#[test]
fn test_only_a_file_that_is_certainly_gone_counts_as_missing() {
    covers!("F-SES-11", "F-GAM-15", "R-GAM-03");
    let world = World::new();
    let config = [
        "schema = 1\n".to_owned(),
        sandbox("stream-a", 47000, "steam = false\n"),
        own(&world, "example-game", "Example Game"),
        own(&world, "gone-game", "Gone Game"),
        own(&world, "locked-game", "Locked Game"),
        own(&world, "odd-game", "Odd Game"),
        "\n[[game]]\nid = \"image-game\"\nname = \"Image Game\"\nkind = \"native\"\n\
         target = \"/usr/bin/not-there\"\nprefix_mode = \"none\"\n"
            .to_owned(),
    ]
    .concat();
    world.config(&config);
    let at = |id: &str| world.root().join("games").join(id);
    fs::remove_file(at("gone-game").join("run.sh")).unwrap();
    // A file where the folder was.
    fs::remove_dir_all(at("odd-game")).unwrap();
    fs::write(at("odd-game"), "").unwrap();
    let shut = Chmod::set(&at("locked-game"), 0o000);
    let ids: Vec<String> = library(&world).games.into_iter().map(|g| g.id).collect();
    assert_eq!(ids, ["example-game", "image-game", "locked-game"]);
    let listed = games::list(&world.ctx(), Caller::Local).unwrap();
    drop(shut);
    let missing: Vec<(&str, bool, &str)> = listed
        .games
        .iter()
        .map(|g| {
            let a = &g.appears_in[0];
            let missing = a.status == EntryStatus::PathMissing;
            (g.id.as_str(), missing, a.left_out.as_str())
        })
        .collect();
    let why = "not installed on the host; a drive mounted later counts from the next session start";
    assert_eq!(
        missing,
        [
            ("example-game", false, ""),
            ("gone-game", true, why),
            ("locked-game", false, ""),
            ("odd-game", true, why),
            ("image-game", false, ""),
        ]
    );
}

/// The cost of one query with 500 Steam games and 50 own ones; printed
/// with `--nocapture`.
#[test]
fn test_cost_of_a_large_library() {
    covers!("F-SES-11");
    let world = World::new();
    let mut steam = world.host_steam();
    for i in 0..500 {
        steam = steam.app(10_000 + i, &format!("Demo Game {i}"));
    }
    let mut config = "schema = 1\n".to_owned();
    config += &sandbox("stream-a", 47000, "");
    config += &sandbox("stream-b", 47300, "");
    for i in 0..50 {
        config += &own(&world, &format!("own-game-{i}"), &format!("Own Game {i}"));
    }
    world.config(&config);
    let ctx = world.ctx();
    let start = Instant::now();
    let found = play::library(&ctx, Caller::Local).unwrap();
    let took = start.elapsed();
    let bytes = serde_json::to_vec(&found).unwrap().len();
    println!("library of 550 games: {took:?}, {bytes} bytes");
    assert_eq!(found.games.len(), 550);
    drop(steam);
}

//! A game that runs with a compat tool which is not there: the tool first.
//! Steam crashes when one new install brings Proton and its runtime along.

use std::fs;

use podstage_core::ops::steam::run::Worked;
use podstage_proto::api::SteamAction;
use podstage_testkit::covers;
use podstage_testkit::steam_cache::{App, Cache, Package};

use super::yard::*;

const PROTON: u32 = 2001;
const RUNTIME: u32 = 2010;

/// The mapping of the sandbox: `lines` of app id and tool.
fn mapped(y: &Yard, lines: &[(u32, &str)]) {
    Cache::new()
        .package(Package::new(5, &[RACER, TILES]))
        .app(App::game(RACER, "Demo Racer", "Demo Racer"))
        .app(App::game(TILES, "Tiles & Co", "Tiles").os("windows,linux"))
        .tool(
            "proton_demo",
            App::kind(PROTON, "Proton Demo", "Tool").dir("Proton - Demo"),
            Some(RUNTIME),
        )
        .tool(
            "runtime_demo",
            App::kind(RUNTIME, "Runtime", "Tool").dir("SteamLinuxRuntime_demo"),
            None,
        )
        .write(&y.home());
    let tools: String = lines
        .iter()
        .map(|(id, tool)| format!("\"{id}\" {{ \"name\" \"{tool}\" }}\n"))
        .collect();
    let file = y.home().join(".local/share/Steam/config/config.vdf");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let text = format!(
        "\"InstallConfigStore\" {{ \"Software\" {{ \"Valve\" {{ \"Steam\" {{\n\
         \"CompatToolMapping\" {{\n{tools}}}\n}} }} }} }}\n"
    );
    fs::write(file, text).unwrap();
}

/// At `secs` of Steam's start `run` these manifests are there, and no other.
fn asked(y: &Yard, run: u32, there: &'static [u32]) {
    let to = y.steamapps.clone();
    y.steam(run, 5, move || {
        let all = [RACER, TILES, PROTON, RUNTIME];
        let found: Vec<u32> = all
            .into_iter()
            .filter(|id| read_manifest(&to, *id).is_some())
            .collect();
        assert_eq!(found, there, "start {run}");
    });
}

fn loads_proton(y: &Yard, run: u32) {
    let to = y.steamapps.clone();
    y.steam(run, 10, move || {
        manifest(&to, RUNTIME, "SteamLinuxRuntime_demo", 1026, "")
    });
    y.loads(run, 20, RUNTIME, "SteamLinuxRuntime_demo");
    y.loads(run, 40, PROTON, "Proton - Demo");
}

#[test]
fn test_a_missing_proton_has_a_start_of_its_own() {
    covers!("F-STM-03");
    let y = shared(35900);
    mapped(&y, &[(0, "proton_demo")]);
    y.order(SteamAction::Install, RACER);
    asked(&y, 1, &[PROTON]);
    loads_proton(&y, 1);
    asked(&y, 2, &[RACER, PROTON, RUNTIME]);
    y.loads(2, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
    assert_eq!(y.runs(), 2);
    assert!(y.steamapps.join("common/Demo Racer/game.bin").exists());
}

/// A game for Linux needs the tool only when it is mapped to it, and a tool
/// that is there is not asked for.
#[test]
fn test_a_tool_is_asked_for_only_when_the_game_needs_it() {
    covers!("F-STM-03");
    let y = shared(36000);
    mapped(&y, &[(0, "proton_demo")]);
    y.order(SteamAction::Install, TILES);
    asked(&y, 1, &[TILES]);
    y.loads(1, 20, TILES, "Tiles");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 1);

    let y = shared(36000);
    mapped(&y, &[(0, ""), (TILES, "proton_demo")]);
    y.order(SteamAction::Install, TILES);
    asked(&y, 1, &[PROTON]);
    loads_proton(&y, 1);
    y.loads(2, 20, TILES, "Tiles");
    y.loads(3, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    y.order(SteamAction::Install, RACER);
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 3);
}

/// The game is not asked for without its tool.
#[test]
fn test_a_tool_steam_never_loads_fails_the_order() {
    covers!("F-STM-03");
    let y = shared(36100);
    mapped(&y, &[(0, "proton_demo")]);
    y.order(SteamAction::Install, RACER);
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 1);
    assert!(y.orders()[0].why.is_some());
    assert!(read_manifest(&y.steamapps, RACER).is_none());
}

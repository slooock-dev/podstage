//! An update of a game of the desktop's Steam that takes more than one run,
//! and the compat tools it is judged by.

use std::fs;
use std::path::Path;

use podstage_core::ops::steam::run::Worked;
use podstage_core::sandbox::compat;
use podstage_proto::api::{SteamAction, SteamOrderState, SteamWait};
use podstage_testkit::{covers, steam_cache as cache};

use super::desktop::*;
use super::yard::*;

fn build(d: &Desk) -> String {
    field(&d.says(), "buildid").unwrap()
}

/// In the first run the order marks the desktop's manifest itself. In the
/// second that flag is no word of Steam's that nothing newer is known.
#[test]
fn test_the_build_an_order_waits_for_survives_a_run() {
    covers!("F-STM-03");
    let d = desk(41900);
    d.y.order(SteamAction::Update, RACER);
    let procs = d.y.s.procs.clone();
    let desktop = d.y.ctx().paths.home.clone().unwrap();
    d.y.steam(1, 10, move || open(&procs, &desktop));
    assert_eq!(d.y.work().unwrap(), Worked::Waits(SteamWait::DesktopSteam));
    d.y.s.procs.remove(3002);
    let (home, again) = (d.y.steamapps.clone(), d.y.steamapps.clone());
    d.y.steam(2, 10, move || {
        manifest(&home, RACER, "Demo Racer", 4, &built(10, ""));
    });
    d.y.steam(2, 80, move || steam_wrote(&again, 12));
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    assert_eq!((d.files(), build(&d)), ("build 12".into(), "12".into()));
}

/// The network was away, and the user asks again.
#[test]
fn test_what_a_failed_update_loaded_is_there_for_the_next_order() {
    covers!("F-STM-03");
    let d = desk(42900);
    d.y.order(SteamAction::Update, RACER);
    let home = d.y.steamapps.clone();
    let half = home.join(format!("downloading/{RACER}/part"));
    let part = half.clone();
    d.y.steam(1, 10, move || {
        manifest(&home, RACER, "Demo Racer", 1030, &built(10, ""));
        fs::create_dir_all(part.parent().unwrap()).unwrap();
        fs::write(&part, "half").unwrap();
    });
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders()[0].state, SteamOrderState::Failed);
    d.y.order(SteamAction::Update, RACER);
    let home = d.y.steamapps.clone();
    d.y.steam(2, 10, move || {
        assert!(half.exists(), "what was loaded is there");
        steam_wrote(&home, 12);
    });
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    assert_eq!(build(&d), "12");
}

/// The developer went back from the build the desktop's Steam waited for.
#[test]
fn test_an_update_to_another_build_than_the_awaited_is_done() {
    covers!("F-STM-03");
    let d = desk(43500);
    let waits = "\t\"TargetBuildID\"\t\t\"12\"\n";
    manifest(&d.at, RACER, "Demo Racer", 6, &built(10, waits));
    knows(&d.y.home(), &[RACER, TILES], 10);
    d.y.order(SteamAction::Update, RACER);
    let home = d.y.steamapps.clone();
    d.y.steam(1, 20, move || steam_wrote(&home, 11));
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    assert_eq!((d.files(), build(&d)), ("build 11".into(), "11".into()));
}

fn tool(steam: &Path, name: &str) {
    let folder = steam.join("compatibilitytools.d").join(name);
    fs::create_dir_all(&folder).unwrap();
    let text = format!("\"compatibilitytools\" {{ \"compat_tools\" {{ \"{name}\" {{ }} }} }}");
    fs::write(folder.join("compatibilitytool.vdf"), text).unwrap();
}

/// The user deleted the Proton the sandbox runs the game with: its Steam
/// has none then, and would remove the files for Windows.
#[test]
fn test_a_tool_that_is_gone_is_none() {
    covers!("F-STM-01");
    let d = desk(43600);
    let steam = d.at.parent().unwrap();
    let home = d.y.steamapps.parent().unwrap();
    tool(steam, "Tool-1");
    maps(steam, "Tool-1", "");
    maps(home, "Tool-1", "");
    assert!(!d.game(RACER).updatable, "no link to it yet");
    let links = home.join("compatibilitytools.d");
    fs::create_dir_all(&links).unwrap();
    let gone = steam.join("compatibilitytools.d/Tool-1");
    std::os::unix::fs::symlink(&gone, links.join("Tool-1")).unwrap();
    assert!(d.game(RACER).updatable);
    d.y.order(SteamAction::Update, RACER);
    fs::remove_dir_all(&gone).unwrap();
    assert!(!d.game(RACER).updatable, "its link leads nowhere");
    let before = d.says();
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders()[0].state, SteamOrderState::Failed);
    assert_eq!((d.says(), d.y.runs()), (before, 0));
}

/// The run's Steam goes by the desktop's choice of today, and so does what
/// decides whether there is a run.
#[test]
fn test_an_order_is_judged_by_the_tools_its_run_has() {
    covers!("F-STM-01");
    let d = desk(43700);
    let both = cache::App::game(RACER, "Demo Racer", "Demo Racer").os("windows,linux");
    cache::Cache::new()
        .package(cache::Package::new(5, &[RACER]))
        .app(both.build("public", 12))
        .write(&d.y.home());
    let steam = d.at.parent().unwrap();
    maps(steam, "proton_x", "");
    compat::mirror(d.y.ctx(), &d.y.home()).unwrap();
    d.y.order(SteamAction::Update, RACER);
    maps(steam, "proton_x", "proton_9");
    let home = d.y.steamapps.clone();
    d.y.steam(1, 20, move || steam_wrote(&home, 12));
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    assert_eq!(build(&d), "12");
    let own = compat::mapped_tools(&d.y.home()).unwrap();
    assert_eq!(own.get(&RACER).map(String::as_str), Some("proton_9"));
}

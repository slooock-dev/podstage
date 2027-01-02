//! When an update of a game of the desktop's Steam counts as done, and what
//! its manifest then says: Steam's own word comes in steps.

use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::time::{Duration, UNIX_EPOCH};

use podstage_core::ops::steam::run::Worked;
use podstage_proto::api::{LibraryUpdate, SteamAction, SteamOrderState, SteamWait};
use podstage_testkit::{covers, steam_cache as cache};

use super::desktop::*;
use super::yard::*;

const WAITS: &str = "\t\"TargetBuildID\"\t\t\"12\"\n";

fn flags(d: &Desk) -> String {
    field(&d.says(), "StateFlags").unwrap()
}

fn build(d: &Desk) -> String {
    field(&d.says(), "buildid").unwrap()
}

/// Until it signed in Steam goes by what it knew at its last start, and
/// takes the old build for the newest.
#[test]
fn test_an_update_is_done_with_the_build_that_waited() {
    covers!("F-STM-03");
    let d = desk(37300);
    manifest(&d.at, RACER, "Demo Racer", 6, &built(10, WAITS));
    knows(&d.y.home(), &[RACER, TILES], 10);
    d.y.order(SteamAction::Update, RACER);
    let home = d.y.steamapps.clone();
    d.y.steam(1, 10, move || {
        manifest(&home, RACER, "Demo Racer", 4, &built(10, ""));
    });
    let (home, at) = (d.y.steamapps.clone(), d.at.clone());
    d.y.steam(1, 80, move || {
        let desktop = read_manifest(&at, RACER).unwrap();
        assert_eq!(field(&desktop, "StateFlags").unwrap(), "6", "{desktop}");
        steam_wrote(&home, 12);
    });
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    assert_eq!((d.files(), build(&d)), ("build 12".into(), "12".into()));
}

/// Steam also asks for an update without a newer build: it may take it back
/// or find one seconds after it said that there is none.
#[test]
fn test_an_update_without_a_newer_build_is_done_once_it_stays_clear() {
    covers!("F-STM-03");
    let same = "\t\"TargetBuildID\"\t\t\"10\"\n\t\"ScheduledAutoUpdate\"\t\t\"1893456000\"\n";
    for (base, found) in [(37400, false), (37500, true)] {
        let d = desk(base);
        manifest(&d.at, RACER, "Demo Racer", 6, &built(10, same));
        knows(&d.y.home(), &[RACER, TILES], 10);
        d.y.order(SteamAction::Update, RACER);
        let home = d.y.steamapps.clone();
        d.y.steam(1, 10, move || {
            manifest(&home, RACER, "Demo Racer", 4, &built(10, ""));
        });
        if found {
            let (home, again) = (d.y.steamapps.clone(), d.y.steamapps.clone());
            d.y.steam(1, 20, move || {
                manifest(&home, RACER, "Demo Racer", 1030, &built(10, WAITS));
            });
            d.y.steam(1, 60, move || steam_wrote(&again, 12));
        }
        assert_eq!(d.y.work().unwrap(), Worked::Done);
        assert_eq!(d.y.orders(), []);
        assert_eq!(flags(&d), "4");
        assert_eq!(build(&d), if found { "12" } else { "10" });
        assert!(!d.says().contains("ScheduledAutoUpdate"), "{}", d.says());
    }
}

/// Steam checks or repairs files it has in place already.
#[test]
fn test_an_update_steam_still_checks_is_not_done() {
    covers!("F-STM-03");
    let d = desk(37600);
    d.y.order(SteamAction::Update, RACER);
    let (home, again) = (d.y.steamapps.clone(), d.y.steamapps.clone());
    d.y.steam(1, 20, move || {
        manifest(&home, RACER, "Demo Racer", 36, &built(12, ""));
    });
    d.y.steam(1, 40, move || steam_wrote(&again, 12));
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    assert_eq!((flags(&d), build(&d)), ("4".into(), "12".into()));
}

/// From its own folder into the desktop's Steam copies, and says nothing
/// while it does.
#[test]
fn test_a_large_file_on_its_way_is_work() {
    covers!("F-STM-03");
    let d = desk(37700);
    d.y.order(SteamAction::Update, RACER);
    for step in 1..=5 {
        let file = d.at.join("common/Demo Racer/game.bin");
        d.y.steam(1, step * 90, move || {
            let at = UNIX_EPOCH + Duration::from_secs(step);
            File::options()
                .write(true)
                .open(&file)
                .and_then(|f| f.set_modified(at))
                .unwrap();
        });
    }
    let home = d.y.steamapps.clone();
    d.y.steam(1, 500, move || steam_wrote(&home, 12));
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    assert_eq!(build(&d), "12");
}

/// The client reads its manifests before it has a helper, and writes them
/// after the last one is gone.
#[test]
fn test_the_desktops_client_alone_is_an_open_steam() {
    covers!("F-STM-04");
    let d = desk(37900);
    d.y.order(SteamAction::Update, RACER);
    let before = d.says();
    let user = d.y.ctx().paths.home.clone().unwrap();
    let procs = &d.y.s.procs;
    procs
        .add_complete(3002, "steam")
        .home(user.to_str().unwrap());
    assert_eq!(d.y.work().unwrap(), Worked::Waits(SteamWait::DesktopSteam));
    assert_eq!((d.says(), d.y.runs()), (before, 0));
    // One that ended has nothing in its hands.
    procs.remove(3002);
    procs.add_complete(3003, "steam").state(b'Z');
    let home = d.y.steamapps.clone();
    d.y.steam(1, 20, move || steam_wrote(&home, 12));
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(build(&d), "12");
}

/// The order waited, and the desktop's Steam did it meanwhile.
#[test]
fn test_an_update_another_steam_did_needs_no_run() {
    covers!("F-STM-03");
    let d = desk(39500);
    d.y.order(SteamAction::Update, RACER);
    manifest(&d.at, RACER, "Demo Racer", 4, &built(12, KEPT));
    let before = d.says();
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!((d.y.orders(), d.y.runs()), (vec![], 0));
    assert_eq!(d.says(), before);
}

/// What changes for the sandbox while Steam works is for the next order:
/// the files are new, and the desktop's manifest has to say it.
#[test]
fn test_a_change_during_the_run_still_tells_the_desktop() {
    covers!("F-STM-03");
    let d = desk(39700);
    d.y.order(SteamAction::Update, RACER);
    let (y, home) = (d.y.clone(), d.y.steamapps.clone());
    d.y.steam(1, 20, move || {
        y.s.config("steam = true", "steam = true");
        fs::write(
            y.home().join(".local/share/Steam/appcache/packageinfo.vdf"),
            "x",
        )
        .unwrap();
        steam_wrote(&home, 12);
    });
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders(), []);
    assert_eq!(build(&d), "12");
}

/// Steam tries the other games that wait as well, and gives them up over
/// the library it cannot write, with a reason or without one. No session is
/// to find them paused, but for one the user paused.
#[test]
fn test_what_steam_gave_up_beside_an_order_waits_again() {
    covers!("F-STM-03");
    for (base, flags, result, by_user) in [
        (39800, 518, 5, false),
        (44400, 534, 0, false),
        (44500, 518, 0, true),
    ] {
        let d = desk(base);
        install(&d.at, TILES, "Tiles");
        manifest(&d.at, TILES, "Tiles", 6, &built(10, ""));
        fs::create_dir_all(d.y.steamapps.join("common")).unwrap();
        symlink(
            d.at.join("common/Tiles"),
            d.y.steamapps.join("common/Tiles"),
        )
        .unwrap();
        let before = if by_user { flags } else { 6 };
        manifest(&d.y.steamapps, TILES, "Tiles", before, &built(10, ""));
        d.y.order(SteamAction::Update, RACER);
        let home = d.y.steamapps.clone();
        d.y.steam(1, 20, move || {
            let failed = format!("\t\"UpdateResult\"\t\t\"{result}\"\n");
            manifest(&home, TILES, "Tiles", flags, &built(10, &failed));
            let part = home.join(format!("downloading/{TILES}/part"));
            fs::create_dir_all(part.parent().unwrap()).unwrap();
            fs::write(part, "x").unwrap();
            steam_wrote(&home, 12);
        });
        assert_eq!(d.y.work().unwrap(), Worked::Done);
        let tiles = read_manifest(&d.y.steamapps, TILES).unwrap();
        let now = field(&tiles, "StateFlags").unwrap();
        if by_user {
            assert_eq!(now, "518", "{tiles}");
            continue;
        }
        assert_eq!(now, "6", "{tiles}");
        assert!(!tiles.contains("UpdateResult"), "{tiles}");
        // Not at once, or every run would load it again for nothing.
        let at: u64 = field(&tiles, "ScheduledAutoUpdate")
            .unwrap()
            .parse()
            .unwrap();
        let now = d.y.ctx().clock.now().duration_since(UNIX_EPOCH).unwrap();
        let wait = at - now.as_secs();
        assert!((23 * 3600..=24 * 3600).contains(&wait), "{wait}");
        assert!(!d.y.steamapps.join(format!("downloading/{TILES}")).exists());
    }
}

/// Steam loads the files it would install itself: Proton on one side alone
/// would swap the build for Windows for the one for Linux.
#[test]
fn test_a_game_for_both_systems_needs_the_same_one_on_both_sides() {
    covers!("F-STM-01");
    let d = desk(39900);
    let both = cache::App::game(RACER, "Demo Racer", "Demo Racer").os("windows,linux");
    cache::Cache::new()
        .package(cache::Package::new(5, &[RACER]))
        .app(both.build("public", 12))
        .write(&d.y.home());
    let (desktop, home) = (d.at.parent().unwrap(), d.y.steamapps.parent().unwrap());
    assert!(d.game(RACER).updatable, "without Proton on either side");
    for (theirs, own, same) in [
        ("proton_9", "", false),
        ("", "proton_9", false),
        ("proton_9", "proton_10", true),
        ("", "SteamLinuxRuntime_sniper", true),
    ] {
        maps(desktop, "proton_x", theirs);
        maps(home, "proton_x", own);
        let racer = d.game(RACER);
        assert_eq!(racer.update, Some(LibraryUpdate::Waiting));
        assert_eq!(racer.updatable, same, "{theirs:?} and {own:?}");
    }
    // The choice may change until the order's turn comes.
    d.y.order(SteamAction::Update, RACER);
    maps(desktop, "proton_x", "proton_9");
    let before = d.says();
    assert_eq!(d.y.work().unwrap(), Worked::Done);
    assert_eq!(d.y.orders()[0].state, SteamOrderState::Failed);
    assert_eq!((d.says(), d.y.runs()), (before, 0));
}

/// Without Proton Steam removes the files of a game for Windows alone: they
/// are for another system then.
#[test]
fn test_a_game_for_windows_needs_proton_in_the_sandbox() {
    covers!("F-STM-01");
    let d = desk(40400);
    let home = d.y.steamapps.parent().unwrap();
    for (all, tool, same) in [
        ("proton_x", "", true),
        ("", "proton_9", true),
        ("", "", false),
    ] {
        maps(home, all, tool);
        assert_eq!(d.game(RACER).updatable, same, "{all:?} and {tool:?}");
    }
    fs::remove_file(home.join("config/config.vdf")).unwrap();
    assert!(!d.game(RACER).updatable, "no word on it");
}

/// No run writes through a link in the desktop's library.
#[test]
fn test_a_game_folder_that_is_a_link_is_not_updated() {
    covers!("F-STM-01");
    let d = desk(40100);
    let (folder, moved) = (d.at.join("common/Demo Racer"), d.at.join("moved"));
    fs::rename(&folder, &moved).unwrap();
    symlink(&moved, &folder).unwrap();
    assert!(!d.game(RACER).updatable);
}

/// Neither the time Steam put an update off to nor a pause the user set in
/// a session holds an order, whose game it is.
#[test]
fn test_an_ordered_update_of_an_own_game_is_not_put_off() {
    covers!("F-STM-03");
    for (base, flags) in [(40300, 6), (44800, 518)] {
        let y = shared(base);
        install(&y.steamapps, RACER, "Demo Racer");
        fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
        let later = "\t\"ScheduledAutoUpdate\"\t\t\"1893456000\"\n";
        manifest(&y.steamapps, RACER, "Demo Racer", flags, later);
        y.order(SteamAction::Update, RACER);
        let to = y.steamapps.clone();
        y.steam(1, 5, move || {
            let asked = read_manifest(&to, RACER).unwrap();
            assert!(!asked.contains("ScheduledAutoUpdate"), "{asked}");
            assert_eq!(field(&asked, "StateFlags").unwrap(), "6");
        });
        y.loads(1, 20, RACER, "Demo Racer");
        assert_eq!(y.work().unwrap(), Worked::Done);
        assert_eq!(y.orders(), []);
    }
}

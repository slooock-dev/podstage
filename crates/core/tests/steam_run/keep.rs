//! An order takes away what it loaded, never a finished game: a session in
//! between may have completed the install, and games share folders.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use podstage_core::ops::steam as ops;
use podstage_core::ops::steam::run::Worked;
use podstage_core::steam::installed::Steamapps;
use podstage_core::steam::orders;
use podstage_core::steam::shared::Place;
use podstage_proto::Code;
use podstage_proto::api::{SteamAction, SteamOrderState};
use podstage_testkit::covers;

use super::yard::*;

/// An install order a run has asked Steam for, and that waits again.
fn begun(y: &Yard, appid: u32) {
    y.order(SteamAction::Install, appid);
    orders::change(y.ctx(), appid, SteamAction::Install, |o| o.begun = true).unwrap();
}

fn assert_whole(steamapps: &Path, appid: u32, dir: &str) {
    assert!(steamapps.join("common").join(dir).join("game.bin").exists());
    let kept = read_manifest(steamapps, appid).expect("the manifest is gone");
    assert!(kept.contains("SizeOnDisk"), "written over: {kept}");
}

/// What the failed order says itself: open Steam in the stream. There the
/// game gets installed, and the line is taken off the list.
#[test]
fn test_taking_a_failed_install_off_the_list_keeps_the_game_installed_since() {
    covers!("F-STM-03");
    let y = at_home(60200);
    y.order(SteamAction::Install, RACER);
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders()[0].state, SteamOrderState::Failed);
    install(&y.steamapps, RACER, "Demo Racer");
    assert_eq!(ops::cancel(y.ctx(), RACER).unwrap().orders, []);
    assert_eq!(y.orders(), [], "there is nothing left to take away");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_whole(&y.steamapps, RACER, "Demo Racer");
}

#[test]
fn test_a_cancel_keeps_the_game_a_session_installed_meanwhile() {
    covers!("F-STM-03");
    let y = at_home(60300);
    begun(&y, RACER);
    install(&y.steamapps, RACER, "Demo Racer");
    ops::cancel(y.ctx(), RACER).unwrap();
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_whole(&y.steamapps, RACER, "Demo Racer");
    assert_eq!(y.orders(), []);
}

/// Cancelled first, finished by a session then: the last look is right
/// before the files would go. The same for a game an update waits for or
/// runs, and for a manifest that does not read.
#[test]
fn test_a_cancelled_install_takes_no_installed_game() {
    covers!("F-STM-03");
    for (n, flags) in [(0, 4), (1, 6), (2, 1030), (3, 1542)] {
        let y = shared(60400 + n * 20);
        begun(&y, RACER);
        orders::change(y.ctx(), RACER, SteamAction::Install, |o| o.dropped = true).unwrap();
        install(&y.steamapps, RACER, "Demo Racer");
        manifest(
            &y.steamapps,
            RACER,
            "Demo Racer",
            flags,
            "\t\"SizeOnDisk\"\t\t\"1\"\n",
        );
        assert_eq!(y.work().unwrap(), Worked::Done);
        assert_whole(&y.steamapps, RACER, "Demo Racer");
        assert_eq!(y.orders(), [], "flags {flags}");
    }
    let y = shared(60480);
    begun(&y, RACER);
    orders::change(y.ctx(), RACER, SteamAction::Install, |o| o.dropped = true).unwrap();
    install(&y.steamapps, RACER, "Demo Racer");
    fs::write(y.steamapps.join(format!("appmanifest_{RACER}.acf")), "\"A").unwrap();
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert!(y.steamapps.join("common/Demo Racer/game.bin").exists());
    assert_eq!(y.orders(), []);
}

/// Without a cancel the order is done: Steam is not asked again, and the
/// sandbox's selection gets the game as after a run.
#[test]
fn test_an_install_a_session_finished_is_done_without_a_run() {
    covers!("F-STM-03");
    let y = at_home(60500);
    begun(&y, RACER);
    install(&y.steamapps, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!((y.runs(), y.orders()), (0, vec![]));
    assert_whole(&y.steamapps, RACER, "Demo Racer");

    let y = shared(60600);
    y.s.config("steam = true\napps = [7]", "steam = true\napps = [7]");
    begun(&y, RACER);
    install(&y.steamapps, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!((y.runs(), y.orders()), (0, vec![]));
    let cfg = podstage_core::config::load(y.ctx()).unwrap();
    assert_eq!(cfg.sandboxes[0].apps, [7, RACER]);
}

/// Installed with an update waiting is installed: the update is asked for
/// as one. A manifest whose folder somebody deleted is no game.
#[test]
fn test_an_install_of_an_installed_game_is_refused() {
    covers!("F-STM-01");
    let y = shared(60700);
    install(&y.steamapps, RACER, "Demo Racer");
    for flags in [4, 6, 1030] {
        manifest(&y.steamapps, RACER, "Demo Racer", flags, "");
        let e = ops::order(y.ctx(), &ask(SteamAction::Install, RACER)).unwrap_err();
        assert_eq!((e.code, y.orders()), (Code::Invalid, vec![]), "{flags}");
    }
    fs::remove_dir_all(y.steamapps.join("common/Demo Racer")).unwrap();
    y.order(SteamAction::Install, RACER);
}

/// The next install takes back what Steam was asked for and did not begin,
/// not a game that came since.
#[test]
fn test_the_next_install_leaves_a_failed_one_that_got_installed() {
    covers!("F-STM-03");
    for (n, flags) in [(0, 4), (1, 6)] {
        let y = at_home(60800 + n * 20);
        y.order(SteamAction::Install, RACER);
        y.work().unwrap();
        install(&y.steamapps, RACER, "Demo Racer");
        manifest(
            &y.steamapps,
            RACER,
            "Demo Racer",
            flags,
            "\t\"SizeOnDisk\"\t\t\"1\"\n",
        );
        y.order(SteamAction::Install, TILES);
        y.loads(2, 20, TILES, "Tiles");
        y.work().unwrap();
        assert_whole(&y.steamapps, RACER, "Demo Racer");
        assert_whole(&y.steamapps, TILES, "Tiles");
    }
}

/// Some games install into the folder of another one.
#[test]
fn test_a_remove_leaves_the_folder_another_game_uses() {
    covers!("F-STM-03");
    let y = shared(60900);
    install(&y.steamapps, RACER, "Demo Racer");
    manifest(&y.steamapps, 1900, "demo racer/", 4, "");
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    y.order(SteamAction::Remove, RACER);
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
    assert!(read_manifest(&y.steamapps, RACER).is_none());
    assert!(y.steamapps.join("common/Demo Racer/game.bin").exists());

    // The last one that names it takes it along.
    let at = Steamapps::of(
        &Place::Shared(y.steamapps.parent().unwrap().into()),
        &y.home(),
    );
    at.remove(1900, "Demo Racer").unwrap();
    assert!(!y.steamapps.join("common/Demo Racer").exists());
}

#[test]
fn test_an_install_into_the_folder_of_another_game_is_refused() {
    covers!("F-STM-01", "F-STM-03");
    let y = shared(61000);
    install(&y.steamapps, 1900, "demo racer");
    let e = ops::order(y.ctx(), &ask(SteamAction::Install, RACER)).unwrap_err();
    assert_eq!((e.code, y.orders()), (Code::Invalid, vec![]));
    assert!(e.detail.contains("folder"), "{}", e.detail);

    // It came after the order: the run asks Steam for nothing.
    let y = shared(61100);
    y.order(SteamAction::Install, RACER);
    install(&y.steamapps, 1900, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 0);
    let why = y.orders()[0].why.clone().unwrap();
    assert!(why.starts_with("Another game uses"), "{why}");
    ops::cancel(y.ctx(), RACER).unwrap();
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_whole(&y.steamapps, 1900, "Demo Racer");
}

/// The manifest is gone, the folder is not: the order knows its name.
#[test]
fn test_a_remove_that_failed_is_taken_up_again() {
    covers!("F-STM-03");
    let y = shared(61200);
    install(&y.steamapps, RACER, "Demo Racer");
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    let common = y.steamapps.join("common");
    let rights = |mode| fs::set_permissions(&common, fs::Permissions::from_mode(mode)).unwrap();
    y.order(SteamAction::Remove, RACER);
    rights(0o555);
    y.work().unwrap();
    rights(0o755);
    assert_eq!(y.orders()[0].state, SteamOrderState::Failed);
    assert!(read_manifest(&y.steamapps, RACER).is_none());
    y.order(SteamAction::Remove, RACER);
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
    assert!(!common.join("Demo Racer").exists());
    let e = ops::order(y.ctx(), &ask(SteamAction::Remove, RACER)).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "nothing is left of it");
}

/// What is loaded already needs no room any more.
#[test]
fn test_trying_again_counts_what_is_loaded() {
    covers!("F-STM-01");
    use podstage_testkit::steam_cache::{App, Cache, Depot, Package};
    let y = shared(61300);
    let mut huge = App::game(TILES, "Tiles & Co", "Tiles");
    for n in 0..4000 {
        huge = huge.depot(Depot::new(100 + n).size(u32::MAX));
    }
    Cache::new()
        .package(Package::new(5, &[TILES]))
        .app(huge)
        .write(&y.home());
    let needs = || {
        let e = ops::order(y.ctx(), &ask(SteamAction::Install, TILES)).unwrap_err();
        e.extra.get("need_bytes").unwrap().as_u64().unwrap()
    };
    let whole = needs();
    manifest(&y.steamapps, TILES, "Tiles", 1026, "");
    let half = y.steamapps.join(format!("downloading/{TILES}"));
    fs::create_dir_all(&half).unwrap();
    fs::write(half.join("part"), vec![1; 1 << 20]).unwrap();
    let at = Steamapps::of(
        &Place::Shared(y.steamapps.parent().unwrap().into()),
        &y.home(),
    );
    let loaded = at.loaded(TILES);
    assert!(loaded >= 1 << 20);
    assert_eq!(needs(), whole - loaded);
}

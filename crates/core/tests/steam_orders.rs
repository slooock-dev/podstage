//! The orders' file and the writes at the place of Steam's games: what an
//! order leaves for the next one, and what a planted link or a cut run does.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::steam::installed::{self, Steamapps};
use podstage_core::steam::orders::{self, Order};
use podstage_core::steam::shared::Place;
use podstage_proto::api::{SteamAction, SteamOrderState};
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;

use crate::steam_fixture::Fixture;

fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

fn order(action: SteamAction, appid: u32) -> Order {
    Order::new(action, &sid("stream-a"), appid, "Demo Racer", "Demo Racer")
}

const STEAMAPPS: &str = ".local/share/Steam/steamapps";

fn steamapps(home: &Path) -> PathBuf {
    home.join(STEAMAPPS)
}

fn of_home(home: &Path) -> Steamapps {
    Steamapps::of(&Place::Home, home)
}

fn manifest(home: &Path, appid: u32, installdir: &str, flags: u32) {
    fs::create_dir_all(steamapps(home)).unwrap();
    fs::write(
        steamapps(home).join(format!("appmanifest_{appid}.acf")),
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{installdir}\"\n\
             \t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{installdir}\"\n\
             \t\"SizeOnDisk\"\t\t\"1000\"\n\t\"BytesToStage\"\t\t\"5000\"\n}}\n"
        ),
    )
    .unwrap();
}

fn folder(home: &Path, installdir: &str) -> PathBuf {
    let dir = steamapps(home).join("common").join(installdir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("game.bin"), vec![1; 8192]).unwrap();
    dir
}

#[test]
fn test_orders_are_kept_in_order_and_one_per_app() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let ctx = f.ctx();
    assert_eq!(orders::load(&ctx).unwrap(), []);
    orders::add(
        &ctx,
        vec![
            order(SteamAction::Install, 1),
            order(SteamAction::Install, 2),
        ],
    )
    .unwrap();
    // Asked for once more while it is worked on: nothing starts over.
    orders::change(&ctx, 1, SteamAction::Install, |o| {
        o.state = SteamOrderState::Running;
        o.done_bytes = Some(7);
    })
    .unwrap();
    orders::add(&ctx, vec![order(SteamAction::Install, 1)]).unwrap();
    let now = orders::load(&ctx).unwrap();
    assert_eq!(now.iter().map(|o| o.appid).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(now[0].done_bytes, Some(7));
    // Another wish for the same app takes the order's place.
    orders::add(&ctx, vec![order(SteamAction::Remove, 1)]).unwrap();
    let now = orders::load(&ctx).unwrap();
    assert_eq!(now.iter().map(|o| o.appid).collect::<Vec<_>>(), [2, 1]);
    assert_eq!(now[1].action, SteamAction::Remove);
    // The run that worked on the install says it is done: not this one.
    orders::done(&ctx, &order(SteamAction::Install, 1)).unwrap();
    assert_eq!(orders::load(&ctx).unwrap().len(), 2);
    orders::done(&ctx, &order(SteamAction::Remove, 1)).unwrap();
    orders::done(&ctx, &order(SteamAction::Install, 2)).unwrap();
    assert_eq!(orders::load(&ctx).unwrap(), []);
}

#[test]
fn test_a_failed_order_is_ordered_again() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let ctx = f.ctx();
    orders::add(&ctx, vec![order(SteamAction::Install, 1)]).unwrap();
    orders::change(&ctx, 1, SteamAction::Install, |o| o.fail("A reason.")).unwrap();
    assert!(!orders::load(&ctx).unwrap()[0].open());
    orders::add(&ctx, vec![order(SteamAction::Install, 1)]).unwrap();
    let now = orders::load(&ctx).unwrap();
    assert_eq!((now.len(), now[0].open(), &now[0].why), (1, true, &None));
}

#[test]
fn test_a_file_that_is_no_list_of_orders_is_not_written_over() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let ctx = f.ctx();
    let file = ctx.paths.state_dir().join("steam-orders.json");
    fs::create_dir_all(ctx.paths.state_dir()).unwrap();
    fs::write(&file, b"{ broken").unwrap();
    assert_eq!(orders::load(&ctx).unwrap_err().code, Code::StoreInvalid);
    assert!(orders::add(&ctx, vec![order(SteamAction::Install, 1)]).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"{ broken");
}

#[test]
fn test_an_install_is_asked_for_by_a_manifest_steam_finishes() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let home = f.home();
    let at = of_home(&home);
    at.ask_install(1001, "A \"quoted\" name", "Demo Racer")
        .unwrap();
    let status = at.status(1001).unwrap();
    assert_eq!(
        (status.flags, status.folder, status.complete()),
        (2, false, false)
    );
    assert!(at.apps().unwrap().is_empty(), "nothing is installed yet");
    // A run that was cut short: Steam's own manifest stays as it is.
    manifest(&home, 1001, "Demo Racer", 1026);
    let before = fs::read(steamapps(&home).join("appmanifest_1001.acf")).unwrap();
    at.ask_install(1001, "Demo Racer", "Demo Racer").unwrap();
    let after = fs::read(steamapps(&home).join("appmanifest_1001.acf")).unwrap();
    assert_eq!(before, after);
    assert_eq!(at.status(1001).unwrap().to_stage, Some(5000));
    // Flag 4 alone is not done: the game's folder has to be there.
    manifest(&home, 1001, "Demo Racer", 4);
    assert!(!at.status(1001).unwrap().complete());
    folder(&home, "Demo Racer");
    assert!(at.status(1001).unwrap().complete());
    // A tool that loads keeps the run, a game's own update does not.
    assert!(!at.loads_tools());
    manifest(&home, 2001, "Proton 9", 1026);
    assert!(at.loads_tools());
    assert_eq!(at.apps().unwrap()[0].size_on_disk, Some(1000));
}

#[test]
fn test_an_install_never_goes_through_a_shared_games_link() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let home = f.home();
    let desktop = f.root().join("library/steamapps/common/Demo Racer");
    fs::create_dir_all(&desktop).unwrap();
    fs::write(desktop.join("game.bin"), b"the desktop's").unwrap();
    fs::create_dir_all(steamapps(&home).join("common")).unwrap();
    let link = steamapps(&home).join("common/Demo Racer");
    symlink(&desktop, &link).unwrap();
    manifest(&home, 1001, "Demo Racer", 4);
    let at = of_home(&home);
    assert!(at.apps().unwrap().is_empty(), "a share is no install");
    fs::remove_file(steamapps(&home).join("appmanifest_1001.acf")).unwrap();
    at.ask_install(1001, "Demo Racer", "Demo Racer").unwrap();
    assert!(fs::symlink_metadata(&link).is_err());
    // A remove that meets one takes the link alone.
    symlink(&desktop, &link).unwrap();
    at.remove(1001, "Demo Racer").unwrap();
    assert!(fs::symlink_metadata(&link).is_err());
    assert!(desktop.join("game.bin").is_file());
}

#[test]
fn test_an_update_sets_the_flag_and_keeps_the_rest() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let home = f.home();
    manifest(&home, 1001, "Demo Racer", 4);
    let file = steamapps(&home).join("appmanifest_1001.acf");
    let before = fs::read_to_string(&file).unwrap();
    let at = of_home(&home);
    at.ask_update(1001).unwrap();
    let after = fs::read_to_string(&file).unwrap();
    assert_eq!(
        after,
        before.replace("\"StateFlags\"\t\t\"4\"", "\"StateFlags\"\t\t\"6\"")
    );
    at.ask_update(1001).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), after);
    assert_eq!(at.ask_update(1002).unwrap_err().code, Code::NotFound);
}

#[test]
fn test_a_remove_takes_the_game_and_leaves_the_prefix() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let home = f.home();
    manifest(&home, 1001, "Demo Racer", 4);
    manifest(&home, 1002, "Other", 4);
    let (gone, kept) = (folder(&home, "Demo Racer"), folder(&home, "Other"));
    let load = steamapps(&home).join("downloading/1001");
    fs::create_dir_all(&load).unwrap();
    let prefix = steamapps(&home).join("compatdata/1001/pfx");
    fs::create_dir_all(&prefix).unwrap();
    let at = of_home(&home);
    at.remove(1001, "Demo Racer").unwrap();
    assert!(!gone.exists() && !load.exists());
    assert!(at.status(1001).is_none());
    assert!(kept.is_dir() && installed::has_prefix(&home, 1001));
    // Cut short before the folder went: the same remove ends it.
    folder(&home, "Demo Racer");
    at.remove(1001, "Demo Racer").unwrap();
    assert!(!gone.exists());
    installed::remove_prefix(&home, 1001).unwrap();
    assert!(!installed::has_prefix(&home, 1001));
    // A folder name that leads out removes nothing.
    fs::create_dir_all(steamapps(&home).join("outside")).unwrap();
    at.remove(1003, "../outside").unwrap();
    assert!(steamapps(&home).join("outside").is_dir());
}

#[test]
fn test_a_download_moves_the_pulse_and_counts_written_space() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let home = f.home();
    manifest(&home, 1001, "Demo Racer", 1026);
    let at = of_home(&home);
    let (still, load) = (at.pulse(), steamapps(&home).join("downloading/1001/deep"));
    assert_eq!(at.pulse(), still);
    fs::create_dir_all(&load).unwrap();
    // Steam makes the file at its full length first: nothing is loaded yet.
    fs::File::create(load.join("part"))
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    assert_eq!(at.loaded(1001), 0);
    fs::write(load.join("other"), vec![1; 1 << 20]).unwrap();
    fs::File::open(load.join("other"))
        .unwrap()
        .sync_all()
        .unwrap();
    assert!(at.loaded(1001) >= 1 << 20, "{}", at.loaded(1001));
    let moved = at.pulse();
    assert_ne!(moved, still);
    manifest(&home, 1001, "Demo Racer", 4);
    assert_ne!(at.pulse(), moved);
}

#[test]
fn test_a_steamapps_that_is_a_link_is_not_followed() {
    covers!("F-STM-03");
    let f = Fixture::new();
    let home = f.home();
    let outside = f.root().join("outside");
    fs::create_dir_all(outside.join("common/Demo Racer")).unwrap();
    fs::create_dir_all(steamapps(&home).parent().unwrap()).unwrap();
    symlink(&outside, steamapps(&home)).unwrap();
    let at = of_home(&home);
    assert!(at.remove(1001, "Demo Racer").is_err());
    assert!(at.ask_install(1001, "Demo Racer", "Demo Racer").is_err());
    assert!(outside.join("common/Demo Racer").is_dir());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}

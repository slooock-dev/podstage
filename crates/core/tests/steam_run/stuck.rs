//! Half downloads: what Steam knows of one lies in three places, and one it
//! took off its schedule it does not go on with by itself.

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::ops::steam::run::Worked;
use podstage_core::steam::installed::Steamapps;
use podstage_core::steam::shared::Place;
use podstage_proto::api::SteamAction;
use podstage_testkit::covers;

use super::yard::*;

/// What Steam has on disk of a half download: the files, and beside them
/// which pieces of each depot it has.
fn half(steamapps: &Path, appid: u32) -> [PathBuf; 2] {
    let at = steamapps.join("downloading");
    [
        at.join(format!("{appid}/part")),
        at.join(format!("state_{appid}_6.patch")),
    ]
}

/// As Steam leaves a download it takes off its schedule, `result` says why.
fn give_up(steamapps: &Path, appid: u32, dir: &str, flags: u32, result: u32) {
    for file in half(steamapps, appid) {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, vec![1; 8192]).unwrap();
    }
    let more = format!(
        "\t\"UpdateResult\"\t\t\"{result}\"\n\t\"BytesToStage\"\t\t\"50000\"\n\
         \t\"BytesStaged\"\t\t\"8192\"\n\t\"StagedDepots\"\n\t{{\n\t\t\"6\"\n\t\t{{\n\
         \t\t\t\"manifest\"\t\t\"1\"\n\t\t}}\n\t}}\n"
    );
    manifest(steamapps, appid, dir, flags, &more);
}

/// The manifest asks for the app anew, with `flags`.
fn assert_anew(steamapps: &Path, appid: u32, flags: u32) {
    let asked = read_manifest(steamapps, appid).unwrap();
    assert!(
        asked.contains(&format!("\"StateFlags\"\t\t\"{flags}\"")),
        "{asked}"
    );
    for gone in ["UpdateResult", "BytesStaged", "StagedDepots"] {
        assert!(!asked.contains(gone), "{asked}");
    }
    for file in half(steamapps, appid) {
        assert!(!file.exists(), "{} stays", file.display());
    }
}

#[test]
fn test_a_download_steam_gave_up_starts_over() {
    covers!("F-STM-03");
    let y = shared(38400);
    y.order(SteamAction::Install, RACER);
    let (to, again) = (y.steamapps.clone(), y.steamapps.clone());
    y.steam(1, 30, move || give_up(&to, RACER, "Demo Racer", 1538, 42));
    y.steam(2, 2, move || assert_anew(&again, RACER, 2));
    y.loads(2, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
    assert_eq!(y.runs(), 2);
}

#[test]
fn test_a_download_steam_gives_up_twice_fails() {
    covers!("F-STM-03");
    let y = shared(38500);
    y.order(SteamAction::Install, RACER);
    for run in 1..=4 {
        let to = y.steamapps.clone();
        y.steam(run, 30, move || give_up(&to, RACER, "Demo Racer", 1538, 42));
    }
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 2, "once more, no loop");
    let why = y.orders()[0].why.clone().unwrap();
    assert!(why.starts_with("Steam ended"), "{why}");
    y.assert_ended();
}

/// The game itself stays, with what the manifest knows of it.
#[test]
fn test_an_update_steam_gave_up_starts_over() {
    covers!("F-STM-03");
    let y = shared(38600);
    install(&y.steamapps, RACER, "Demo Racer");
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    give_up(&y.steamapps, RACER, "Demo Racer", 1542, 42);
    y.order(SteamAction::Update, RACER);
    let to = y.steamapps.clone();
    y.steam(1, 2, move || {
        assert_anew(&to, RACER, 6);
        assert!(to.join("common/Demo Racer/game.bin").exists());
    });
    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
    assert_eq!(y.runs(), 1);
}

/// Ordered again once there is room.
#[test]
fn test_a_download_a_full_disk_ended_starts_over() {
    covers!("F-STM-03");
    let y = shared(38700);
    give_up(&y.steamapps, RACER, "Demo Racer", 514, 12);
    y.order(SteamAction::Install, RACER);
    let to = y.steamapps.clone();
    y.steam(1, 2, move || assert_anew(&to, RACER, 2));
    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
}

/// One that only waits goes on where it was.
#[test]
fn test_a_download_that_was_interrupted_goes_on() {
    covers!("F-STM-03");
    let y = shared(38800);
    give_up(&y.steamapps, RACER, "Demo Racer", 1026, 0);
    y.order(SteamAction::Install, RACER);
    let to = y.steamapps.clone();
    y.steam(1, 2, move || {
        assert!(half(&to, RACER).iter().all(|file| file.exists()));
        let kept = read_manifest(&to, RACER).unwrap();
        assert!(kept.contains("StagedDepots"), "{kept}");
    });
    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
}

/// Steam would take pieces it finds written down for loaded, and refuse the
/// game for the missing files. Another app's half download stays.
#[test]
fn test_a_removed_half_download_leaves_nothing() {
    covers!("F-STM-03");
    let y = shared(38900);
    give_up(&y.steamapps, RACER, "Demo Racer", 1026, 0);
    give_up(&y.steamapps, TILES, "Tiles", 1026, 0);
    let at = Steamapps::of(
        &Place::Shared(y.steamapps.parent().unwrap().into()),
        &y.home(),
    );
    at.remove(RACER, "Demo Racer").unwrap();
    assert!(half(&y.steamapps, RACER).iter().all(|file| !file.exists()));
    assert!(half(&y.steamapps, TILES).iter().all(|file| file.exists()));
}

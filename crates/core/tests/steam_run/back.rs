//! What is taken back or ordered anew while the work is at another game:
//! the work goes by the order as it is when its turn comes.

use std::cell::RefCell;
use std::fs;

use podstage_core::error::Error;
use podstage_core::ops::steam as ops;
use podstage_core::ops::steam::run::{self, Watch, Worked};
use podstage_core::run::Progress;
use podstage_core::steam::orders;
use podstage_proto::Code;
use podstage_proto::api::{SteamAction, SteamOrderState};
use podstage_testkit::{covers, logs};

use super::yard::*;

/// Does `act` once, when the work says `at`.
struct At<'a> {
    at: &'a str,
    act: RefCell<Option<Box<dyn FnOnce() + 'a>>>,
}

impl Progress for At<'_> {
    fn step(&self, line: &str) {
        if line == self.at
            && let Some(act) = self.act.take()
        {
            act();
        }
    }
}

pub fn work_with<'a>(y: &'a Yard, at: &'a str, act: impl FnOnce() + 'a) -> Worked {
    let progress = At {
        at,
        act: RefCell::new(Some(Box::new(act))),
    };
    let came = run::work(y.ctx(), &y.s.host, &progress).unwrap();
    logs::take_thread();
    assert!(progress.act.take().is_none(), "the work never said {at}");
    came
}

/// Both games installed in the host's own folder.
fn both(base: u16) -> Yard {
    let y = shared(base);
    install(&y.steamapps, RACER, "Demo Racer");
    install(&y.steamapps, TILES, "Tiles");
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    y
}

fn is_there(y: &Yard, appid: u32, dir: &str) -> bool {
    let files = y.steamapps.join("common").join(dir).join("game.bin");
    assert_eq!(read_manifest(&y.steamapps, appid).is_some(), files.exists());
    files.exists()
}

#[test]
fn test_a_remove_taken_back_while_another_game_goes_leaves_the_game() {
    covers!("F-STM-03");
    let y = both(61500);
    y.order(SteamAction::Remove, RACER);
    y.order(SteamAction::Remove, TILES);
    let came = work_with(&y, "removing Demo Racer", || {
        // The one that goes right now is past that.
        let e = ops::cancel(y.ctx(), RACER).unwrap_err();
        assert_eq!(e.code, Code::Busy);
        ops::cancel(y.ctx(), TILES).unwrap();
    });
    assert_eq!((came, y.orders()), (Worked::Done, vec![]));
    assert!(!is_there(&y, RACER, "Demo Racer"));
    assert!(is_there(&y, TILES, "Tiles"));
}

/// Ordered again without the saves: the later word counts.
#[test]
fn test_a_remove_ordered_anew_goes_by_the_new_order() {
    covers!("F-STM-03");
    let y = both(61600);
    let prefix = y.home().join(format!(
        ".local/share/Steam/steamapps/compatdata/{TILES}/pfx"
    ));
    fs::create_dir_all(&prefix).unwrap();
    y.order(SteamAction::Remove, RACER);
    let mut with_saves = ask(SteamAction::Remove, TILES);
    with_saves.prefix = true;
    ops::order(y.ctx(), &with_saves).unwrap();
    let came = work_with(&y, "removing Demo Racer", || {
        y.order(SteamAction::Remove, TILES);
    });
    assert_eq!((came, y.orders()), (Worked::Done, vec![]));
    assert!(!is_there(&y, TILES, "Tiles"));
    assert!(prefix.exists(), "the saves went all the same");
}

#[test]
fn test_an_install_taken_back_while_a_game_goes_asks_steam_for_nothing() {
    covers!("F-STM-03");
    let y = both(61700);
    fs::remove_file(y.steamapps.join(format!("appmanifest_{TILES}.acf"))).unwrap();
    fs::remove_dir_all(y.steamapps.join("common/Tiles")).unwrap();
    y.order(SteamAction::Remove, RACER);
    y.order(SteamAction::Install, TILES);
    let came = work_with(&y, "removing Demo Racer", || {
        ops::cancel(y.ctx(), TILES).unwrap();
    });
    assert_eq!((came, y.orders(), y.runs()), (Worked::Done, vec![], 0));
    assert!(read_manifest(&y.steamapps, TILES).is_none());
}

/// Cancelled and ordered again before, or while, what it had loaded goes:
/// the new order stays and is done.
#[test]
fn test_an_install_ordered_again_after_its_cancel_is_done() {
    covers!("F-STM-03");
    for (n, at) in [(0, "removing Demo Racer"), (1, "removing Tiles & Co")] {
        let y = shared(61800 + n * 20);
        install(&y.steamapps, RACER, "Demo Racer");
        fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
        y.order(SteamAction::Remove, RACER);
        y.order(SteamAction::Install, TILES);
        orders::change(y.ctx(), TILES, SteamAction::Install, |o| o.begun = true).unwrap();
        manifest(&y.steamapps, TILES, "Tiles", 1026, "");
        ops::cancel(y.ctx(), TILES).unwrap();
        y.loads(1, 20, TILES, "Tiles");
        let came = work_with(&y, at, || {
            y.order(SteamAction::Install, TILES);
        });
        assert_eq!((came, y.orders()), (Worked::Done, vec![]), "{at}");
        assert!(is_there(&y, TILES, "Tiles"), "{at}");
    }
}

/// Steam leaves in a game's folder what it did not load itself: mods, and
/// the saves some games keep there. An install that is cancelled leaves
/// them too, and takes a folder that came with it.
#[test]
fn test_a_cancelled_install_leaves_a_folder_that_was_there_before() {
    covers!("F-STM-03");
    for (n, before) in [(0, true), (1, false)] {
        let y = at_home(61900 + n * 20);
        let folder = y.steamapps.join("common/Demo Racer");
        if before {
            fs::create_dir_all(folder.join("mods")).unwrap();
        }
        y.order(SteamAction::Install, RACER);
        let (to, loaded) = (y.steamapps.clone(), folder.clone());
        y.steam(1, 5, move || {
            manifest(&to, RACER, "Demo Racer", 1026, "");
            fs::create_dir_all(loaded.join("data")).unwrap();
        });
        y.work().unwrap();
        // Tried again in between: what was there first stays known.
        y.order(SteamAction::Install, RACER);
        y.work().unwrap();
        assert_eq!(y.orders()[0].state, SteamOrderState::Failed);
        ops::cancel(y.ctx(), RACER).unwrap();
        assert_eq!(y.work().unwrap(), Worked::Done);
        assert_eq!(y.orders(), []);
        assert!(read_manifest(&y.steamapps, RACER).is_none());
        assert_eq!(folder.exists(), before);
        assert_eq!(folder.join("mods").exists(), before);
    }
}

/// The install failed here, the game was installed in the stream and
/// uninstalled there again: what lies in its folder is none of the order.
#[test]
fn test_a_cancelled_install_leaves_what_steams_own_uninstall_left() {
    covers!("F-STM-03");
    let y = at_home(61950);
    y.order(SteamAction::Install, RACER);
    y.work().unwrap();
    assert_eq!(y.orders()[0].state, SteamOrderState::Failed);
    let mods = y.steamapps.join("common/Demo Racer/mods");
    fs::create_dir_all(&mods).unwrap();
    fs::remove_file(y.steamapps.join(format!("appmanifest_{RACER}.acf"))).unwrap();
    ops::cancel(y.ctx(), RACER).unwrap();
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
    assert!(mods.exists());
}

/// An update of every game is none of one that is being installed: its
/// order stays an install, which a cancel takes back whole.
#[test]
fn test_an_update_of_all_leaves_an_install_that_loads() {
    covers!("F-STM-01");
    let y = both(62000);
    manifest(&y.steamapps, TILES, "Tiles", 1026, "");
    y.order(SteamAction::Install, TILES);
    let mut all = ask(SteamAction::Update, RACER);
    all.appid = None;
    ops::order(y.ctx(), &all).unwrap();
    let now = y.orders().into_iter().map(|o| (o.appid, o.action));
    assert_eq!(
        now.collect::<Vec<_>>(),
        [(TILES, SteamAction::Install), (RACER, SteamAction::Update)]
    );
    let e = ops::order(y.ctx(), &ask(SteamAction::Update, TILES)).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
}

/// Work that could not end its Steam leaves it running with nothing
/// ordered: the service looks for it again.
#[test]
fn test_a_run_that_did_not_end_is_looked_for_again() {
    covers!("F-STM-04");
    let y = shared(62100);
    let mut watch = Watch::default();
    assert!(!watch.due(y.ctx()));
    y.order(SteamAction::Install, RACER);
    y.steam(1, 10, || panic!("the service is killed"));
    let work = std::panic::AssertUnwindSafe(|| y.work());
    assert!(std::panic::catch_unwind(work).is_err());
    orders::done(y.ctx(), &y.orders()[0]).unwrap();
    watch.worked(y.ctx(), &Err(Error::new(Code::Internal, "no podman")));
    assert!(!watch.due(y.ctx()), "after a while only");
    y.s.w.advance(run::QUIET);
    assert!(watch.due(y.ctx()));
}

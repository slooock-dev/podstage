//! What a run does with the orders, and what ends it.

use std::fs;
use std::os::unix::fs::symlink;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use podstage_core::config;
use podstage_core::ops::steam as ops;
use podstage_core::ops::steam::run::Worked;
use podstage_proto::api::{SteamAction, SteamOrderState, SteamRun, SteamWait};
use podstage_testkit::covers;
use podstage_testkit::session_scene::{args_of, flag};

use super::yard::*;

/// The `-v` binds of a run.
fn binds(args: &[String]) -> Vec<&str> {
    args.windows(2)
        .filter(|w| w[0] == "-v")
        .map(|w| w[1].as_str())
        .collect()
}

#[test]
fn test_an_ordered_game_is_installed_and_the_run_ends() {
    covers!("F-STM-03");
    let y = shared(31000);
    let told = y.order(SteamAction::Install, RACER);
    assert_eq!(told.run, SteamRun::Off);
    assert_eq!(told.waits, Some(SteamWait::Soon));
    assert_eq!(told.orders[0].state, SteamOrderState::Waiting);

    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);

    assert_eq!(y.orders(), []);
    y.assert_ended();
    assert_eq!(y.runs(), 1);
    assert_eq!(
        y.s.streamer_requests(0),
        ["hello", "hello", "prepare", "hello", "stop"]
    );
    // In this run Steam's own folder is the shared one; no library beside it.
    let args = y.s.last_run();
    let to = y.steamapps.display().to_string();
    let over: Vec<&str> = binds(&args)
        .into_iter()
        .filter(|b| b.contains(&to))
        .collect();
    assert_eq!(
        over,
        [format!("{to}:/home/player/.local/share/Steam/steamapps")]
    );
}

/// A session after the run has the folder as it has a desktop's library.
#[test]
fn test_a_play_after_the_run_reads_the_folder_only() {
    covers!("F-STM-03");
    let y = shared(31100);
    y.order(SteamAction::Install, RACER);
    y.loads(1, 20, RACER, "Demo Racer");
    y.work().unwrap();
    y.s.start("stream-a").unwrap();
    let args = y.s.last_run();
    let to = y.steamapps.display().to_string();
    let of: Vec<&str> = binds(&args)
        .into_iter()
        .filter(|b| b.starts_with(&to))
        .collect();
    assert_eq!(of.len(), 1, "{of:?}");
    assert!(of[0].contains(":O,upperdir="), "{of:?}");
    let link = y
        .home()
        .join(".local/share/Steam/steamapps/common/Demo Racer");
    assert_eq!(
        fs::read_link(link).unwrap(),
        y.steamapps.join("common/Demo Racer")
    );
}

#[test]
fn test_without_a_shared_folder_the_home_takes_the_game() {
    covers!("F-STM-03");
    let y = at_home(31200);
    y.order(SteamAction::Install, RACER);
    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    y.assert_ended();
    let args = y.s.last_run();
    assert!(!binds(&args).iter().any(|b| b.ends_with("Steam/steamapps")));
    assert!(y.steamapps.join("common/Demo Racer/game.bin").exists());
    assert!(!y.s.ctx.paths.data_dir.join("steam-library").exists());
}

/// The state while it runs: no session of anybody, and what it loads.
#[test]
fn test_the_state_says_the_run_and_lists_no_session() {
    covers!("F-STM-03");
    let y = Arc::new(shared(31300));
    y.order(SteamAction::Install, RACER);
    let seen = Arc::new(Mutex::new(None));
    let (to, out, of) = (y.steamapps.clone(), seen.clone(), Arc::downgrade(&y));
    y.steam(1, 10, {
        let to = to.clone();
        move || {
            manifest(
                &to,
                RACER,
                "Demo Racer",
                1026,
                "\t\"BytesToStage\"\t\t\"65536\"\n",
            );
            let half = to.join(format!("downloading/{RACER}"));
            fs::create_dir_all(&half).unwrap();
            fs::write(half.join("part"), vec![1; 32768]).unwrap();
        }
    });
    y.steam(1, 20, move || {
        let y = of.upgrade().unwrap();
        *out.lock().unwrap() = Some(y.state());
    });
    y.loads(1, 30, RACER, "Demo Racer");
    y.work().unwrap();
    let state = seen.lock().unwrap().take().unwrap();
    assert_eq!(state.sessions, []);
    assert_eq!(state.limits.running, 0);
    let work = state.steam.unwrap();
    assert_eq!(work.run, SteamRun::Running);
    assert_eq!(work.sandbox.unwrap().as_str(), "stream-a");
    assert_eq!(work.waits, None);
    assert_eq!(work.orders[0].state, SteamOrderState::Running);
    assert_eq!(work.orders[0].done_bytes, Some(32768));
    assert_eq!(work.orders[0].total_bytes, Some(65536));
    // The sandbox reads as free: a start ends the run.
    let free = state
        .sandboxes
        .iter()
        .find(|s| s.name.as_str() == "stream-a");
    assert_eq!(free.unwrap().blockers, []);
    assert!(y.state().steam.is_none(), "nothing is ordered any more");
}

/// Steam takes what it needs for a game after the game itself.
#[test]
fn test_the_run_stays_for_the_tools_of_a_game() {
    covers!("F-STM-03");
    let y = shared(31400);
    y.order(SteamAction::Install, RACER);
    y.loads(1, 20, RACER, "Demo Racer");
    let to = y.steamapps.clone();
    y.steam(1, 20, move || manifest(&to, 2001, "Proton 9", 1026, ""));
    let to = y.steamapps.clone();
    y.steam(1, 60, move || install(&to, 2001, "Proton 9"));
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert!(y.steamapps.join("common/Proton 9").exists());
    assert_eq!(y.runs(), 1);
}

#[test]
fn test_a_game_steam_does_not_move_fails_after_two_minutes() {
    covers!("F-STM-03");
    let y = shared(31500);
    y.order(SteamAction::Install, RACER);
    let before = y.ctx().clock.monotonic();
    assert_eq!(y.work().unwrap(), Worked::Done);
    let took = y.ctx().clock.monotonic() - before;
    assert!(took > Duration::from_secs(120), "{took:?}");
    assert!(took < Duration::from_secs(180), "{took:?}");
    let orders = y.orders();
    assert_eq!(orders[0].state, SteamOrderState::Failed);
    assert!(
        orders[0]
            .why
            .as_deref()
            .unwrap()
            .contains("it then belongs to that sandbox alone")
    );
    y.assert_ended();
    assert_eq!(
        y.work().unwrap(),
        Worked::Done,
        "a failed order is not tried again"
    );
    assert_eq!(y.runs(), 1);
}

/// A Steam that updates itself first moves no game.
#[test]
fn test_a_steam_that_updates_itself_is_waited_for() {
    covers!("F-STM-03");
    let y = shared(31600);
    y.order(SteamAction::Install, RACER);
    for n in 1..=3u64 {
        let to = y.home().join(".local/share/Steam/package");
        y.steam(1, n * 70, move || {
            fs::create_dir_all(&to).unwrap();
            fs::write(to.join(format!("part{n}")), vec![1; 8192]).unwrap();
        });
    }
    y.loads(1, 250, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
}

#[test]
fn test_a_steam_that_ends_is_started_again() {
    covers!("F-STM-03");
    let y = shared(31700);
    y.order(SteamAction::Install, RACER);
    let file = y
        .ctx()
        .paths
        .share_dir(&podstage_testkit::sid("stream-a"))
        .join("stream.json");
    y.steam(1, 25, move || say(&file, "idle"));
    y.loads(2, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
    assert_eq!(y.runs(), 2);
    // Nobody asks a Steam that is gone to exit: that would start one.
    let asked = y.s.podman_calls().iter().filter(|c| c[0] == "exec").count();
    assert_eq!(asked, 1);
}

#[test]
fn test_a_steam_that_keeps_ending_fails_the_order() {
    covers!("F-STM-03");
    let y = shared(31800);
    y.order(SteamAction::Install, RACER);
    let file = y
        .ctx()
        .paths
        .share_dir(&podstage_testkit::sid("stream-a"))
        .join("stream.json");
    for run in 1..=4 {
        let file = file.clone();
        y.steam(run, 25, move || say(&file, "idle"));
    }
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 2, "once more, no loop");
    assert!(
        y.orders()[0]
            .why
            .as_deref()
            .unwrap()
            .starts_with("Steam ended")
    );
    y.assert_ended();
}

#[test]
fn test_a_full_disk_fails_the_order_at_once() {
    covers!("F-STM-03");
    let y = shared(31900);
    y.order(SteamAction::Install, RACER);
    let to = y.steamapps.clone();
    y.steam(1, 10, move || {
        manifest(
            &to,
            RACER,
            "Demo Racer",
            514,
            "\t\"UpdateResult\"\t\t\"12\"\n",
        );
    });
    y.work().unwrap();
    let why = y.orders()[0].why.clone().unwrap();
    assert_eq!(why, "There is not enough free space for this game.");
}

/// Signed out between the order and the run.
#[test]
fn test_a_sandbox_signed_out_meanwhile_fails_the_order() {
    covers!("F-STM-03");
    let y = shared(32000);
    y.order(SteamAction::Install, RACER);
    fs::remove_file(crate::steam_fixture::login_file(&y.home())).unwrap();
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 0);
    let why = y.orders()[0].why.clone().unwrap();
    assert_eq!(why, "The sandbox is no longer signed in to Steam.");
    assert!(read_manifest(&y.steamapps, RACER).is_none());
}

#[test]
fn test_an_update_is_asked_for_and_done_once_nothing_waits() {
    covers!("F-STM-03");
    let y = shared(32100);
    install(&y.steamapps, RACER, "Demo Racer");
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    let all = podstage_proto::api::SteamOrderRequest {
        action: SteamAction::Update,
        appid: None,
        sandbox: None,
        prefix: false,
    };
    let told = ops::order(y.ctx(), &all).unwrap();
    assert_eq!(told.orders.len(), 1);
    let to = y.steamapps.clone();
    y.steam(1, 5, move || {
        let asked = read_manifest(&to, RACER).unwrap();
        assert!(asked.contains("\"StateFlags\"\t\t\"6\""), "{asked}");
    });
    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
}

/// Removing needs no Steam: no run, and a desktop Steam that is open does
/// not matter.
#[test]
fn test_a_remove_takes_the_game_and_only_what_was_asked() {
    covers!("F-STM-03");
    let y = at_home(32200);
    y.s.config(
        "steam = true\nautostart_app = 1001\napps = [1001]",
        "steam = true",
    );
    let prefix = y.steamapps.join(format!("compatdata/{RACER}/pfx"));
    for with in [false, true] {
        install(&y.steamapps, RACER, "Demo Racer");
        install(&y.steamapps, TILES, "Tiles");
        fs::create_dir_all(&prefix).unwrap();
        let mut asked = ask(SteamAction::Remove, RACER);
        asked.prefix = with;
        ops::order(y.ctx(), &asked).unwrap();
        y.s.procs
            .add_complete(3002, "steamwebhelper")
            .home(y.ctx().paths.home.as_ref().unwrap().to_str().unwrap());
        assert_eq!(y.work().unwrap(), Worked::Done);
        y.s.procs.remove(3002);
        assert_eq!(y.orders(), []);
        assert!(read_manifest(&y.steamapps, RACER).is_none());
        assert!(!y.steamapps.join("common/Demo Racer").exists());
        assert!(y.steamapps.join("common/Tiles/game.bin").exists());
        assert_eq!(prefix.exists(), !with);
    }
    assert_eq!(y.runs(), 0);
    let cfg = config::load(y.ctx()).unwrap();
    assert_eq!(
        cfg.sandboxes[0].autostart_app, None,
        "nothing to start with"
    );
    assert_eq!(
        cfg.sandboxes[0].apps,
        [RACER],
        "an empty list would show every game"
    );
}

/// Another sandbox saw the game through an overlay and wrote into it: its
/// next start drops the link, the manifest and what it wrote.
#[test]
fn test_a_removed_game_leaves_the_other_sandboxes_at_their_next_start() {
    covers!("F-STM-03");
    let y = shared(32300);
    y.order(SteamAction::Install, RACER);
    y.loads(1, 20, RACER, "Demo Racer");
    y.work().unwrap();
    sign_in(&y.s.home("stream-b"));
    y.s.start("stream-b").unwrap();
    let steamapps = y.s.home("stream-b").join(".local/share/Steam/steamapps");
    assert!(steamapps.join("common/Demo Racer").is_symlink());
    let args = y.s.last_run();
    let upper = args
        .iter()
        .find_map(|a| {
            a.split_once(":O,upperdir=")?
                .1
                .split(',')
                .next()
                .map(str::to_owned)
        })
        .unwrap();
    let wrote = std::path::Path::new(&upper).join("common/Demo Racer/patched.bin");
    fs::create_dir_all(wrote.parent().unwrap()).unwrap();
    fs::write(&wrote, "x").unwrap();
    podstage_core::session::lifecycle::stop(y.ctx(), &podstage_testkit::sid("stream-b"), None)
        .unwrap();

    y.order(SteamAction::Remove, RACER);
    assert_eq!(y.work().unwrap(), Worked::Done);
    y.s.start("stream-b").unwrap();
    assert!(!steamapps.join("common/Demo Racer").is_symlink());
    assert!(read_manifest(&steamapps, RACER).is_none());
    assert!(!wrote.exists(), "{}", wrote.display());
}

/// A cancelled install takes what was loaded with it; a game beside it
/// goes on.
#[test]
fn test_a_cancelled_install_leaves_nothing() {
    covers!("F-STM-03");
    let y = Arc::new(shared(32400));
    y.order(SteamAction::Install, RACER);
    y.order(SteamAction::Install, TILES);
    let (to, of) = (y.steamapps.clone(), Arc::downgrade(&y));
    y.steam(1, 10, move || {
        let half = to.join(format!("downloading/{RACER}"));
        fs::create_dir_all(&half).unwrap();
        fs::write(half.join("part"), vec![1; 8192]).unwrap();
        let y = of.upgrade().unwrap();
        let left = ops::cancel(y.ctx(), RACER).unwrap();
        assert_eq!(left.orders.len(), 1, "the list has it no more");
    });
    y.loads(2, 20, TILES, "Tiles");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 2, "it goes while Steam is off");
    assert!(read_manifest(&y.steamapps, RACER).is_none());
    assert!(!y.steamapps.join(format!("downloading/{RACER}")).exists());
    assert!(y.steamapps.join("common/Tiles").exists());
    assert_eq!(y.orders(), []);
}

/// Two new manifests at one start of Steam crash it: the second game waits
/// for the first, and Steam starts again for it.
#[test]
fn test_games_ordered_together_are_installed_one_by_one() {
    covers!("F-STM-03");
    let y = Arc::new(shared(32500));
    y.order(SteamAction::Install, RACER);
    y.order(SteamAction::Install, TILES);
    let (to, of) = (y.steamapps.clone(), Arc::downgrade(&y));
    y.steam(1, 5, move || {
        assert!(read_manifest(&to, RACER).is_some());
        assert!(read_manifest(&to, TILES).is_none());
        let orders = of.upgrade().unwrap().orders();
        assert_eq!(orders[1].state, SteamOrderState::Waiting);
    });
    // Longer than what an order waits for further ones.
    y.loads(1, 40, RACER, "Demo Racer");
    y.loads(2, 20, TILES, "Tiles");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 2);
    assert_eq!(y.orders(), []);
    assert!(y.steamapps.join("common/Tiles/game.bin").exists());
}

/// A game Steam did not take leaves no new manifest beside the next one.
#[test]
fn test_a_failed_install_does_not_start_beside_the_next() {
    covers!("F-STM-03");
    let y = shared(33020);
    y.order(SteamAction::Install, RACER);
    y.order(SteamAction::Install, TILES);
    let to = y.steamapps.clone();
    y.steam(2, 5, move || {
        assert!(read_manifest(&to, RACER).is_none());
        assert!(read_manifest(&to, TILES).is_some());
    });
    y.loads(2, 20, TILES, "Tiles");
    assert_eq!(y.work().unwrap(), Worked::Done);
    let orders = y.orders();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].appid, RACER);
    assert_eq!(orders[0].state, SteamOrderState::Failed);
}

/// A remove does not wait for a long download: Steam ends for it and goes
/// on afterwards.
#[test]
fn test_a_remove_during_a_run_interrupts_it() {
    covers!("F-STM-03");
    let y = Arc::new(shared(33050));
    install(&y.steamapps, TILES, "Tiles");
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    y.order(SteamAction::Install, RACER);
    let of = Arc::downgrade(&y);
    y.steam(1, 10, move || {
        of.upgrade().unwrap().order(SteamAction::Remove, TILES);
    });
    let to = y.steamapps.clone();
    y.steam(2, 5, move || {
        assert!(read_manifest(&to, TILES).is_none());
        assert!(read_manifest(&to, RACER).is_some());
    });
    y.loads(2, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 2);
    assert_eq!(y.orders(), []);
}

/// A selection of games takes the new one in; no selection shows it anyway.
#[test]
fn test_an_installed_game_joins_the_selection_it_was_ordered_for() {
    covers!("F-STM-03");
    let y = shared(32600);
    y.s.config("steam = true\napps = [7]", "steam = true\napps = [7]");
    y.order(SteamAction::Install, RACER);
    y.loads(1, 20, RACER, "Demo Racer");
    y.work().unwrap();
    let cfg = config::load(y.ctx()).unwrap();
    assert_eq!(cfg.sandboxes[0].apps, [7, RACER]);
    assert_eq!(cfg.sandboxes[1].apps, [7]);
}

/// A link of provisioning at the game's place is a share of the desktop's
/// library: an install never goes through it.
#[test]
fn test_an_install_never_writes_through_a_share() {
    covers!("F-STM-03");
    let y = at_home(32700);
    let desktop = y.s.root().join("elsewhere/Demo Racer");
    fs::create_dir_all(&desktop).unwrap();
    fs::create_dir_all(y.steamapps.join("common")).unwrap();
    symlink(&desktop, y.steamapps.join("common/Demo Racer")).unwrap();
    y.order(SteamAction::Install, RACER);
    y.loads(1, 20, RACER, "Demo Racer");
    y.work().unwrap();
    assert!(!y.steamapps.join("common/Demo Racer").is_symlink());
    assert_eq!(fs::read_dir(&desktop).unwrap().count(), 0);
}

#[test]
fn test_the_run_is_small_and_names_no_device() {
    covers!("F-STM-03");
    let y = shared(32800);
    y.order(SteamAction::Install, RACER);
    y.loads(1, 20, RACER, "Demo Racer");
    y.s.runs_with(|cmd| {
        let args = args_of(cmd);
        assert_eq!(flag(&args, "--name"), Some("podstage-session-stream-a"));
        assert!(!args.iter().any(|a| a.contains("podstage-lan")), "{args:?}");
    });
    y.work().unwrap();
}

/// Steam would run on with nobody to end it, its memory and all.
#[test]
fn test_an_error_in_the_middle_ends_the_run() {
    covers!("F-STM-03");
    let y = shared(61400);
    y.order(SteamAction::Install, RACER);
    let file = y.ctx().paths.state_dir().join("steam-orders.json");
    y.steam(1, 10, move || fs::write(&file, "{").unwrap());
    assert!(y.work().is_err());
    assert_eq!(y.runs(), 1);
    y.assert_ended();
}

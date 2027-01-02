//! Who goes first: a start ends the run, whoever does the work; orders and
//! half downloads stay for the next one.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use podstage_core::locks;
use podstage_core::ops::play;
use podstage_core::ops::steam::run::{self, Watch, Worked};
use podstage_core::run::{Caller, Cmd, Ctx};
use podstage_core::session::{CONTRACT_LABEL, Kind, LAUNCHER_LABEL, lifecycle, way};
use podstage_core::sys::Port;
use podstage_proto::Code;
use podstage_proto::api::{SteamAction, SteamOrderState, SteamRun, SteamWait, StopRequest};
use podstage_proto::host::CONTRACT;
use podstage_testkit::session_scene::{self as scene, Lines};
use podstage_testkit::{covers, sid};

use super::yard::*;

/// A start that comes while Steam loads waits for its end, holds no lock
/// of a start meanwhile and says what it waits for.
#[test]
fn test_a_start_ends_the_run_and_the_orders_stay() {
    covers!("F-STM-04");
    let y = Arc::new(shared(33000));
    y.order(SteamAction::Install, RACER);
    let real = Ctx {
        clock: Ctx::system(y.ctx().paths.clone()).clock,
        ..y.ctx().clone()
    };
    let (ended, until) = mpsc::channel::<()>();
    let starter = Arc::new(Mutex::new(None));
    let (to, slot, until) = (
        y.steamapps.clone(),
        starter.clone(),
        Mutex::new(Some(until)),
    );
    y.steam(1, 30, move || {
        let half = to.join(format!("downloading/{RACER}"));
        fs::create_dir_all(&half).unwrap();
        fs::write(half.join("part"), vec![1; 8192]).unwrap();
        let (ctx, until) = (real.clone(), until.lock().unwrap().take().unwrap());
        let (said, heard) = mpsc::channel();
        *slot.lock().unwrap() = Some(std::thread::spawn(move || {
            let tell = Tell(Mutex::new(said));
            let held = way::first(&ctx, &tell).unwrap();
            until.recv().unwrap();
            drop(held);
        }));
        let line = heard.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(line.starts_with("Steam ends its downloads"), "{line}");
        let free = locks::admission(&real, Duration::ZERO);
        assert!(
            free.is_ok(),
            "the start waits with the admission lock in its hand"
        );
    });
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::Session));
    let orders = y.orders();
    assert_eq!(orders[0].state, SteamOrderState::Waiting);
    assert!(orders[0].begun);
    y.assert_ended();
    assert!(
        y.steamapps
            .join(format!("downloading/{RACER}/part"))
            .exists()
    );
    assert!(read_manifest(&y.steamapps, RACER).is_some());

    // While the start goes on nothing begins.
    assert_eq!(y.state().steam.unwrap().waits, Some(SteamWait::Session));
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::Session));
    assert_eq!(y.runs(), 1);
    ended.send(()).unwrap();
    starter.lock().unwrap().take().unwrap().join().unwrap();

    // Later the next run goes on with what is there.
    y.loads(2, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.orders(), []);
}

struct Tell(Mutex<mpsc::Sender<String>>);

impl podstage_core::run::Progress for Tell {
    fn step(&self, line: &str) {
        let _ = self.0.lock().unwrap().send(line.to_owned());
    }
}

/// The process that did the work died: its run goes on alone. The next one
/// takes it over, without a second Steam.
#[test]
fn test_a_run_of_a_process_that_died_is_taken_over() {
    covers!("F-STM-04");
    let y = Arc::new(shared(33100));
    y.order(SteamAction::Install, RACER);
    y.steam(1, 10, || panic!("the service is killed"));
    let died = catch_unwind(AssertUnwindSafe(|| y.work()));
    assert!(died.is_err());
    assert!(y.is_run());
    assert_eq!(y.orders()[0].state, SteamOrderState::Running);
    assert!(
        Watch::default().due(y.ctx()),
        "the next service sees it at once"
    );

    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 1);
    assert_eq!(y.orders(), []);
    y.assert_ended();
}

/// Nobody is left to end the run of a process that died: the start does.
#[test]
fn test_a_start_ends_the_run_of_a_process_that_died() {
    covers!("F-STM-04");
    let y = Arc::new(shared(33200));
    y.order(SteamAction::Install, RACER);
    y.steam(1, 10, || panic!("the service is killed"));
    assert!(catch_unwind(AssertUnwindSafe(|| y.work())).is_err());
    let lines = Lines::default();
    let started = y.s.start_req(&scene::req("stream-a"), &lines).unwrap();
    assert_eq!(y.runs(), 2);
    assert_eq!(y.s.record("stream-a").unwrap().kind, Kind::Play);
    assert!(
        y.work()
            .is_ok_and(|w| w == Worked::Waits(SteamWait::Session))
    );
    lifecycle::stop(y.ctx(), &sid("stream-a"), Some(started.since)).unwrap();
}

/// No look before a start counts the run: not the gates, not the lock it
/// holds, and no device joins it.
#[test]
fn test_the_looks_before_a_start_do_not_count_the_run() {
    covers!("F-STM-04");
    let y = Arc::new(shared(33300));
    sign_in(&y.s.home("stream-b"));
    y.order(SteamAction::Install, RACER);
    let of = Arc::downgrade(&y);
    y.steam(1, 10, move || {
        let y = of.upgrade().unwrap();
        for name in ["stream-a", "stream-b"] {
            play::start_gate(y.ctx(), Caller::Local, scene::req(name)).unwrap();
        }
        let gone = play::stop(
            y.ctx(),
            Caller::Local,
            StopRequest {
                sandbox: sid("stream-a"),
                since: None,
            },
        );
        assert!(!gone.unwrap().stopped, "a run is no session to stop");
        assert!(y.is_run());
    });
    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 1);
}

/// Another session keeps the work away; it begins once nobody played for a
/// while.
#[test]
fn test_the_work_waits_for_the_last_session_and_a_while() {
    covers!("F-STM-04");
    let y = shared(33400);
    let mut watch = Watch::default();
    assert!(!watch.due(y.ctx()), "nothing is ordered");
    sign_in(&y.s.home("stream-b"));
    let started = y.s.start("stream-b").unwrap();
    y.order(SteamAction::Install, RACER);
    assert!(!watch.due(y.ctx()));
    assert_eq!(y.state().steam.unwrap().waits, Some(SteamWait::Session));
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::Session));
    lifecycle::stop(y.ctx(), &sid("stream-b"), Some(started.since)).unwrap();
    assert!(!watch.due(y.ctx()), "the next session may start right now");
    y.s.w.advance(run::QUIET);
    assert!(watch.due(y.ctx()));
    assert_eq!(y.state().steam.unwrap().waits, Some(SteamWait::Soon));
}

/// The desktop's Steam is never closed for the orders, and one that opens
/// ends the run.
#[test]
fn test_an_open_desktop_steam_keeps_the_run_away() {
    covers!("F-STM-04");
    let y = at_home(33500);
    let desktop = y.ctx().paths.home.clone().unwrap();
    let open = move |procs: &podstage_testkit::FakeProcs| {
        procs
            .add_complete(3002, "steamwebhelper")
            .home(desktop.to_str().unwrap());
    };
    y.order(SteamAction::Install, RACER);
    open(&y.s.procs);
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::DesktopSteam));
    assert_eq!(y.runs(), 0);
    let waits = y.state().steam.unwrap().waits;
    assert_eq!(waits, Some(SteamWait::DesktopSteam));

    y.s.procs.remove(3002);
    let procs = y.s.procs.clone();
    y.steam(1, 10, move || open(&procs));
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::DesktopSteam));
    assert_eq!(y.runs(), 1);
    y.assert_ended();
    let calls = y.s.w.run().calls();
    assert!(
        !calls.iter().any(|c: &Cmd| c.program == "steam"),
        "nothing closed it"
    );
}

/// The sandbox's own Steam on the desktop holds the manifests.
#[test]
fn test_the_sandbox_steam_on_the_desktop_keeps_the_work_away() {
    covers!("F-STM-04");
    let y = shared(33600);
    y.order(SteamAction::Install, RACER);
    y.s.procs
        .add_complete(3001, "steamwebhelper")
        .home(y.home().to_str().unwrap());
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::SandboxSteam));
    assert!(read_manifest(&y.steamapps, RACER).is_none());
    let waits = y.state().steam.unwrap().waits;
    assert_eq!(waits, Some(SteamWait::SandboxSteam));
}

/// Two processes: the second one leaves the work to the first.
#[test]
fn test_one_process_works_at_a_time() {
    covers!("F-STM-04");
    let y = Arc::new(shared(33700));
    y.order(SteamAction::Install, RACER);
    let of = Arc::downgrade(&y);
    y.steam(1, 10, move || {
        let y = of.upgrade().unwrap();
        assert!(!Watch::default().due(y.ctx()));
        assert_eq!(y.work().unwrap(), Worked::Elsewhere);
        assert_eq!(y.state().steam.unwrap().run, SteamRun::Running);
    });
    y.loads(1, 20, RACER, "Demo Racer");
    y.work().unwrap();
    assert_eq!(y.runs(), 1);
}

/// A gate no wait opens fails the order with the gate's own sentence; an
/// image that is not there is built by the service, so the order waits.
#[test]
fn test_a_start_that_is_refused_fails_the_order_with_its_reason() {
    covers!("F-STM-04");
    let mut y = shared(33800);
    y.order(SteamAction::Install, RACER);
    y.s.pod.remove_image(scene::IMAGE);
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::Soon));
    assert_eq!(y.orders()[0].state, SteamOrderState::Waiting);

    y.s.pod
        .image(scene::IMAGE)
        .name(&y.ctx().paths.session_image())
        .label(LAUNCHER_LABEL, "1")
        .label(CONTRACT_LABEL, &CONTRACT.to_string())
        .add();
    y.s.ctx.paths.gpu_vendor_override = Some("none".to_owned());
    assert_eq!(y.work().unwrap(), Worked::Done);
    let order = y.orders().remove(0);
    assert_eq!(order.state, SteamOrderState::Failed);
    assert_eq!(y.runs(), 0);
    let want = podstage_core::i18n::code_sentence("en", Code::GpuUnknown).unwrap();
    assert_eq!(order.why.unwrap(), want);
}

/// A game the run did not finish: a session that had it would load the
/// rest into its own overlay, for itself.
#[test]
fn test_a_half_loaded_game_is_in_no_session() {
    covers!("F-STM-04");
    let y = shared(36200);
    install(&y.steamapps, TILES, "Tiles");
    install(&y.steamapps, RACER, "Demo Racer");
    manifest(&y.steamapps, RACER, "Demo Racer", 1026, "");
    fs::write(y.steamapps.parent().unwrap().join(".podstage-library"), "").unwrap();
    y.s.start("stream-a").unwrap();
    let own = y.home().join(".local/share/Steam/steamapps");
    assert!(own.join("common/Tiles").is_symlink());
    assert!(!own.join("common/Demo Racer").is_symlink());
    assert!(read_manifest(&own, RACER).is_none());
    // An update that waits is no half load.
    lifecycle::stop(y.ctx(), &sid("stream-a"), None).unwrap();
    manifest(&y.steamapps, RACER, "Demo Racer", 1030, "");
    y.s.start("stream-a").unwrap();
    assert!(own.join("common/Demo Racer").is_symlink());
}

fn stream_port(y: &Yard) -> Port {
    let cfg = podstage_core::config::load(y.ctx()).unwrap();
    podstage_core::session::files::ports(&cfg.sandboxes[0])
        .unwrap()
        .remove(1)
}

/// Any program may hold a port of the stream for a moment, for its own way
/// out: the run tries once more before the order fails.
#[test]
fn test_a_port_held_for_a_moment_does_not_fail_the_order() {
    covers!("F-STM-03");
    let y = shared(39000);
    y.order(SteamAction::Install, RACER);
    let port = stream_port(&y);
    y.s.procs.hold_port(port);
    let procs = y.s.procs.clone();
    // The wait for a port is real time, 5 s per try.
    let free = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(7));
        procs.release_port(port);
    });
    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
    free.join().unwrap();
    assert_eq!(y.orders(), []);
}

#[test]
fn test_a_port_that_stays_held_fails_the_order_with_its_sentence() {
    covers!("F-STM-03");
    let y = shared(39100);
    y.order(SteamAction::Install, RACER);
    y.s.procs.hold_port(stream_port(&y));
    assert_eq!(y.work().unwrap(), Worked::Done);
    assert_eq!(y.runs(), 0);
    let why = y.orders()[0].why.clone().unwrap();
    assert!(why.starts_with("Another program uses a port"), "{why}");
}

/// Every sandbox has links into the folder a run writes: a Steam of another
/// one on the desktop keeps the work away too, and ends it. Games of a HOME
/// are that sandbox's alone.
#[test]
fn test_another_sandboxes_steam_on_the_desktop_keeps_the_shared_folder() {
    covers!("F-STM-04");
    let open = |y: &Yard| {
        let home = y.s.home("stream-b");
        let procs = y.s.procs.clone();
        move || {
            let steam = procs.add_complete(3001, "steamwebhelper");
            steam.home(home.to_str().unwrap());
        }
    };
    let y = shared(61500);
    y.s.config("steam = true", "steam = true");
    y.order(SteamAction::Install, RACER);
    y.steam(1, 10, open(&y));
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::SandboxSteam));
    assert_eq!(y.runs(), 1);
    y.assert_ended();
    assert_eq!(y.work().unwrap(), Worked::Waits(SteamWait::SandboxSteam));
    assert_eq!(y.runs(), 1);
    let waits = y.state().steam.unwrap().waits;
    assert_eq!(waits, Some(SteamWait::SandboxSteam));

    let y = at_home(61600);
    y.order(SteamAction::Install, RACER);
    open(&y)();
    y.loads(1, 20, RACER, "Demo Racer");
    assert_eq!(y.work().unwrap(), Worked::Done);
}

/// Once a second on every host: without an order and a run left behind
/// nothing is read.
#[test]
fn test_a_host_without_orders_is_looked_at_for_one_file() {
    covers!("F-STM-04");
    let y = shared(61700);
    let reads = || {
        let io = fs::read_to_string("/proc/thread-self/io").unwrap();
        let line = io.lines().find_map(|l| l.strip_prefix("syscr: "));
        line.unwrap().parse::<u64>().unwrap()
    };
    let started = y.s.start("stream-a").unwrap();
    let mut watch = Watch::default();
    assert!(!watch.due(y.ctx()));
    let own = {
        let before = reads();
        reads() - before
    };
    let before = reads();
    assert!(!watch.due(y.ctx()));
    assert_eq!(reads() - before, own, "a look reads something");
    lifecycle::stop(y.ctx(), &sid("stream-a"), Some(started.since)).unwrap();
}

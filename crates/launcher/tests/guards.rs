//! What the launcher does not believe: a process it cannot read is not
//! gone, a link or fifo at a file it opens is not followed, and saves that
//! do not sync here never read as in sync.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;
use std::sync::Arc;

use common::{STARTED, Scene, wait_for};
use podstage_core::run::{Runner, SystemRunner};
use podstage_core::sys::spawn_own;
use podstage_launcher::games;
use podstage_launcher::procs::{self, Proc, Reaper, Times};
use podstage_proto::GameId;
use podstage_sdlui::input::Button;
use podstage_sdlui::{Action, Dir};
use podstage_testkit::FakeProcs;
use podstage_testkit::fake_procs::Facet;

fn id() -> GameId {
    GameId::parse("example-game").expect("id")
}

#[test]
fn an_unreadable_marker_process_is_still_running() {
    podstage_testkit::covers!("F-LCH-05", "R-LCH-05");
    let s = Scene::new();
    // The adopted runner, pid 10, started at tick 1000 and still runs.
    let runner = Proc::Adopted {
        pid: 10,
        start: 1000,
    };
    let fake = FakeProcs::new();
    fake.add_complete(10, "runner").start(1000);
    fake.add_child(50, 10, "game").unreadable(Facet::Environ);
    assert!(
        procs::running(&fake, &id(), &runner),
        "cannot be told: not gone"
    );
    // The runner is gone: its game's orphans went to the session's init,
    // out of the launcher's sight; an unreadable one no longer counts.
    fake.remove(10);
    fake.remove(50);
    fake.add_complete(50, "game")
        .start(2000)
        .unreadable(Facet::Environ);
    assert!(!procs::running(&fake, &id(), &runner));
    // A marker process the launcher can read still counts.
    fake.add_complete(51, "game")
        .environ([("PODSTAGE_SAVES_GAME", "example-game")]);
    assert!(procs::running(&fake, &id(), &runner));
    let times = Times {
        grace: Default::default(),
        kill_wait: Default::default(),
        post_wait: Default::default(),
    };
    assert!(!procs::end(&fake, &s.home(), &id(), &runner, times));

    let fake = FakeProcs::new();
    fake.fail_listing(true);
    assert!(
        procs::running(&fake, &id(), &runner),
        "no listing is no answer"
    );
}

/// A process the launcher cannot read counts for its game only in
/// the game's tree, below the launcher: the runner's descendants, and the
/// orphans the launcher takes as a child subreaper. One elsewhere in the
/// session, started after the game (a non-dumpable helper of Steam or of
/// the desktop), never keeps the game running.
#[test]
fn an_unreadable_process_counts_only_in_the_games_tree() {
    podstage_testkit::covers!("F-LCH-05", "R-LCH-05");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.stub("example-game", "exit 0\n");
    let fake = FakeProcs::new();
    let stub = s.file(".local/share/podstage/launchers/example-game.sh");
    let runner: Arc<dyn Runner> = Arc::new(SystemRunner);
    let game = procs::start(runner, &s.home(), &id(), &stub).expect("start");
    wait_for("the runner's end", || game.poll(&fake).is_some());
    let me = std::process::id();

    // Outside the tree, started after the game.
    fake.add_complete(50, "helper")
        .start(9000)
        .unreadable(Facet::Environ);
    assert!(!procs::running(&fake, &id(), &game), "not of the game");

    // Below the launcher: an orphan it took, and a grandchild.
    fake.add_child(60, me, "game").unreadable(Facet::Environ);
    assert!(
        procs::running(&fake, &id(), &game),
        "cannot be told: not gone"
    );
    fake.remove(60);
    fake.add_child(61, me, "wrapper");
    fake.add_child(62, 61, "game").unreadable(Facet::Environ);
    assert!(procs::running(&fake, &id(), &game), "a grandchild");
    // Its parent cannot be read: it may be of the game.
    fake.remove(61);
    fake.add(61)
        .unreadable(Facet::Stat)
        .environ(Vec::<(&str, &str)>::new());
    assert!(procs::running(&fake, &id(), &game), "an unreadable parent");
    // An orphan that ended and waits to be reaped runs no more.
    fake.remove(61);
    fake.remove(62);
    fake.add_child(63, me, "game")
        .state(b'Z')
        .unreadable(Facet::Environ);
    assert!(!procs::running(&fake, &id(), &game), "a zombie");
}

/// For an adopted game the tree is below the runner the launcher
/// recorded, by pid and start time. Once that pid came back as another
/// process, an unreadable child of it is not of the game.
#[test]
fn an_unreadable_child_of_a_runner_pid_that_came_back_is_not_the_game() {
    podstage_testkit::covers!("F-LCH-05", "R-LCH-05");
    let runner = Proc::Adopted {
        pid: 10,
        start: 1000,
    };
    let fake = FakeProcs::new();
    fake.add_complete(10, "other").start(5000);
    fake.add_child(50, 10, "game").unreadable(Facet::Environ);
    assert!(
        !procs::running(&fake, &id(), &runner),
        "below another process of that pid"
    );
}

/// The walk up from an unreadable process is bounded (64 parents): past
/// the bound it cannot tell the tree apart and counts the process, never
/// loops. A chain that ends at pid 1 within the bound does not count.
#[test]
fn an_unreadable_process_past_the_depth_bound_counts() {
    podstage_testkit::covers!("F-LCH-05", "R-LCH-05");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.stub("example-game", "exit 0\n");
    let stub = s.file(".local/share/podstage/launchers/example-game.sh");
    let runner: Arc<dyn Runner> = Arc::new(SystemRunner);
    let game = procs::start(runner, &s.home(), &id(), &stub).expect("start");
    wait_for("the runner's end", || {
        game.poll(&FakeProcs::new()).is_some()
    });
    let chain = |fake: &FakeProcs, len: u32| {
        // pid 300 is the leaf, its ancestors 301 and up, the last below 1.
        for pid in (301..300 + len).rev() {
            let parent = if pid == 300 + len - 1 { 1 } else { pid + 1 };
            fake.add_child(pid, parent, "wrapper");
        }
        fake.add_child(300, 301, "game").unreadable(Facet::Environ);
    };
    let short = FakeProcs::new();
    chain(&short, 10);
    assert!(!procs::running(&short, &id(), &game), "ends at pid 1");
    let deep = FakeProcs::new();
    chain(&deep, 80);
    assert!(procs::running(&deep, &id(), &game), "past the bound");
}

/// An orphan the launcher took ends as its zombie: reaped at the second
/// sweep that sees it, by its pid alone; a running child, a zombie of
/// another parent and one whose pid came back with another start time
/// are left alone.
#[test]
fn an_ended_orphan_is_reaped_at_the_second_sweep() {
    podstage_testkit::covers!("F-LCH-05");
    let me = std::process::id();
    let fake = FakeProcs::new();
    fake.add_child(70, me, "orphan").state(b'Z');
    fake.add_child(71, me, "orphan");
    fake.add_complete(72, "elsewhere").state(b'Z');
    fake.add_child(73, me, "orphan").state(b'Z');
    let mut reaper = Reaper::default();
    reaper.sweep(&fake);
    assert!(
        fake.reaped().is_empty(),
        "its own wait may collect it first"
    );
    fake.remove(73);
    fake.add_child(73, me, "orphan").state(b'Z').start(99_999);
    reaper.sweep(&fake);
    assert_eq!(fake.reaped(), [70]);
    reaper.sweep(&fake);
    assert_eq!(fake.reaped(), [70, 73]);
}

#[test]
fn a_link_or_fifo_at_the_log_or_the_lock_is_not_followed() {
    podstage_testkit::covers!("F-LCH-11", "F-LCH-02");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    let outside = s.dir.path().join("outside");
    fs::write(&outside, "keep").expect("outside");
    fs::create_dir_all(s.file(".cache/podstage")).expect("cache");
    symlink(&outside, s.file(".cache/podstage/launcher.log")).expect("link");
    s.stub(
        "example-game",
        "seq 1 20000 | sed 's/^/noise /'\necho 'podstage: not here'\nexit 2\n",
    );
    let mut l = s.launcher();
    l.on(Action::Confirm);
    let mut now = 0;
    wait_for("the end", || {
        now += 500;
        l.tick(now);
        l.top().is_none()
    });
    // The line of this start, out of a log larger than what is read of it.
    assert_eq!(l.note(), "not here");
    assert_eq!(fs::read_to_string(&outside).expect("outside"), "keep");

    let fifo = s.dir.path().join("fifo");
    // `spawn_own`: a flow of this process reaps ended children, and would
    // take the status of a plain one.
    let (mut made, _own) = spawn_own(Command::new("mkfifo").arg(&fifo)).expect("mkfifo");
    assert!(made.wait().expect("mkfifo").success());
    let free = s.dir.path().join("free.lock");
    fs::write(&free, "").expect("lock");
    let link = s.dir.path().join("link.lock");
    symlink(&free, &link).expect("link");
    for (path, held) in [(&free, false), (&fifo, true), (&link, true)] {
        s.write(
            ".local/share/podstage/games.json",
            &format!(
                "{{\"games\":[{{\"id\":\"example-game\",\"lock\":\"{}\"}}]}}",
                path.display()
            ),
        );
        let lib = games::load(&s.home());
        assert_eq!(games::lock_held(&lib.games[0]), held, "{}", path.display());
    }
}

/// Two games whose vault reads as in sync; `lock` is example-game's.
fn synced(s: &Scene, lock: &str) {
    let vault = s.dir.path().join("vault");
    fs::create_dir_all(&vault).expect("vault");
    fs::write(vault.join("pairs.json"), "[{}]").expect("pairs");
    fs::write(
        vault.join("state.json"),
        "{\"pairs\":{\"0\":{\"status\":\"synced\"}}}",
    )
    .expect("state");
    let vault = vault.display();
    s.write(
        ".local/share/podstage/games.json",
        &format!(
            "{{\"sandbox\":\"stream-a\",\"started\":{STARTED},\"language\":\"en\",\"games\":[\
             {{\"id\":\"example-game\",\"name\":\"Example Game\",\"vault\":\"{vault}\",\
             \"lock\":\"{lock}\"}}]}}"
        ),
    );
}

/// The lines of the focused game's details.
fn details(s: &Scene) -> Vec<String> {
    let mut l = s.launcher();
    l.on(Action::Move(Dir::Right));
    l.on(Action::Hold(Button::Y));
    let panel = l.top().expect("details");
    panel.lines.iter().map(|(t, _)| t.clone()).collect()
}

const UNSYNCED: &str = "Saves of Example Game are not synced: they are in use.";

#[test]
fn saves_that_do_not_sync_here_never_read_as_in_sync() {
    podstage_testkit::covers!("F-LCH-06", "F-LCH-02");
    let s = Scene::new();
    synced(&s, "");
    assert!(details(&s).contains(&"saves in sync".to_owned()));

    // Started without save sync in this session.
    let record =
        |started: u64| format!("{{\"example-game\":{{\"since\":5,\"started\":{started}}}}}");
    s.write(".cache/podstage/saves-elsewhere.json", &record(STARTED - 1));
    assert!(
        details(&s).contains(&"saves in sync".to_owned()),
        "old session"
    );
    s.write(".cache/podstage/saves-elsewhere.json", &record(STARTED));
    let lines = details(&s);
    assert!(lines.contains(&UNSYNCED.to_owned()), "{lines:?}");
    assert!(!lines.contains(&"saves in sync".to_owned()), "{lines:?}");

    // Runs in another session: its saves sync there.
    let s = Scene::new();
    let lock = s.dir.path().join("game.lock");
    let held = fs::File::create(&lock).expect("lock");
    held.lock().expect("flock");
    synced(&s, &lock.display().to_string());
    let lines = details(&s);
    assert!(lines.contains(&UNSYNCED.to_owned()), "{lines:?}");
    assert!(!lines.contains(&"saves in sync".to_owned()), "{lines:?}");
}

#[test]
fn a_game_without_save_sync_has_no_saves_line() {
    podstage_testkit::covers!("F-LCH-06", "F-LCH-02");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.write(
        ".cache/podstage/saves-elsewhere.json",
        &format!("{{\"example-game\":{{\"since\":5,\"started\":{STARTED}}}}}"),
    );
    let lines = details(&s);
    assert!(!lines.contains(&UNSYNCED.to_owned()), "{lines:?}");
}

//! The game cycle: start, running, end, exit line, adoption, autostart.

mod common;

use std::fs;
use std::time::Duration;

use common::{STARTED, Scene, wait_for};
use podstage_launcher::games;
use podstage_launcher::procs;
use podstage_launcher::start::{Event, Flow};
use podstage_proto::GameId;

fn id() -> GameId {
    GameId::parse("example-game").expect("id")
}

fn flow(s: &Scene) -> Flow {
    Flow::new(s.setup())
}

/// The runner traps the signals it must never get, starts a marked game and
/// writes its post after it ends.
const RUNNER: &str = r#"
trap 'echo signalled > "$HOME/signalled"' TERM
PODSTAGE_SAVES_GAME=example-game sh -c 'echo $$ > "$HOME/game.pid"; exec sleep 60' &
wait
while kill -0 $! 2>/dev/null; do sleep 0.05; done
sleep 0.2
echo posted > "$HOME/posted"
"#;

#[test]
fn end_game_never_signals_the_runner() {
    podstage_testkit::covers!("F-LCH-05", "R-LCH-05", "T-LCH-03");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.stub(
        "example-game",
        &format!("export HOME='{}'\n{RUNNER}", s.home().display()),
    );
    let mut f = flow(&s);
    f.play(&id(), 0).expect("start");
    wait_for("the game", || s.file("game.pid").exists());
    assert!(f.end_game_blocking());
    assert!(
        s.file("posted").exists(),
        "End game waits for the runner's post"
    );
    assert!(!s.file("signalled").exists(), "the runner got a signal");
    wait_for("the end", || matches!(f.tick(1000), Event::Ended(_)));
}

#[test]
fn a_marked_game_that_ignores_term_is_killed() {
    podstage_testkit::covers!("F-LCH-05");
    let s = Scene::new();
    s.games(STARTED, "", &[("demo-racer", "Demo Racer")]);
    s.stub(
        "demo-racer",
        &format!(
            "export HOME='{}'\nPODSTAGE_SAVES_GAME=demo-racer sh -c \
             'trap \"\" TERM; echo $$ > \"$HOME/game.pid\"; while :; do sleep 0.1; done'\n",
            s.home().display()
        ),
    );
    let mut setup = s.setup();
    setup.times.grace = Duration::from_millis(300);
    let mut f = Flow::new(setup);
    f.play(&GameId::parse("demo-racer").expect("id"), 0)
        .expect("start");
    wait_for("the game", || s.file("game.pid").exists());
    assert!(f.end_game_blocking());
}

#[test]
fn one_game_at_a_time_and_a_held_launch_starts_nothing() {
    podstage_testkit::covers!("F-LCH-03");
    let s = Scene::new();
    s.games(
        STARTED,
        "",
        &[
            ("example-game", "Example Game"),
            ("demo-racer", "Demo Racer"),
        ],
    );
    for g in ["example-game", "demo-racer"] {
        s.sleeper(g);
    }
    fs::write(
        s.share().join("launch.json"),
        format!("{{\"app\":\"10\",\"state\":\"interstitial\",\"since\":{STARTED}}}"),
    )
    .expect("hold");
    let mut f = flow(&s);
    let refused = f.play(&id(), 0).expect_err("held");
    assert!(refused.contains("Steam"), "{refused}");
    assert!(f.run.is_none());
    // A hold of an earlier session is no hold.
    fs::write(
        s.share().join("launch.json"),
        "{\"app\":\"10\",\"state\":\"interstitial\",\"since\":1}",
    )
    .expect("stale");
    f.play(&id(), 0).expect("start");
    let second = f.play(&GameId::parse("demo-racer").expect("id"), 0);
    assert_eq!(
        second.expect_err("one at a time"),
        "Example Game is running."
    );
    s.await_sleeper("example-game");
}

#[test]
fn a_slow_start_is_reported_once_and_a_new_window_hides() {
    podstage_testkit::covers!("F-LCH-03", "R-LCH-03");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.sleeper("example-game");
    let windows = std::rc::Rc::new(std::cell::Cell::new(1u32));
    let mut setup = s.setup();
    let w = windows.clone();
    setup.windows = Box::new(move || (0..w.get()).map(|i| format!("0x{i}")).collect());
    let mut f = Flow::new(setup);
    f.play(&id(), 0).expect("start");
    assert_eq!(f.tick(29_000), Event::None);
    assert_eq!(f.tick(30_000), Event::Slow);
    assert_eq!(f.tick(31_000), Event::None);
    windows.set(2);
    assert_eq!(f.tick(32_000), Event::Window);
    assert_eq!(f.tick(33_000), Event::None);
    s.await_sleeper("example-game");
}

/// No window list holds a Wayland window: the focus it takes from the
/// launcher stands for it.
#[test]
fn a_lost_focus_is_the_games_window_only_while_one_is_awaited() {
    podstage_testkit::covers!("F-LCH-03", "R-LCH-03");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.sleeper("example-game");
    let mut f = flow(&s);
    // Nothing starts: a lost focus means nothing, then or later.
    f.focus(true);
    f.focus(false);
    assert_eq!(f.tick(0), Event::None);
    f.play(&id(), 0).expect("start");
    f.focus(false);
    assert_eq!(f.tick(500), Event::None, "never had it since the start");
    f.focus(true);
    assert_eq!(f.tick(1000), Event::None);
    // Back before the next look: no window that stays.
    f.focus(false);
    f.focus(true);
    assert_eq!(f.tick(1500), Event::None);
    f.focus(false);
    assert_eq!(f.tick(2000), Event::Window);
    // The game shows, a second window of it changes nothing.
    assert_eq!(f.tick(2500), Event::None);
    // The running overlay: its window maps without the focus, gets it, and
    // loses it to a new window of the game.
    f.watch_windows();
    f.focus(false);
    assert_eq!(f.tick(3000), Event::None);
    f.focus(true);
    assert_eq!(f.tick(3500), Event::None);
    f.focus(false);
    assert_eq!(f.tick(4000), Event::Window);
    s.await_sleeper("example-game");
}

#[test]
fn exit_line_from_this_start_only() {
    podstage_testkit::covers!("F-LCH-11", "T-LCH-04");
    let s = Scene::new();
    let home = s.home();
    s.write(
        ".cache/podstage/launcher.log",
        "--- launcher: start old 2023-01-01T00:00:00Z\npodstage: an older refusal\n\
         --- launcher: start example-game 2023-01-02T00:00:00Z\nnoise\n\
         podstage: the prefix lock is held\n",
    );
    let line = |status, secs| {
        let said = procs::last_start(&home);
        procs::exit_line("en", status, secs, "Example Game", &said)
    };
    assert_eq!(line(75, 1.0), "the prefix lock is held");
    assert_eq!(line(2, 1.0), "the prefix lock is held");
    // A game that ran and exits with those statuses is no refusal.
    assert_eq!(line(75, 100.0), "");
    assert_eq!(line(2, 3600.0), "");
    assert_eq!(line(0, 3.4), "Example Game ended after 3 s");
    assert_eq!(line(0, 100.0), "");
    s.write(
        ".cache/podstage/launcher.log",
        "podstage: an older refusal\n--- launcher: start example-game x\n",
    );
    assert_eq!(line(75, 1.0), "Example Game runs elsewhere");
    assert_eq!(line(2, 1.0), "Example Game could not start");
}

#[test]
fn an_adopted_game_needs_this_sessions_stamp_and_a_live_runner() {
    podstage_testkit::covers!("F-LCH-10", "R-LCH-07");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    let me = std::process::id();
    let start = podstage_core::sys::Procs::start_time(&podstage_core::sys::SystemProcs::new(), me);
    let podstage_core::sys::ProcRead::Found(start) = start else {
        panic!("own start time");
    };
    let record = |started: u64, pid_start: u64| {
        format!(
            "{{\"id\":\"example-game\",\"name\":\"Example Game\",\
             \"since\":\"2023-01-01T00:00:00+00:00\",\"pid\":{me},\
             \"pid_start\":{pid_start},\"started\":{started}}}"
        )
    };
    for stale in [record(STARTED + 1, start), record(STARTED, start + 1)] {
        s.write(".cache/podstage/playing.json", &stale);
        assert!(!flow(&s).adopt(0), "{stale}");
    }
    s.write(".cache/podstage/playing.json", &record(STARTED, start));
    let mut f = flow(&s);
    assert!(f.adopt(0));
    assert!(f.run.as_ref().expect("run").window, "it counts as shown");
}

#[test]
fn autostart_once_per_session() {
    podstage_testkit::covers!("F-LCH-10", "R-LCH-08");
    let s = Scene::new();
    s.games(STARTED, "example-game", &[("example-game", "Example Game")]);
    s.stub("example-game", "exit 0\n");
    let due = || games::autostart_due(&games::load(&s.home()), &s.home());
    assert_eq!(due(), Some(id()));
    assert_eq!(
        fs::read_to_string(s.file(".cache/podstage/launcher-autostart")).expect("mark"),
        STARTED.to_string()
    );
    assert_eq!(due(), None, "a restarted launcher does not start it again");
    s.games(
        STARTED + 1,
        "example-game",
        &[("example-game", "Example Game")],
    );
    assert_eq!(due(), Some(id()), "the next session does");
    s.games(0, "example-game", &[("example-game", "Example Game")]);
    assert_eq!(due(), None, "no stamp, no autostart");
    // An unwritable mark starts nothing.
    s.games(
        STARTED + 2,
        "example-game",
        &[("example-game", "Example Game")],
    );
    fs::remove_file(s.file(".cache/podstage/launcher-autostart")).expect("mark");
    fs::create_dir(s.file(".cache/podstage/launcher-autostart")).expect("folder");
    assert_eq!(due(), None);
}

#[test]
fn the_games_list_is_read_leniently() {
    podstage_testkit::covers!("F-LCH-02", "R-LCH-02");
    let s = Scene::new();
    assert!(games::load(&s.home()).games.is_empty(), "a missing list");
    s.write(
        ".local/share/podstage/games.json",
        r#"{"started":5,"extra":1,"games":[{"name":"no id"},{"id":"example-game","new":true},
           {"id":"demo-racer","name":"Demo Racer","startable_nosteam":false}]}"#,
    );
    let lib = games::load(&s.home());
    let names: Vec<&str> = games::all_games(&lib)
        .iter()
        .map(|g| g.name.as_str())
        .collect();
    assert_eq!(names, ["Demo Racer", "example-game"]);
    let racer = lib
        .game(&GameId::parse("demo-racer").expect("id"))
        .expect("racer");
    assert!(!racer.startable);
    assert_eq!(games::reason_text("en", racer), "needs Big Picture");
    s.write(".local/share/podstage/games.json", "not json");
    assert!(games::load(&s.home()).games.is_empty());
}

/// A game whose start file is gone from the host, as the start lists it:
/// not startable, and the line says why in the session's language.
#[test]
fn a_game_gone_from_the_host_says_so_at_once() {
    podstage_testkit::covers!("F-LCH-02", "F-LCH-03");
    let s = Scene::new();
    for (lang, line) in [
        (
            "en",
            "not installed on the host; a drive mounted later counts from the next session start",
        ),
        (
            "de",
            "fehlt auf dem Host; ein später eingehängtes Laufwerk zählt ab der nächsten Session",
        ),
    ] {
        let list = serde_json::json!({
            "version": 1, "sandbox": "stream-a", "started": STARTED, "language": lang,
            "games": [{"id": "demo-racer", "name": "Demo Racer", "startable": false,
                "startable_nosteam": false, "reason_code": "",
                "reason": "not installed on the host; a drive mounted later counts from the \
                           next session start"}],
        });
        s.write(".local/share/podstage/games.json", &list.to_string());
        let id = GameId::parse("demo-racer").expect("id");
        let lib = games::load(&s.home());
        let racer = lib.game(&id).expect("racer");
        assert!(!racer.startable);
        assert_eq!(games::reason_text(lang, racer), line);
        assert_eq!(s.launcher().flow.play(&id, 0), Err(line.to_owned()));
    }
}

#[test]
fn recently_played_is_last_ended_first_and_at_most_six() {
    podstage_testkit::covers!("F-LCH-02");
    let s = Scene::new();
    let games: Vec<(String, String)> = (0..8)
        .map(|i| (format!("game-{i}"), format!("Game {i}")))
        .collect();
    let refs: Vec<(&str, &str)> = games
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    s.games(STARTED, "", &refs);
    let played: String = (0..8)
        .map(|i| format!("\"game-{i}\":\"2023-01-0{}T00:00:00+00:00\"", i + 1))
        .collect::<Vec<_>>()
        .join(",");
    s.write(
        ".local/share/podstage/played.json",
        &format!("{{{played}}}"),
    );
    let lib = games::load(&s.home());
    let recent: Vec<String> = games::recent(&lib, &games::read_played(&s.home()))
        .iter()
        .map(|g| g.name.clone())
        .collect();
    assert_eq!(
        recent,
        ["Game 7", "Game 6", "Game 5", "Game 4", "Game 3", "Game 2"]
    );
}

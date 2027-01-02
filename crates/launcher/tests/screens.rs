//! The screens: what the pad does on them, and one picture drawn by SDL.

mod common;

use common::{STARTED, Scene};
use podstage_launcher::overlay::{Choice, Kind};
use podstage_launcher::window::{self, Window};
use podstage_sdlui::input::Button;
use podstage_sdlui::{Action, Dir};

#[test]
fn test_parse_top_level_ids() {
    podstage_testkit::covers!("R-LCH-03");
    let text = "xwininfo: Window id: 0x1 (the root window)\n\n  Root window id: 0x1\n  2 children:\n     0x200001 \"a\": ()  10x10+0+0\n     0x400002 (has no name): ()\n";
    let ids: Vec<String> = window::parse_top_level(text).into_iter().collect();
    assert_eq!(ids, ["0x200001", "0x400002"]);
}

#[test]
fn menu_details_questions_and_holds() {
    podstage_testkit::covers!("F-LCH-02", "F-LCH-06", "F-LCH-07", "F-LCH-08");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    let mut l = s.launcher();
    l.on(Action::Hold(Button::Y));
    assert_eq!(l.top().expect("details").kind, Kind::Details);
    l.on(Action::Back);
    assert!(l.top().is_none());

    l.on(Action::Menu);
    let menu = l.top().expect("menu");
    assert_eq!(menu.buttons[menu.focus].1, Choice::Close);
    assert!(
        !menu.buttons.iter().any(|(_, c)| *c == Choice::Conflicts),
        "none open"
    );
    l.on(Action::Menu);
    assert!(l.top().is_none(), "Menu closes the menu");

    l.on(Action::Menu);
    for _ in 0..8 {
        l.on(Action::Move(Dir::Down));
    }
    l.on(Action::Confirm);
    let q = l.top().expect("question");
    assert_eq!(q.kind, Kind::Question);
    assert_eq!(
        q.buttons[q.focus].1,
        Choice::Cancel,
        "the focus starts on no"
    );
    l.on(Action::Confirm);
    assert_eq!(l.top().expect("menu").kind, Kind::Menu);
}

/// Select held is the button of everybody without one of their own: the bar
/// names it, unless the host turned it off.
#[test]
fn the_bar_names_the_button_that_ends_a_game() {
    podstage_testkit::covers!("F-LCH-02");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    let note = || s.launcher().hints().note;
    assert_eq!(note(), "Steam button or hold Select: end game");
    let path = s.file(".local/share/podstage/games.json");
    let doc = std::fs::read_to_string(&path).expect("games.json");
    std::fs::write(&path, doc.replace("2000", "0")).expect("games.json");
    assert_eq!(note(), "Steam button: end game");
}

#[test]
fn volume_moves_in_steps_of_five() {
    podstage_testkit::covers!("F-LCH-07", "R-LCH-10");
    let s = Scene::new();
    s.games(STARTED, "", &[]);
    let run = std::sync::Arc::new(podstage_testkit::FakeRun::new());
    run.on("pactl", [""; 0]).ok("");
    let mut setup = s.setup();
    setup.runner = run.clone();
    let mut l = podstage_launcher::app::Launcher::new(setup);
    l.on(Action::Menu);
    l.on(Action::Move(Dir::Down));
    l.on(Action::Move(Dir::Left));
    l.on(Action::Move(Dir::Left));
    let menu = l.top().expect("menu");
    assert!(menu.buttons[menu.focus].0.contains("90 %"), "{menu:?}");
    let last = run.calls().pop().expect("call");
    assert!(
        last.display().ends_with("@DEFAULT_SINK@ 90%"),
        "{}",
        last.display()
    );
}

#[test]
fn guide_opens_the_running_overlay_and_grabs() {
    podstage_testkit::covers!("F-LCH-04", "R-LCH-04");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.sleeper("example-game");
    let mut l = s.launcher();
    l.guide();
    assert!(l.top().is_none(), "no game, Guide does nothing");
    l.on(Action::Confirm);
    assert_eq!(l.top().expect("starting").kind, Kind::Starting);
    l.guide();
    assert_eq!(l.top().expect("running").kind, Kind::Running);
    assert!(l.visible() && l.grabbed());
    l.on(Action::Back);
    assert!(!l.grabbed(), "closing the overlay releases the pads");
    l.on(Action::Hold(Button::Y));
    assert!(l.top().expect("starting").kind == Kind::Starting);
    s.await_sleeper("example-game");
}

#[test]
fn a_game_that_ends_returns_home_with_its_line() {
    podstage_testkit::covers!("F-LCH-11", "F-LCH-04");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.stub("example-game", "echo 'podstage: not here' >&2\nexit 2\n");
    let l = s.play_to_end();
    assert_eq!(l.note(), "not here");
    assert!(l.visible());
}

/// SDL belongs to the thread that started it: one test draws every screen.
#[test]
fn every_screen_is_drawn() {
    podstage_testkit::covers!("F-LCH-01", "F-LCH-02");
    let s = Scene::new();
    // A broken cover draws the screens without it.
    s.write(
        ".local/share/podstage/games.json",
        "{\"games\":[{\"id\":\"example-game\",\"name\":\"Example Game\",\
         \"art\":{\"grid\":\"art/broken.jpg\"}}]}",
    );
    s.write(".local/share/podstage/art/broken.jpg", "not a picture");
    podstage_sdlui::headless();
    let launcher = std::rc::Rc::new(std::cell::RefCell::new(s.launcher()));
    let mut w = Window::new(launcher.clone(), 1280, 800, false).expect("window");
    let home = w.shot().expect("home");
    launcher.borrow_mut().on(Action::Menu);
    let menu = w.shot().expect("menu");
    assert!(
        (0..1280)
            .step_by(16)
            .any(|x| home.pixel(x, 400) != menu.pixel(x, 400)),
        "the menu covers the home screen"
    );
    launcher.borrow_mut().on(Action::Back);
    launcher.borrow_mut().on(Action::Hold(Button::Y));
    w.shot().expect("details");
}

//! Every launcher screen drawn offscreen at the reference size and at
//! 1920x1080 with neutral games and made-up art. With `PODSTAGE_UI_SHOTS`
//! set to a folder, each picture is written there as PNG for a look. One
//! test: SDL belongs to the thread that started it.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{STARTED, Scene};
use podstage_launcher::details::{self, Facts};
use podstage_launcher::games::{self, Save};
use podstage_launcher::overlay::Panel;
use podstage_launcher::window::Window;
use podstage_sdlui::input::Button;
use podstage_sdlui::theme::color::{self, Color};
use podstage_sdlui::widgets::{Frame, Image};
use podstage_sdlui::{Action, Cache, Dir, Next, Options, Rect, Screen, Shot, Ui};
use serde_json::json;

/// Made-up art: a dusk sky over two hills and a moon.
struct Art(Color, Color);

impl Screen for Art {
    fn view(&self, f: &mut Frame) {
        let (w, h) = (f.width(), f.height());
        f.gradient(Rect::new(0.0, 0.0, w, h), 0.0, self.0, self.1);
        f.circle(w * 0.7, h * 0.28, h * 0.08, Color(0xf4, 0xe3, 0xb5));
        let hill = Color(0x1b, 0x2a, 0x2f);
        f.triangle([(-w * 0.2, h), (w * 0.35, h * 0.62), (w * 0.9, h)], hill);
        f.triangle(
            [(w * 0.3, h), (w * 0.85, h * 0.7), (w * 1.4, h)],
            color::BACKGROUND,
        );
    }

    fn on(&mut self, _: Action) -> Next {
        Next::Stay
    }
}

/// `screen` drawn at `width` x `height` pixels.
fn draw(screen: impl Screen + 'static, width: u32, height: u32) -> Shot {
    podstage_sdlui::headless();
    let options = Options {
        title: "shot".into(),
        width,
        height,
        fullscreen: false,
    };
    let mut ui = Ui::new(options, Box::new(screen)).expect("window");
    let creator = ui.textures();
    let mut cache = Cache::new(&creator).expect("cache");
    ui.shot(&mut cache).expect("shot")
}

/// The PNG of `art` at `width` x `height` pixels.
fn paint(art: Art, width: u32, height: u32) -> Vec<u8> {
    draw(art, width, height).png().expect("png")
}

/// A panel over the scrim, as the launcher shows it.
struct Over(Panel);

impl Screen for Over {
    fn view(&self, f: &mut Frame) {
        f.scrim();
        self.0.view(f);
    }

    fn on(&mut self, _: Action) -> Next {
        Next::Stay
    }
}

/// The details of a game whose last start left five long log lines: the
/// rows are cut at the panel's edge and the panel ends above the foot.
fn failed_details(s: &Scene, out: Option<&std::path::Path>) {
    let library = games::load(&s.home());
    let game = library.games.first().expect("a game").clone();
    let art = Image::from_png(&paint(
        Art(Color(0x3b, 0x4f, 0x8c), Color(0xc0, 0x6c, 0x5a)),
        400,
        600,
    ))
    .expect("art");
    let failure: Vec<String> = (1..=5)
        .map(|i| {
            format!(
                "podstage-run: step {i} of the start failed, the runner left the library \
                 folder without a window and exited with status {i}"
            )
        })
        .collect();
    let facts = Facts {
        art: Some(art),
        save: Save::None,
        elsewhere: false,
        failure: &failure,
    };
    let panel = details::details("en", &game, facts);
    for (width, height) in [(1280, 800), (1920, 1080)] {
        let shot = draw(Over(panel.clone()), width, height);
        let foot = height - 8;
        assert_eq!(
            shot.pixel(width / 2, foot),
            shot.pixel(4, foot),
            "the panel ends above the foot"
        );
        if let Some(dir) = out {
            let file = dir.join(format!("launcher-details-failed-{width}x{height}.png"));
            std::fs::write(file, shot.png().expect("png")).expect("write");
        }
    }
}

fn scene() -> Scene {
    let s = Scene::new();
    let dusk = (Color(0x3b, 0x4f, 0x8c), Color(0xc0, 0x6c, 0x5a));
    let grid = paint(Art(dusk.0, dusk.1), 400, 600);
    let hero = paint(Art(dusk.0, dusk.1), 1280, 400);
    for (rel, bytes) in [("art/grid.png", grid), ("art/hero.png", hero)] {
        let path = s.file(&format!(".local/share/podstage/{rel}"));
        std::fs::create_dir_all(path.parent().expect("parent")).expect("art folder");
        std::fs::write(path, bytes).expect("art");
    }
    let games = json!({
        "version": 1, "sandbox": "stream-a", "started": STARTED,
        "language": "en", "guide_hold_ms": 2000, "autostart": "",
        "games": [
            {"id": "example-game", "name": "Example Game", "kind": "native",
             "art": {"grid": "art/grid.png", "hero": "art/hero.png"}},
            {"id": "example-puzzle", "name": "Example Puzzle", "kind": "proton"},
            {"id": "example-racer", "name": "Example Racer", "kind": "native"},
            {"id": "gone-quest", "name": "Gone Quest", "kind": "native",
             "startable": false, "startable_nosteam": false, "reason_code": "",
             "reason": "not installed on the host; a drive mounted later counts from the next session start"},
        ],
    });
    s.write(".local/share/podstage/games.json", &games.to_string());
    s.write(
        ".local/share/podstage/played.json",
        "{\"example-game\": \"2026-12-20T18:00:00Z\"}",
    );
    s.sleeper("example-racer");
    s
}

#[test]
fn every_launcher_screen_draws_at_both_sizes() {
    podstage_testkit::covers!("F-LCH-06");
    let s = scene();
    let out = std::env::var_os("PODSTAGE_UI_SHOTS").map(std::path::PathBuf::from);
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).expect("shot folder");
    }
    failed_details(&s, out.as_deref());
    let down = Action::Move(Dir::Down);
    let right = Action::Move(Dir::Right);
    let gone = vec![down.clone(), right.clone(), right.clone(), right];
    let scenes: [(&str, Vec<Action>); 8] = [
        ("home", vec![]),
        ("gone", gone.clone()),
        (
            "gone-details",
            [gone, vec![Action::Hold(Button::Y)]].concat(),
        ),
        ("menu", vec![Action::Menu]),
        (
            "about",
            vec![Action::Menu, down.clone(), down.clone(), Action::Confirm],
        ),
        (
            "end-session",
            vec![
                Action::Menu,
                down.clone(),
                down.clone(),
                down,
                Action::Confirm,
            ],
        ),
        ("details", vec![Action::Hold(Button::Y)]),
        (
            "starting",
            vec![
                Action::Move(Dir::Down),
                Action::Move(Dir::Right),
                Action::Move(Dir::Right),
                Action::Confirm,
            ],
        ),
    ];
    for (width, height) in [(1280, 800), (1920, 1080)] {
        for (name, actions) in &scenes {
            let launcher = Rc::new(RefCell::new(s.launcher()));
            for a in actions {
                launcher.borrow_mut().on(a.clone());
            }
            if *name == "starting" {
                s.await_sleeper("example-racer");
            }
            podstage_sdlui::headless();
            let mut w = Window::new(launcher.clone(), width, height, false).expect("window");
            let shot = w.shot().expect("shot");
            // The hint bar's strip differs from the page above it.
            assert_ne!(
                shot.pixel(4, height - 4),
                shot.pixel(4, height / 2),
                "{name}"
            );
            if let Some(dir) = &out {
                let file = dir.join(format!("launcher-{name}-{width}x{height}.png"));
                std::fs::write(file, shot.png().expect("png")).expect("write");
            }
        }
    }
}

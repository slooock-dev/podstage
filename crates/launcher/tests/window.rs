//! The window loop: what the pads do reaches the launcher only while it
//! shows, their grab ends with the overlay that took it, and a fullscreen
//! window covers its display.

mod common;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use common::{STARTED, Scene, wait_for};
use podstage_launcher::app::Launcher;
use podstage_launcher::pads::{Backend, Pads, Probe, Ranges};
use podstage_launcher::window::Window;
use podstage_sdlui::{Cache, sdl3};

const A: u16 = 0x130;
const B: u16 = 0x131;
const START: u16 = 0x13b;
const GUIDE: u16 = 0x13c;

/// Every node is a pad; its grabs are recorded.
#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Vec<bool>>>);

impl Backend for Fake {
    type Dev = File;
    fn probe(&self, path: &Path) -> Probe<File> {
        let ranges = Ranges {
            x: (-32768, 32767),
            y: (-32768, 32767),
        };
        Probe::Pad(File::open(path).expect("node"), ranges)
    }
    fn grab(&self, _: &File, on: bool) {
        self.0.borrow_mut().push(on);
    }
}

/// A press and release of `code` on the node.
fn press(node: &PathBuf, code: u16) {
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(node)
        .expect("node");
    for value in [1i32, 0] {
        let mut e = [0u8; 24];
        e[16..18].copy_from_slice(&1u16.to_ne_bytes());
        e[18..20].copy_from_slice(&code.to_ne_bytes());
        e[20..24].copy_from_slice(&value.to_ne_bytes());
        f.write_all(&e).expect("write");
    }
}

struct Loop<'c> {
    window: Window,
    pads: Pads<Fake>,
    cache: Cache<'c>,
    launcher: Rc<RefCell<Launcher>>,
}

impl Loop<'_> {
    fn step(&mut self) {
        assert!(
            self.window
                .step(&mut self.pads, &mut self.cache)
                .expect("step")
        );
    }

    /// Enough rounds that whatever was pressed has acted.
    fn settle(&mut self) {
        for _ in 0..5 {
            self.step();
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&Launcher) -> bool) {
        wait_for(what, || {
            self.step();
            done(&self.launcher.borrow())
        });
    }
}

#[test]
fn a_hidden_launcher_leaves_the_pads_to_the_game() {
    podstage_testkit::covers!("F-LCH-04", "R-LCH-04");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    s.stub(
        "example-game",
        "while [ ! -e \"$0.stop\" ]; do sleep 0.05; done\n",
    );
    let windows = Rc::new(Cell::new(1u32));
    let mut setup = s.setup();
    let w = windows.clone();
    setup.windows = Box::new(move || {
        (0..w.get())
            .map(|i| format!("0x{i}"))
            .collect::<BTreeSet<_>>()
    });
    let launcher = Rc::new(RefCell::new(Launcher::new(setup)));

    let dir = tempfile::tempdir().expect("dir");
    let node = dir.path().join("event0");
    fs::write(&node, []).expect("node");
    let fake = Fake::default();
    let grabs = fake.0.clone();

    podstage_sdlui::headless();
    let window = Window::new(launcher.clone(), 1280, 800, false).expect("window");
    let creator = window.textures();
    let mut l = Loop {
        pads: Pads::new(dir.path(), fake),
        cache: Cache::new(&creator).expect("cache"),
        window,
        launcher: launcher.clone(),
    };

    l.settle();
    press(&node, A);
    l.until("the start", |a| a.flow.run.is_some());
    windows.set(2);
    l.until("the game's window", |a| !a.visible());
    assert!(grabs.borrow().is_empty(), "never grabbed for the game");

    // The game's presses do nothing here.
    press(&node, START);
    press(&node, A);
    l.settle();
    assert!(launcher.borrow().top().is_none(), "acted while hidden");
    assert!(!launcher.borrow().visible());

    // Guide takes the pads, going back gives them up.
    press(&node, GUIDE);
    l.until("the overlay", |a| a.visible() && a.grabbed());
    l.settle();
    assert_eq!(*grabs.borrow(), [true]);
    press(&node, B);
    l.until("the game again", |a| !a.visible());
    l.settle();
    assert_eq!(*grabs.borrow(), [true, false], "kept the grab");
    press(&node, START);
    l.settle();
    assert!(launcher.borrow().top().is_none(), "acted while hidden");

    // A window that no list holds takes the keyboard focus from the
    // overlay, as a Wayland game does: released, and the game shows.
    press(&node, GUIDE);
    l.until("the overlay", |a| a.grabbed());
    l.settle();
    let sdl = sdl3::init().expect("sdl");
    let video = sdl.video().expect("video");
    let mut game = video.window("game", 640, 400).build().expect("game");
    assert!(game.show() && game.raise(), "no focus");
    l.until("the game's focus", |a| !a.visible() && !a.grabbed());
    l.settle();
    assert_eq!(*grabs.borrow(), [true, false, true, false]);
    drop(game);

    // The game ends under the overlay: released, and the launcher's again.
    press(&node, GUIDE);
    l.until("the overlay", |a| a.grabbed());
    l.settle();
    fs::write(
        s.file(".local/share/podstage/launchers/example-game.sh.stop"),
        "",
    )
    .expect("stop");
    l.until("the end", |a| a.flow.run.is_none() && a.visible());
    l.settle();
    assert_eq!(*grabs.borrow(), [true, false].repeat(3));
    press(&node, START);
    l.until("the menu", |a| a.top().is_some());

    // Fullscreen covers the display, whatever size was asked for. SDL
    // belongs to this thread, so this is checked here.
    drop(l);
    let mut window = Window::new(launcher, 640, 400, true).expect("window");
    assert!(window.covers_display());
}

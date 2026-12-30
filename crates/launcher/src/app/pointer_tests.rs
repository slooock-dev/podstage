//! A click held across a change of the games list, through the router as the
//! window drives it.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use podstage_core::run::SystemRunner;
use podstage_core::sys::SystemProcs;
use podstage_proto::GameId;
use podstage_sdlui::input::Raw;
use podstage_sdlui::scale::BASE_HEIGHT;
use podstage_sdlui::{Action, Frame, Hints, Next, Router, Screen};

use super::{Launcher, Setup};
use crate::menu;
use crate::overlay::{self, Kind};
use crate::procs::Times;

const WIDTH: f32 = 1152.0;

struct Front(Rc<RefCell<Launcher>>);

impl Screen for Front {
    fn view(&self, f: &mut Frame) {
        self.0.borrow().view(f);
    }

    fn on(&mut self, a: Action) -> Next {
        self.0.borrow_mut().on(a);
        Next::Redraw
    }

    fn point(&mut self, id: usize) {
        self.0.borrow_mut().point(id);
    }

    fn hints(&self) -> Option<Hints> {
        Some(self.0.borrow().hints())
    }
}

fn id(name: &str) -> GameId {
    serde_json::from_value(serde_json::json!(name)).expect("id")
}

fn ids(names: &[&str]) -> Vec<GameId> {
    names.iter().map(|n| id(n)).collect()
}

/// A HOME with the games `stream-a` to `stream-c`, each a stub that runs on.
fn home(dir: &Path) {
    let data = dir.join(".local/share/podstage");
    fs::create_dir_all(data.join("launchers")).expect("data folder");
    let names = ["stream-a", "stream-b", "stream-c"];
    let records: Vec<_> = names
        .iter()
        .map(|n| serde_json::json!({ "id": n, "name": n, "kind": "native" }))
        .collect();
    let doc = serde_json::json!({
        "version": 1, "sandbox": "stream-a", "started": 1_700_000_000u64,
        "language": "en", "guide_hold_ms": 2000, "autostart": "",
        "games": records,
    });
    fs::write(data.join("games.json"), doc.to_string()).expect("games");
    for name in names {
        let stub = data.join(format!("launchers/{name}.sh"));
        podstage_testkit::script(&stub, "#!/bin/sh\n: > \"$0.ran\"\nexec sleep 5\n");
    }
}

fn launcher(dir: &Path) -> Launcher {
    home(dir);
    Launcher::new(Setup {
        home: dir.to_path_buf(),
        share: dir.join("share"),
        runner: Arc::new(SystemRunner),
        procs: Arc::new(SystemProcs::new()),
        windows: Box::new(BTreeSet::new),
        lang: None,
        times: Times {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
            post_wait: Duration::from_secs(10),
        },
    })
}

/// A place where the pointer finds the game `name`, seen by the focus leaving
/// `other` for it.
fn place(router: &mut Router, l: &Rc<RefCell<Launcher>>, name: &str, other: &str) -> (f32, f32) {
    for y in (0..BASE_HEIGHT as u32).step_by(8) {
        for x in (0..WIDTH as u32).step_by(8) {
            let (x, y) = (x as f32, y as f32);
            l.borrow_mut().rows.focus_game(&id(other));
            router.input(Raw::PointerMove { x: 1.0, y: 1.0 }, 0);
            router.input(Raw::PointerMove { x, y }, 0);
            if l.borrow().rows.focused() == Some(&id(name)) {
                return (x, y);
            }
        }
    }
    panic!("no tile of {name}");
}

/// A launcher with a press held on a tile, the release still to come.
struct Held {
    dir: tempfile::TempDir,
    l: Rc<RefCell<Launcher>>,
    router: Router,
    at: (f32, f32),
}

impl Held {
    /// Presses the tile of `held` in the rows `recent` and `all`.
    fn press(recent: &[&str], all: &[&str], held: &str) -> Held {
        let dir = tempfile::tempdir().expect("temp dir");
        let l = Rc::new(RefCell::new(launcher(dir.path())));
        l.borrow_mut().rows.set(ids(recent), ids(all));
        let mut router = Router::new(Box::new(Front(l.clone())));
        router.frame(WIDTH, 0);
        let mut listed = recent.iter().chain(all);
        let other = listed.find(|n| **n != held).expect("a second game");
        let (x, y) = place(&mut router, &l, held, other);
        router.input(Raw::PointerDown { x, y }, 0);
        Held {
            dir,
            l,
            router,
            at: (x, y),
        }
    }

    fn release(&mut self) {
        let (x, y) = self.at;
        self.router.input(Raw::PointerUp { x, y }, 0);
    }

    /// The game that started, once its stub runs.
    fn started(&self) -> Option<GameId> {
        let started = self.l.borrow().flow.run.as_ref().map(|r| r.id.clone());
        if let Some(game) = &started {
            let ran = format!(".local/share/podstage/launchers/{game}.sh.ran");
            let ran = self.dir.path().join(ran);
            podstage_testkit::wait::until("the stub", || ran.exists());
        }
        started
    }
}

/// Presses the tile of `held`, changes the list to `later`, releases. Returns
/// the game that started.
fn click_across(before: &[&str], held: &str, later: &[&str]) -> Option<GameId> {
    let mut h = Held::press(&[], before, held);
    h.l.borrow_mut().rows.set(Vec::new(), ids(later));
    h.release();
    h.started()
}

#[test]
fn test_a_click_across_an_inserted_game_starts_the_pressed_one() {
    podstage_testkit::covers!("F-LCH-02");
    let started = click_across(
        &["stream-b", "stream-c"],
        "stream-b",
        &["stream-a", "stream-b", "stream-c"],
    );
    assert_eq!(started, Some(id("stream-b")));
}

#[test]
fn test_a_click_on_a_removed_game_starts_nothing() {
    podstage_testkit::covers!("F-LCH-02");
    let started = click_across(
        &["stream-a", "stream-b"],
        "stream-b",
        &["stream-a", "stream-c"],
    );
    assert_eq!(started, None);
}

#[test]
fn test_a_click_on_a_game_that_left_recently_played_starts_it() {
    podstage_testkit::covers!("F-LCH-02");
    let all = ["stream-a", "stream-b", "stream-c"];
    let mut h = Held::press(&["stream-b", "stream-c"], &[], "stream-b");
    h.l.borrow_mut().rows.set(ids(&["stream-c"]), ids(&all));
    h.release();
    assert_eq!(h.started(), Some(id("stream-b")));
}

#[test]
fn test_a_click_on_a_tile_under_a_new_panel_presses_no_button() {
    podstage_testkit::covers!("F-LCH-02", "F-LCH-07");
    let mut h = Held::press(&[], &["stream-a", "stream-b"], "stream-b");
    h.l.borrow_mut().on(Action::Menu);
    h.release();
    assert_eq!(h.l.borrow().top().map(|p| p.kind), Some(Kind::Menu));
    assert_eq!(h.started(), None);
}

#[test]
fn test_a_missed_click_does_not_swallow_a_later_confirm() {
    podstage_testkit::covers!("F-LCH-02", "F-LCH-07");
    let mut h = Held::press(&[], &["stream-a", "stream-b"], "stream-b");
    // A panel without buttons: the router drops the confirm of the release.
    let starting = overlay::starting("en", "stream-a", false);
    h.l.borrow_mut().open(starting);
    h.release();
    h.l.borrow_mut().close();
    h.l.borrow_mut().open(menu::menu("en", false, 50));
    h.l.borrow_mut().on(Action::Confirm);
    assert!(h.l.borrow().top().is_none(), "Close was not pressed");
}

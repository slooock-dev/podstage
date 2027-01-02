//! A client that knows several hosts: its start page, what one host does
//! to the others (nothing), and how hosts come and go.

mod support;
// How hosts come and go; the view of all their games; what they offer as an
// update; the pointer and the scrolling of their tiles.
#[path = "several/change.rs"]
mod change;
#[path = "several/games.rs"]
mod games;
#[path = "several/offer.rs"]
mod offer;
// The list with Steam's games, the page of what is not installed and the page
// of one game.
#[path = "several/install.rs"]
mod install;
#[path = "several/one.rs"]
mod one;
#[path = "several/steam.rs"]
mod steam;
#[path = "several/stock.rs"]
mod stock;
#[path = "several/tiles.rs"]
mod tiles;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use podstage_remote::args::StartMode;
use podstage_remote::flow::Status;
use podstage_remote::screens::{App, Overlay, Page, PcRow, Pick, Shell};
use podstage_remote::state::{ClientState, Known};
use podstage_sdlui::{Action, Dir, Router};
use podstage_testkit::covers;
use serde_json::json;
use support::client::*;
use support::*;

const ANSWERS: u8 = 0;
/// Every request is dropped.
const SILENT: u8 = 1;
/// The device was removed there.
const REFUSES: u8 = 2;
/// No request is answered until the mode changes.
const HANGS: u8 = 3;

/// A host of the name `name`, its sandboxes and how it answers now.
struct Side {
    host: FakeHost,
    name: &'static str,
    mode: Arc<AtomicU8>,
}

impl Side {
    fn new(name: &'static str, sandboxes: &'static [&'static str]) -> Side {
        Side::with(name, sandboxes, |_| None)
    }

    /// `own` answers what it wants to before the host does.
    fn with(
        name: &'static str,
        sandboxes: &'static [&'static str],
        own: impl Fn(&Req) -> Option<Answer> + Send + Sync + 'static,
    ) -> Side {
        let mode = Arc::new(AtomicU8::new(ANSWERS));
        let now = mode.clone();
        let host = FakeHost::start(move |r: &Req| {
            let end = std::time::Instant::now() + WAIT;
            while now.load(Ordering::SeqCst) == HANGS && std::time::Instant::now() < end {
                std::thread::sleep(PAUSE);
            }
            match now.load(Ordering::SeqCst) {
                SILENT => return dropped(),
                REFUSES if r.auth.is_some() => return refuse(401, "unauthorized", json!({})),
                _ => {}
            }
            if let Some(answer) = own(r) {
                return answer;
            }
            match r.path.as_str() {
                "/api/v1/hello" => {
                    let mut h = hello();
                    h["host"] = json!(name);
                    ok(h)
                }
                "/api/v1/state" => {
                    let all = sandboxes.iter().map(|s| sandbox(s, true, json!([])));
                    ok(state(vec![], all.collect()))
                }
                "/api/v1/auth/pair" => ok(json!({"token": format!("token-{name}")})),
                "/api/v1/sandboxes" => refuse(403, "manage_only", json!({})),
                _ => plain(false)(r),
            }
        });
        Side { host, name, mode }
    }

    fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }

    fn known(&self) -> Known {
        Known {
            host: self.host.base.clone(),
            token: format!("token-{}", self.name),
            device: "tablet".to_owned(),
            name: self.name.to_owned(),
            cert: None,
            wake: None,
        }
    }

    fn address(&self) -> &str {
        self.host.base.trim_start_matches("http://")
    }

    /// Every token this host was sent is its own.
    fn check_tokens(&self) {
        let own = format!("Bearer token-{}", self.name);
        for r in self.host.requests() {
            assert!(r.auth.as_ref().is_none_or(|t| *t == own), "{r:?}");
        }
    }
}

fn dropped() -> Answer {
    Answer {
        status: 0,
        headers: String::new(),
        body: Vec::new(),
    }
}

/// The saved state of a client signed in at `sides`, the first used last.
fn state_of(sides: &[&Side], home: &Home) -> ClientState {
    let mut state = ClientState::default();
    for side in sides.iter().rev() {
        let before = state.host.clone();
        let name = sides.iter().find(|s| s.host.base == before);
        let name = name.map_or("", |s| s.name);
        state.use_first(side.known(), Some(name));
    }
    state.save(&home.dirs().state_file()).expect("save");
    state
}

fn saved(home: &Home) -> ClientState {
    ClientState::load(&home.dirs().state_file())
}

fn client(sides: &[&Side], home: &Home) -> Client {
    Client::of(state_of(sides, home), home)
}

/// The texts of the page. The app is taken for the drawing and given back.
fn texts(app: App) -> (App, Vec<String>) {
    let app = Rc::new(RefCell::new(app));
    let mut router = Router::new(Box::new(Shell::new(app.clone())));
    let frame = router.frame(1280.0, 0);
    let texts = frame.texts().into_iter().map(str::to_owned).collect();
    drop(router);
    let app = Rc::try_unwrap(app).ok().expect("one owner").into_inner();
    (app, texts)
}

impl Client {
    fn texts(self) -> (Client, Vec<String>) {
        let now = self.now;
        let (app, texts) = texts(self.app);
        (Client { app, now }, texts)
    }

    fn tick(&mut self, times: usize) {
        for _ in 0..times {
            self.now += 100;
            self.app.tick(self.now);
            std::thread::sleep(PAUSE);
        }
    }

    /// Opens the menu and presses `pick`.
    fn pick(&mut self, pick: Pick) {
        self.app.act(Action::Menu);
        self.press_pick(pick);
    }

    fn press_pick(&mut self, pick: Pick) {
        let Some(Overlay::Menu(menu)) = &self.app.overlay else {
            panic!("the menu");
        };
        let at = menu.picks.iter().position(|p| *p == pick).expect("pick");
        press(&mut self.app, at);
    }

    /// Presses `row` of the page of PCs.
    fn press_pc(&mut self, row: PcRow) {
        let Page::Pcs(page) = &self.app.page else {
            panic!("the PCs");
        };
        let at = self.app.pc_rows(page).iter().position(|r| *r == row);
        press(&mut self.app, at.expect("row"));
    }

    /// The host and the sandbox the focus is on.
    fn tile(&self) -> (String, Option<String>) {
        let Page::Tiles(tiles) = &self.app.page else {
            panic!("the tiles");
        };
        let name = tiles.selected().map(|s| s.to_string());
        (self.app.host().base.clone(), name)
    }
}

/// The PCs as the pages name them, the one used last first.
fn names(app: &App) -> Vec<String> {
    app.pcs().iter().map(|pc| app.pc_name(pc)).collect()
}

/// The line under each PC's name; empty for one whose tiles show alone.
fn lines(app: &App) -> Vec<String> {
    let line = |pc| app.pc_line(pc).map_or(String::new(), |(text, _)| text);
    app.pcs().iter().map(line).collect()
}

/// Each of `parts` is among `texts`, in that order.
fn in_order(texts: &[String], parts: &[&str]) {
    let mut rest = texts.iter();
    for part in parts {
        assert!(rest.any(|t| t == part), "{part} in order in {texts:?}");
    }
}

#[test]
fn test_one_sandbox_name_on_two_hosts_opens_the_right_one() {
    covers!("F-CLT-04", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-a"]),
    );
    let home = Home::new(&ends("user"));
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| {
        names(a) == ["pc-a", "pc-b"] && lines(a) == ["", ""]
    });
    let (mut c, page) = c.texts();
    in_order(
        &page,
        &[
            "pc-a",
            "stream-a",
            "New sandbox",
            "pc-b",
            "stream-a",
            "New sandbox",
        ],
    );
    assert_eq!(c.tile(), (a.host.base.clone(), Some("stream-a".to_owned())));
    c.app.act(Action::Move(Dir::Down));
    assert_eq!(c.tile(), (b.host.base.clone(), Some("stream-a".to_owned())));
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.page, Page::Session(_)));
    let (mut c, page) = c.texts();
    in_order(&page, &["stream-a", "pc-b", "ready", "Start"]);
    c.app.act(Action::Confirm);
    c.until("the end of the stream", |a| {
        a.host()
            .local
            .get(&sid("stream-a"))
            .is_some_and(|l| l.returned)
    });
    assert_eq!(b.host.count("/api/v1/session/start"), 1);
    assert_eq!(a.host.count("/api/v1/session/start"), 0);
    a.check_tokens();
    b.check_tokens();
    // The host used last is the first from now on, in the file too.
    let file = saved(&home);
    assert_eq!(file.host, b.host.base);
    assert_eq!(file.hosts, [a.known()]);
    c.app.act(Action::Back);
    assert_eq!(c.tile(), (b.host.base.clone(), Some("stream-a".to_owned())));
    assert_eq!(names(&c.app), ["pc-b", "pc-a"]);
    assert_eq!(saved(&home).name, "pc-b", "the name of the host used last");
}

#[test]
fn test_a_silent_host_neither_hides_nor_delays_the_others() {
    covers!("F-CLT-08", "F-CLT-11");
    for mode in [SILENT, HANGS] {
        let (a, b) = (
            Side::new("pc-a", &["stream-a"]),
            Side::new("pc-b", &["stream-b"]),
        );
        a.set(mode);
        let home = Home::new(&ends("user"));
        let mut c = client(&[&a, &b], &home);
        c.until("the other host", |app| app.host().base == b.host.base);
        let line = if mode == SILENT {
            c.until("the first miss", |app| lines(app)[0] == "Not reachable");
            "Not reachable"
        } else {
            "Connecting ..."
        };
        assert!(c.app.overlay.is_none(), "no page over the others");
        let (mut c, page) = c.texts();
        // The host used last has not said its name in this run: it is the
        // one of the file.
        in_order(&page, &["pc-a", line, "pc-b", "stream-b"]);
        c.app.act(Action::Confirm);
        c.app.act(Action::Confirm);
        c.until("the stream", |a| {
            a.host()
                .local
                .get(&sid("stream-b"))
                .is_some_and(|l| l.returned)
        });
        a.set(ANSWERS);
    }
}

#[test]
fn test_a_silent_host_is_asked_seldom_and_comes_back() {
    covers!("F-CLT-08", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-b"]),
    );
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.app.act(Action::Move(Dir::Down));
    assert_eq!(c.tile().1.as_deref(), Some("stream-b"));
    a.set(SILENT);
    c.until("the miss", |a| lines(a)[0] == "Not reachable");
    assert_eq!(c.tile().1.as_deref(), Some("stream-b"), "the focus stays");
    let asked = |s: &Side| s.host.count("/api/v1/state");
    let (before, others) = (asked(&a), asked(&b));
    for _ in 0..16 {
        c.now += 1000;
        c.tick(2);
    }
    assert!(
        (1..=3).contains(&(asked(&a) - before)),
        "about 18 s, every 8"
    );
    assert!(asked(&b) - others >= 6, "the other goes on every 2 s");
    let hellos = a.host.count("/api/v1/hello");
    a.set(ANSWERS);
    for _ in 0..10 {
        c.now += 1000;
        c.tick(2);
    }
    assert!(lines(&c.app)[0].is_empty());
    assert_eq!(c.tile().1.as_deref(), Some("stream-b"), "the focus stays");
    c.app.act(Action::Move(Dir::Up));
    assert_eq!(c.tile().1.as_deref(), Some("stream-a"));
    // It may have been updated meanwhile.
    c.until("its hello", |_| a.host.count("/api/v1/hello") > hellos);
}

#[test]
fn test_the_page_of_a_silent_host_leads_back_to_the_others() {
    covers!("F-CLT-08", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-b"]),
    );
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.app.act(Action::Confirm);
    a.set(SILENT);
    c.until("the overlay", |a| {
        matches!(a.overlay, Some(Overlay::Unreachable(_)))
    });
    let (mut c, page) = c.texts();
    in_order(&page, &["Host unreachable", "Try now", "Back"]);
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    assert!(c.app.overlay.is_none());
    assert_eq!(lines(&c.app), ["Not reachable", ""]);
    assert_eq!(c.tile().1.as_deref(), Some("stream-b"));
}

#[test]
fn test_stream_settings_and_a_new_sandbox_are_of_the_selected_host() {
    covers!("F-RMT-09", "F-DEV-13", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-b"]),
    );
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.app.act(Action::Move(Dir::Down));
    c.pick(Pick::Stream);
    let (mut c, page) = c.texts();
    in_order(&page, &["For pc-b, from the next connection."]);
    c.app.act(Action::Move(Dir::Right));
    let changed = saved(&home).stream;
    assert!(changed.len() == 1 && changed.contains_key(&b.host.base));
    c.app.act(Action::Back);
    assert_eq!(c.tile().1.as_deref(), Some("stream-b"));
    c.app.act(Action::Move(Dir::Right));
    c.app.act(Action::Confirm);
    let (mut c, page) = c.texts();
    in_order(&page, &["New sandbox on pc-b"]);
    c.app.act(Action::Text("new-one\n".to_owned()));
    c.until("the sandbox", |_| b.host.count("/api/v1/sandboxes") == 1);
    assert_eq!(a.host.count("/api/v1/sandboxes"), 0);
}

/// A flow that ends with its host gone says so on that host's page only.
#[test]
fn test_a_lost_flow_is_of_its_host() {
    covers!("F-RMT-02", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::with("pc-b", &["stream-a"], |r| {
            (r.path == "/api/v1/session/start").then(dropped)
        }),
    );
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    c.app.act(Action::Confirm);
    c.until("the overlay", |a| {
        matches!(a.overlay, Some(Overlay::Unreachable(_)))
    });
    let status = |a: &App| {
        a.host()
            .local
            .get(&sid("stream-a"))
            .and_then(|l| l.status.clone())
    };
    assert!(matches!(status(&c.app), Some(Status::Refused(_))));
    c.until("its answer", |a| a.overlay.is_none());
    c.app.act(Action::Back);
    c.app.act(Action::Move(Dir::Down));
    assert_eq!(c.tile().0, a.host.base);
    assert_eq!(status(&c.app), None);
}

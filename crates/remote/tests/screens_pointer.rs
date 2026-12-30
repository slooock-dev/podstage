//! The pointer on a page that scrolls, driven through the router as the
//! window drives it: hover moves the focus and nothing else.

mod support;

use std::cell::RefCell;
use std::net::SocketAddrV4;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use podstage_remote::args::StartMode;
use podstage_remote::discover::Found;
use podstage_remote::screens::{App, HostRow, Page, Shell};
use podstage_remote::state::ClientState;
use podstage_sdlui::input::{Key, Raw};
use podstage_sdlui::scale::BASE_HEIGHT;
use podstage_sdlui::{Action, Dir, Router};
use podstage_testkit::covers;
use serde_json::json;
use support::client::*;
use support::*;

/// A 1280x800 window in logical units.
const WIDTH: f32 = 1152.0;
const X: f32 = WIDTH / 2.0;

struct Window {
    app: Rc<RefCell<App>>,
    router: Router,
    now: u64,
}

impl Window {
    fn new(app: App) -> Window {
        let app = Rc::new(RefCell::new(app));
        let router = Router::new(Box::new(Shell::new(app.clone())));
        let mut all = Window {
            app,
            router,
            now: 0,
        };
        all.draw();
        all
    }

    /// The pointer rests: the screen is drawn again.
    fn draw(&mut self) {
        self.now += 1000;
        self.router.frame(WIDTH, self.now);
    }

    fn hover(&mut self, x: f32, y: f32) {
        self.router.input(Raw::PointerMove { x, y }, self.now);
    }

    fn click(&mut self, x: f32, y: f32) {
        self.router.input(Raw::PointerDown { x, y }, self.now);
        self.router.input(Raw::PointerUp { x, y }, self.now);
    }

    fn key(&mut self, key: Key) {
        for down in [true, false] {
            let raw = Raw::Key {
                key,
                down,
                repeat: false,
            };
            self.router.input(raw, self.now);
        }
        self.draw();
    }

    fn focus(&self) -> usize {
        match &self.app.borrow().page {
            Page::Host(p) => p.focus,
            _ => panic!("the sign-in page"),
        }
    }

    fn focused(&self) -> HostRow {
        let focus = self.focus();
        match &self.app.borrow().page {
            Page::Host(p) => p.rows()[focus],
            _ => panic!("the sign-in page"),
        }
    }

    /// The sandbox of the focused tile.
    fn tile(&self) -> Option<String> {
        match &self.app.borrow().page {
            Page::Tiles(t) => t.selected().map(|s| s.to_string()),
            _ => panic!("the tiles"),
        }
    }

    fn set_focus(&mut self, at: usize) {
        if let Page::Host(p) = &mut self.app.borrow_mut().page {
            p.focus = at;
        }
    }

    /// The rows of the sign-in page by the height the pointer finds them
    /// at, read from the last picture without drawing another one.
    fn layout(&mut self) -> Vec<(u32, HostRow)> {
        let before = self.focus();
        let mut all = Vec::new();
        for y in (0..BASE_HEIGHT as u32).step_by(4) {
            // Off every widget first, so the next one counts as new.
            self.hover(1.0, 1.0);
            self.set_focus(usize::MAX);
            self.hover(X, y as f32);
            if self.focus() != usize::MAX {
                all.push((y, self.focused()));
            }
        }
        self.hover(1.0, 1.0);
        self.set_focus(before);
        all
    }

    /// The middle of the row `row` in the picture, if it shows.
    fn y_of(&mut self, row: HostRow) -> Option<f32> {
        let ys: Vec<u32> = self
            .layout()
            .into_iter()
            .filter(|(_, r)| *r == row)
            .map(|(y, _)| y)
            .collect();
        Some((*ys.first()? + *ys.last()?) as f32 / 2.0)
    }
}

/// A host with more sandboxes than the grid shows at once.
fn many_sandboxes(r: &Req) -> Answer {
    match r.path.as_str() {
        "/api/v1/state" => ok(state(
            vec![],
            (0..24)
                .map(|i| sandbox(&format!("stream-{i:02}"), true, json!([])))
                .collect(),
        )),
        _ => plain(false)(r),
    }
}

fn found(n: usize) -> Vec<Found> {
    (0..n)
        .map(|i| Found {
            name: format!("host-{i}"),
            address: std::net::Ipv4Addr::new(192, 168, 1, 50 + i as u8),
            port: 47800,
        })
        .collect()
}

fn sign_in(home: &Home, hosts: usize) -> Window {
    let app = App::new(
        home.env(),
        ClientState::default(),
        StartMode::SignIn,
        "",
        "",
    );
    let mut w = Window::new(app);
    if let Page::Host(p) = &mut w.app.borrow_mut().page {
        p.hosts = found(hosts);
        p.takes_requests = true;
        p.focus = 0;
    }
    w.draw();
    w
}

#[test]
fn test_hover_does_not_scroll_the_sign_in_page() {
    covers!("F-CLT-02");
    let home = Home::new("");
    let mut w = sign_in(&home, 2);
    // Every row the pointer can rest on, from the unscrolled page and from
    // one the keys scrolled to its end.
    for scrolled in [false, true] {
        if scrolled {
            for _ in 0..12 {
                w.key(Key::Down);
            }
        }
        let at = w.focus();
        let before = w.layout();
        let mut rows: Vec<HostRow> = before.iter().map(|(_, r)| *r).collect();
        rows.dedup();
        assert!(rows.len() < 8, "the page scrolls: {rows:?}");
        for row in rows {
            w.set_focus(at);
            w.draw();
            let y = w.y_of(row).expect("row");
            w.hover(1.0, 1.0);
            w.hover(X, y);
            assert_eq!(w.focused(), row);
            w.draw();
            assert_eq!(w.layout(), before, "hover on {row:?}, scrolled {scrolled}");
        }
        w.set_focus(at);
        w.draw();
    }
}

#[test]
fn test_a_click_after_hover_hits_what_was_under_the_pointer() {
    covers!("F-CLT-02");
    let home = Home::new("");
    let mut w = sign_in(&home, 2);
    let lowest = w
        .layout()
        .into_iter()
        .map(|(_, r)| r)
        .rfind(|r| *r != HostRow::Leave)
        .expect("rows");
    let y = w.y_of(lowest).expect("row");
    w.hover(X, y);
    w.draw();
    w.click(X, y);
    assert!(w.router.running(), "the click quit the client");
    let app = w.app.borrow();
    match lowest {
        HostRow::Request => assert!(matches!(app.page, Page::Access(_))),
        HostRow::SignIn => assert!(matches!(&app.page, Page::Host(p) if p.busy)),
        _ => assert!(matches!(&app.page, Page::Host(p) if p.entry.is_some())),
    }
}

/// Quit is the last row of the page and stays at one place: no scroll and
/// no late answer brings it under a resting pointer.
#[test]
fn test_quit_does_not_move() {
    covers!("F-CLT-02");
    let home = Home::new("");
    let mut places = Vec::new();
    for hosts in [0, 1, 3] {
        let mut w = sign_in(&home, hosts);
        for requests in [false, true] {
            if let Page::Host(p) = &mut w.app.borrow_mut().page {
                p.takes_requests = requests;
                p.focus = 0;
            }
            w.draw();
            for step in 0..10 {
                places.push((hosts, requests, step, w.y_of(HostRow::Leave)));
                w.key(Key::Down);
            }
        }
    }
    let first = places[0].3;
    assert!(first.is_some(), "Quit shows");
    for (hosts, requests, step, y) in places {
        assert_eq!(y, first, "{hosts} hosts, requests {requests}, step {step}");
    }
}

/// Keys and pad still scroll, and every row is reached and shown.
#[test]
fn test_keys_reach_every_row_of_the_sign_in_page() {
    covers!("F-CLT-02");
    let home = Home::new("");
    let mut w = sign_in(&home, 3);
    let rows = match &w.app.borrow().page {
        Page::Host(p) => p.rows(),
        _ => panic!("the sign-in page"),
    };
    for row in &rows {
        assert_eq!(w.focused(), *row);
        assert!(w.y_of(*row).is_some(), "{row:?} shows");
        w.key(Key::Down);
    }
    for row in rows.iter().rev() {
        assert_eq!(w.focused(), *row);
        assert!(w.y_of(*row).is_some(), "{row:?} shows");
        w.key(Key::Up);
    }
}

#[test]
fn test_hover_does_not_scroll_the_tiles() {
    covers!("F-CLT-04");
    let host = FakeHost::start(many_sandboxes);
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the tiles", |a| !a.shown().is_empty());
    let mut w = Window::new(c.app);
    for _ in 0..5 {
        w.key(Key::Down);
    }
    assert_eq!(w.tile().as_deref(), Some("stream-20"));
    // The first tile of the column that shows, above the focused one.
    let top = (80..BASE_HEIGHT as u32)
        .step_by(4)
        .find_map(|y| {
            w.hover(100.0, y as f32);
            let name = w.tile();
            (name.as_deref() != Some("stream-20")).then_some((y as f32 + 8.0, name))
        })
        .expect("a tile above");
    w.draw();
    w.hover(1.0, 1.0);
    w.hover(100.0, top.0);
    assert_eq!(w.tile(), top.1, "the grid moved under the pointer");
}

/// A press on the row `row`, `late` delivered by the ticks, then the
/// release at the same place.
fn click_across(w: &mut Window, row: HostRow, late: impl Fn(&App) -> bool) {
    let y = w.y_of(row).expect("row");
    w.router.input(Raw::PointerDown { x: X, y }, w.now);
    let app = w.app.clone();
    let mut now = w.now;
    until("the late answer", || {
        now += 100;
        app.borrow_mut().tick(now);
        late(&app.borrow())
    });
    w.router.input(Raw::PointerUp { x: X, y }, now);
}

#[test]
fn test_a_click_on_a_dropped_request_row_does_nothing() {
    covers!("F-CLT-02");
    let host = FakeHost::start(plain(false));
    let home = Home::new("");
    let address = host.base.trim_start_matches("http://");
    let app = App::new(
        home.env(),
        ClientState::default(),
        StartMode::SignIn,
        address,
        "",
    );
    let mut w = Window::new(app);
    // The answer on its way says that this host takes no requests.
    if let Page::Host(p) = &mut w.app.borrow_mut().page {
        p.takes_requests = true;
    }
    for _ in 0..12 {
        w.key(Key::Down);
    }
    w.key(Key::Up);
    assert_eq!(w.focused(), HostRow::Request);
    click_across(
        &mut w,
        HostRow::Request,
        |a| matches!(&a.page, Page::Host(p) if !p.takes_requests),
    );
    assert!(w.router.running(), "the click quit the client");
    assert_ne!(w.focused(), HostRow::Leave);
    let app = w.app.borrow();
    assert!(matches!(&app.page, Page::Host(p) if !p.busy && p.entry.is_none()));
}

#[test]
fn test_a_click_across_late_hosts_stays_on_its_row() {
    covers!("F-CLT-02");
    let home = Home::new("");
    // The search finds nothing: the two cards go with its answer.
    let mut w = sign_in(&home, 2);
    for _ in 0..4 {
        w.key(Key::Down);
    }
    assert_eq!(w.focused(), HostRow::Device);
    click_across(
        &mut w,
        HostRow::Device,
        |a| matches!(&a.page, Page::Host(p) if p.hosts.is_empty()),
    );
    assert!(w.router.running(), "the click quit the client");
    assert_eq!(w.focused(), HostRow::Device);
    let app = w.app.borrow();
    assert!(matches!(&app.page, Page::Host(p) if p.entry.is_some()));
}

/// The row of the card of `found`'s host `i`.
fn card(i: usize) -> HostRow {
    let host = &found(i + 1)[i];
    HostRow::Found(SocketAddrV4::new(host.address, host.port))
}

/// A press on the card of `found(2)`'s second host, the hosts replaced by
/// `later`, the release. Returns the page's address and focused row.
fn click_card_across(later: Vec<Found>) -> (String, HostRow) {
    let home = Home::new("");
    let mut w = sign_in(&home, 2);
    let y = w.y_of(card(1)).expect("card");
    w.router.input(Raw::PointerDown { x: X, y }, w.now);
    if let Page::Host(p) = &mut w.app.borrow_mut().page {
        p.hosts = later;
    }
    w.router.input(Raw::PointerUp { x: X, y }, w.now);
    let row = w.focused();
    match &w.app.borrow().page {
        Page::Host(p) => (p.address.clone(), row),
        _ => panic!("the sign-in page"),
    }
}

#[test]
fn test_a_click_across_a_new_host_reaches_the_pressed_one() {
    covers!("F-CLT-02");
    let mut later = found(3);
    later.rotate_right(1);
    let (address, _) = click_card_across(later);
    assert_eq!(address, "192.168.1.51:47800");
}

#[test]
fn test_a_click_on_a_gone_host_does_nothing() {
    covers!("F-CLT-02");
    let mut later = found(3);
    later.remove(1);
    let (address, _) = click_card_across(later);
    assert_eq!(address, "");
}

/// A press on the tile of `stream-c`, the host's sandboxes `stream-b` and
/// `stream-c` replaced by `later`, the release. Returns the sandbox that
/// opened.
fn click_tile_across(later: &'static [&'static str]) -> Option<String> {
    let changed = Arc::new(AtomicBool::new(false));
    let answered = changed.clone();
    let host = FakeHost::start(move |r| match r.path.as_str() {
        "/api/v1/state" => {
            let names: &[&str] = if answered.load(Ordering::SeqCst) {
                later
            } else {
                &["stream-b", "stream-c"]
            };
            let all = names.iter().map(|n| sandbox(n, true, json!([])));
            ok(state(vec![], all.collect()))
        }
        _ => plain(false)(r),
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the tiles", |a| a.shown().len() == 2);
    let mut w = Window::new(c.app);
    let (x, y) = (0..BASE_HEIGHT as u32)
        .step_by(8)
        .flat_map(|y| (0..WIDTH as u32).step_by(8).map(move |x| (x, y)))
        .find(|&(x, y)| {
            w.hover(x as f32, y as f32);
            w.tile().as_deref() == Some("stream-c")
        })
        .map(|(x, y)| (x as f32, y as f32))
        .expect("the tile of stream-c");
    w.router.input(Raw::PointerDown { x, y }, w.now);
    changed.store(true, Ordering::SeqCst);
    let app = w.app.clone();
    let mut now = w.now;
    until("the new list", || {
        now += 100;
        app.borrow_mut().tick(now);
        let shown = app.borrow().shown();
        shown
            .iter()
            .map(|s| s.name.to_string())
            .eq(later.iter().copied())
    });
    w.router.input(Raw::PointerUp { x, y }, now);
    match &w.app.borrow().page {
        Page::Session(s) => Some(s.sandbox.to_string()),
        _ => None,
    }
}

#[test]
fn test_a_click_across_a_new_sandbox_opens_the_pressed_one() {
    covers!("F-CLT-04");
    let opened = click_tile_across(&["stream-a", "stream-b", "stream-c"]);
    assert_eq!(opened.as_deref(), Some("stream-c"));
}

#[test]
fn test_a_click_on_a_removed_sandbox_does_nothing() {
    covers!("F-CLT-04");
    assert_eq!(click_tile_across(&["stream-b", "stream-d"]), None);
}

#[test]
fn test_moves_that_end_on_the_menu_keep_the_tiles_still() {
    covers!("F-CLT-04");
    let host = FakeHost::start(many_sandboxes);
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the tiles", |a| !a.shown().is_empty());
    let mut w = Window::new(c.app);
    for _ in 0..5 {
        w.key(Key::Down);
    }
    // Several moves between two pictures, as a wheel or a drag makes them.
    for _ in 0..6 {
        w.app.borrow_mut().act(Action::Move(Dir::Up));
    }
    w.router.invalidate();
    w.draw();
    let mut names = Vec::new();
    for y in (80..BASE_HEIGHT as u32).step_by(4) {
        w.hover(1.0, 1.0);
        w.hover(100.0, y as f32);
        let name = w.tile();
        if names.last().is_none_or(|(_, n)| *n != name) {
            names.push((y as f32 + 8.0, name));
        }
    }
    let (y, second) = names
        .iter()
        .find(|(_, n)| n.as_deref() == Some("stream-04"))
        .cloned()
        .expect("the second row");
    w.hover(1.0, 1.0);
    w.hover(100.0, y);
    assert_eq!(w.tile(), second);
    w.draw();
    w.hover(1.0, 1.0);
    w.hover(100.0, y);
    assert_eq!(w.tile(), second, "the grid moved under the pointer");
}

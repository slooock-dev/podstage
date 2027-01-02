//! The pointer and the keys over the tiles of several hosts.

use podstage_sdlui::input::{Key, Raw};
use podstage_sdlui::scale::BASE_HEIGHT;

use super::*;

/// A 1280x800 window in logical units.
const WIDTH: f32 = 1152.0;

const MANY: [&str; 10] = [
    "stream-a", "stream-b", "stream-c", "stream-d", "stream-e", "stream-f", "stream-g", "stream-h",
    "stream-i", "stream-j",
];

struct Window {
    app: Rc<RefCell<App>>,
    router: Router,
    now: u64,
}

impl Window {
    fn new(c: Client) -> Window {
        let app = Rc::new(RefCell::new(c.app));
        let router = Router::new(Box::new(Shell::new(app.clone())));
        let mut w = Window {
            app,
            router,
            now: c.now,
        };
        w.draw();
        w
    }

    fn draw(&mut self) {
        self.now += 100;
        self.router.invalidate();
        self.router.frame(WIDTH, self.now);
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

    fn hover(&mut self, x: f32, y: f32) {
        self.router.input(Raw::PointerMove { x, y }, self.now);
    }

    /// The name of the selected tile's PC and its sandbox.
    fn tile(&self) -> (String, Option<String>) {
        let app = self.app.borrow();
        let Page::Tiles(tiles) = &app.page else {
            panic!("the tiles");
        };
        let sandbox = tiles.selected().map(|s| s.to_string());
        (app.pc_name(app.host()), sandbox)
    }

    /// Where the pointer finds the tile `of` in the last picture.
    fn place_of(&mut self, of: &(String, Option<String>)) -> Option<(f32, f32)> {
        let steps = |end: f32| (0..end as u32).step_by(8).map(|v| v as f32);
        for y in steps(BASE_HEIGHT) {
            for x in steps(WIDTH) {
                self.hover(x, y);
                if self.tile() == *of {
                    return Some((x, y));
                }
            }
        }
        None
    }
}

fn at(pc: &str, sandbox: &str) -> (String, Option<String>) {
    (pc.to_owned(), Some(sandbox.to_owned()))
}

fn new_on(pc: &str) -> (String, Option<String>) {
    (pc.to_owned(), None)
}

fn window(a: &Side, b: &Side, home: &Home) -> Window {
    let mut c = client(&[a, b], home);
    c.until("both hosts", |a| {
        names(a) == ["pc-a", "pc-b"] && lines(a) == ["", ""]
    });
    Window::new(c)
}

#[test]
fn test_the_keys_reach_every_tile_of_every_host() {
    covers!("F-CLT-04", "F-CLT-11");
    let (a, b) = (Side::new("pc-a", &MANY), Side::new("pc-b", &["stream-a"]));
    let home = Home::new("");
    let mut w = window(&a, &b, &home);
    let mut seen = vec![w.tile()];
    let mut down = Vec::new();
    for _ in 0..4 {
        w.key(Key::Down);
        seen.push(w.tile());
        down.push(w.tile());
    }
    // Rows of four: the last of the first host, then the other's.
    let first = [
        at("pc-a", "stream-e"),
        at("pc-a", "stream-i"),
        at("pc-b", "stream-a"),
    ];
    assert_eq!(down[..3], first);
    assert_eq!(down[3], first[2], "the end");
    w.key(Key::Right);
    assert_eq!(w.tile(), new_on("pc-b"));
    w.key(Key::Up);
    assert_eq!(w.tile(), at("pc-a", "stream-j"), "the column stays");
    for _ in 0..3 {
        w.key(Key::Up);
    }
    // Over the first row are the header's buttons, Games and Menu.
    w.key(Key::Right);
    w.key(Key::Enter);
    assert!(matches!(w.app.borrow().overlay, Some(Overlay::Menu(_))));
}

#[test]
fn test_the_focused_tile_shows_and_hover_does_not_scroll() {
    covers!("F-CLT-04", "F-CLT-11");
    let (a, b) = (Side::new("pc-a", &MANY), Side::new("pc-b", &["stream-a"]));
    let home = Home::new("");
    let mut w = window(&a, &b, &home);
    for _ in 0..3 {
        w.key(Key::Down);
        let on = w.tile();
        let (x, y) = w.place_of(&on).expect("the focused tile shows");
        // Rests there over several pictures.
        for _ in 0..3 {
            w.draw();
            w.hover(1.0, 1.0);
            w.hover(x, y);
            assert_eq!(w.tile(), on);
        }
    }
}

/// A press on the tile of the second host, the first one's tiles gone or
/// back before the release.
#[test]
fn test_a_click_across_another_hosts_answer_opens_the_pressed_tile() {
    covers!("F-CLT-04", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-a"]),
    );
    let home = Home::new("");
    let mut w = window(&a, &b, &home);
    let (x, y) = w.place_of(&at("pc-b", "stream-a")).expect("the tile");
    w.router.input(Raw::PointerDown { x, y }, w.now);
    a.set(SILENT);
    let app = w.app.clone();
    until("the miss", || {
        w.now += 100;
        app.borrow_mut().tick(w.now);
        lines(&app.borrow())[0] == "Not reachable"
    });
    w.router.input(Raw::PointerUp { x, y }, w.now);
    let app = w.app.borrow();
    assert!(matches!(&app.page, Page::Session(s) if s.sandbox == sid("stream-a")));
    assert_eq!(app.host().base, b.host.base);
}

#[test]
fn test_the_language_follows_the_pc_in_front() {
    covers!("F-I18-03", "F-CLT-01");
    let (a, home) = (Side::new("alpha", &["stream-a"]), Home::new(""));
    let b = Side::with("beta", &["stream-b"], |r| {
        (r.path == "/api/v1/hello").then(|| {
            let mut h = hello();
            h["host"] = json!("beta");
            h["lang"] = json!("de");
            ok(h)
        })
    });
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |app| {
        app.pcs()
            .iter()
            .all(|pc| pc.hello.is_some() && pc.state.is_some())
    });
    // The device's is English and `alpha` says English.
    assert_eq!(names(&c.app)[0], "alpha");
    assert_eq!(c.app.lang(), "en");
    let mut w = Window::new(c);
    for _ in 0..8 {
        if w.tile().0 == "beta" {
            break;
        }
        w.key(Key::Down);
    }
    assert_eq!(w.tile().0, "beta");
    assert_eq!(w.app.borrow().lang(), "de");
}

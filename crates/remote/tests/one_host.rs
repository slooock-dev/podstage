//! What a client that knows one host shows, asks and writes. It is what
//! podstage 0.12 did: whatever is for several hosts shows from the second on.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use podstage_remote::args::StartMode;
use podstage_remote::screens::{App, OWN_VERSION, Overlay, Page, Shell};
use podstage_remote::state::ClientState;
use podstage_sdlui::{Action, Dir, Router};
use podstage_testkit::covers;
use serde_json::json;
use support::client::press;
use support::*;

/// `client.json` of `base` and `token`: what 0.12 wrote without its pointer
/// modes per sandbox.
fn file(base: &str, token: &str) -> String {
    format!(
        r#"{{
  "host": "{base}",
  "token": "{token}",
  "device": "tablet",
  "declined_versions": [
    "0.11.9"
  ],
  "pending_version": "",
  "stream": {{}}
}}"#
    )
}

struct Walk {
    app: Rc<RefCell<App>>,
    host: FakeHost,
    home: Home,
    /// Requests read so far.
    read: usize,
}

impl Walk {
    fn new(answer: impl Fn(&Req) -> Answer + Send + Sync + 'static) -> Walk {
        let (host, home) = (FakeHost::start(answer), Home::new(""));
        let path = home.dirs().state_file();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(&path, file(&host.base, "test-token")).expect("write");
        let state = ClientState::load(&path);
        let app = App::new(home.env(), state, StartMode::Tiles, "", "");
        Walk {
            app: Rc::new(RefCell::new(app)),
            host,
            home,
            read: 0,
        }
    }

    fn act(&self, a: Action) {
        self.app.borrow_mut().act(a);
    }

    /// The texts of the page, the host's address as `HOST` and the
    /// client's version as `VERSION`.
    fn texts(&self) -> Vec<String> {
        let mut router = Router::new(Box::new(Shell::new(self.app.clone())));
        let address = self.host.base.trim_start_matches("http://");
        let frame = router.frame(1280.0, 0);
        let all = frame.texts().into_iter();
        all.map(|t| t.replace(address, "HOST").replace(OWN_VERSION, "VERSION"))
            .collect()
    }

    /// Ticks until `n` more requests are answered and read; which, sorted:
    /// each runs on a thread of its own. The clock stands, so nothing is
    /// asked twice.
    fn asked(&mut self, n: usize) -> Vec<String> {
        until("the requests", || {
            self.app.borrow_mut().tick(0);
            self.host.requests().len() >= self.read + n
        });
        // Whatever else is asked shows up in the pause.
        for _ in 0..20 {
            std::thread::sleep(PAUSE);
            self.app.borrow_mut().tick(0);
        }
        let mut all: Vec<String> = self.host.requests()[self.read..]
            .iter()
            .map(|r| {
                let open = if r.auth.is_some() { "" } else { " open" };
                format!("{} {}{open}", r.method, r.path)
            })
            .collect();
        self.read += all.len();
        all.sort();
        all
    }

    fn written(&self) -> String {
        std::fs::read_to_string(self.home.dirs().state_file()).expect("client.json")
    }
}

/// The steps of a walk: what each asked and the texts it left on the page.
#[derive(Default)]
struct Record(String);

impl Record {
    fn step(&mut self, name: &str, w: &mut Walk, n: usize) {
        let asked = w.asked(n);
        self.0.push_str(&format!("== {name}\n"));
        for line in asked {
            self.0.push_str(&format!("> {line}\n"));
        }
        for line in w.texts() {
            self.0.push_str(&format!("{line}\n"));
        }
    }

    /// Compares with the record of 0.12, which differs in the automatic
    /// bitrate and in three entries of the menu: the pointer mode, no button of the session page, the Steam
    /// button, and the update of the PC for a device that manages it. A
    /// change of a page for one host changes the file.
    fn check(&self, name: &str, of_0_12: &str) {
        if self.0 != of_0_12 {
            let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
            std::fs::write(&out, &self.0).expect("write");
            assert_eq!(self.0, of_0_12, "written to {}", out.display());
        }
    }
}

#[test]
fn test_one_host_is_shown_and_asked_as_in_0_12() {
    covers!("F-CLT-02", "F-CLT-04", "F-CLT-07");
    let mut w = Walk::new(plain(true));
    let mut r = Record::default();
    let before = w.written();
    r.step("start", &mut w, 3);
    w.act(Action::Confirm);
    r.step("session", &mut w, 1);
    w.act(Action::Back);
    r.step("back to the tiles", &mut w, 2);
    w.act(Action::Menu);
    r.step("menu", &mut w, 0);
    w.act(Action::Move(Dir::Down));
    w.act(Action::Confirm);
    r.step("stream", &mut w, 0);
    w.act(Action::Back);
    r.step("back from stream", &mut w, 2);
    w.act(Action::Move(Dir::Right));
    w.act(Action::Confirm);
    r.step("new sandbox", &mut w, 0);
    w.act(Action::Back);
    w.act(Action::Menu);
    press(&mut w.app.borrow_mut(), 5);
    r.step("other host", &mut w, 1);
    w.act(Action::Back);
    r.step("back from other host", &mut w, 3);
    assert_eq!(w.written(), before, "nothing was written");
    w.act(Action::Menu);
    press(&mut w.app.borrow_mut(), 6);
    r.step("sign out", &mut w, 1);
    assert_eq!(w.written(), file(&w.host.base, ""));
    r.check("one_host.txt", include_str!("fixtures/one_host.txt"));
}

/// A host that drops every request.
fn silent(_: &Req) -> Answer {
    Answer {
        status: 0,
        headers: String::new(),
        body: Vec::new(),
    }
}

#[test]
fn test_one_silent_host_is_shown_as_in_0_12() {
    covers!("F-CLT-08");
    let mut w = Walk::new(silent);
    let mut r = Record::default();
    r.step("start", &mut w, 2);
    assert!(matches!(
        w.app.borrow().overlay,
        Some(Overlay::Unreachable(_))
    ));
    w.act(Action::Move(Dir::Down));
    w.act(Action::Confirm);
    r.step("other host", &mut w, 1);
    assert!(matches!(&w.app.borrow().page, Page::Host(p) if p.can_leave));
    r.check("one_silent.txt", include_str!("fixtures/one_silent.txt"));
}

/// A host at another address stands in for one that does not answer: a PC
/// that got a new address stays one host.
#[test]
fn test_a_silent_host_signed_in_elsewhere_stays_one() {
    covers!("F-CLT-08", "R-CLT-02");
    let now = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/auth/pair" => ok(json!({"token": "new-token"})),
        _ => plain(false)(r),
    });
    let mut w = Walk::new(silent);
    w.asked(2);
    w.act(Action::Move(Dir::Down));
    w.act(Action::Confirm);
    if let Page::Host(p) = &mut w.app.borrow_mut().page {
        p.address = now.base.trim_start_matches("http://").to_owned();
        p.code = "ABC234".to_owned();
        p.focus = p.rows().len() - 2;
    }
    w.act(Action::Confirm);
    until("the tiles", || {
        w.app.borrow_mut().tick(0);
        matches!(w.app.borrow().page, Page::Tiles(_))
    });
    assert_eq!(w.written(), file(&now.base, "new-token"));
}

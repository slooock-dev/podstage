//! A host and its certificate (F-CLT-12): the first contact pins it, every
//! request goes over TLS from then on, and what shows another certificate or
//! none gets no request. What a host got is read off the host, with the side
//! it came on.

mod support;

#[path = "pinned/several.rs"]
mod several;
#[path = "pinned/update.rs"]
mod update;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use podstage_client::Fingerprint;
use podstage_remote::args::StartMode;
use podstage_remote::screens::{App, HostRow, Overlay, Page, Pick, Shell};
use podstage_remote::state::{ClientState, Known};
use podstage_sdlui::{Action, Dir, Router};
use podstage_testkit::covers;
use podstage_testkit::tls::Identity;
use serde_json::json;
use support::client::*;
use support::*;

const CHANGED: &str = "This PC identifies itself differently than before.";
const PLAIN: &str = "This PC no longer answers over the encrypted connection. If an older podstage was put there, sign in again. Otherwise another device may be answering.";
const HELLO: &str = "/api/v1/hello";
const PAIR: &str = "/api/v1/auth/pair";

/// A podstage 0.13 with one sandbox: its API answers over TLS too.
struct Pc {
    host: FakeHost,
    identity: Arc<Identity>,
    /// podstage 0.12 runs there: hello says nothing of TLS, whose side has
    /// the stream page alone.
    old: Arc<AtomicBool>,
}

impl Pc {
    fn new(name: &'static str) -> Pc {
        Pc::with(name, Identity::new().into())
    }

    fn with(name: &'static str, identity: Arc<Identity>) -> Pc {
        let old = Arc::new(AtomicBool::new(false));
        let is_old = old.clone();
        let host = FakeHost::start(move |r: &Req| {
            let old = is_old.load(Ordering::SeqCst);
            if old && r.tls {
                return Answer {
                    status: 404,
                    headers: String::new(),
                    body: Vec::new(),
                };
            }
            match r.path.as_str() {
                HELLO => {
                    let mut h = hello();
                    h["host"] = json!(name);
                    h["access_requests"] = json!(true);
                    if !old {
                        h["api_tls"] = json!(true);
                    }
                    ok(h)
                }
                PAIR => ok(json!({"token": format!("new-{name}")})),
                "/api/v1/auth/request" => ok(json!({"id": "r1", "poll": "p1", "check": 42})),
                "/api/v1/auth/request/poll" => {
                    ok(json!({"state": "allowed", "token": format!("new-{name}")}))
                }
                _ => plain(false)(r),
            }
        });
        host.show(Some(&identity));
        Pc {
            host,
            identity,
            old,
        }
    }

    fn cert(&self) -> Fingerprint {
        Fingerprint::of(self.identity.der())
    }

    fn address(&self) -> &str {
        self.host.base.trim_start_matches("http://")
    }

    fn known(&self, name: &str, pinned: bool) -> Known {
        Known {
            host: self.host.base.clone(),
            token: format!("token-{name}"),
            device: "tablet".to_owned(),
            name: name.to_owned(),
            cert: pinned.then(|| self.cert()),
            wake: None,
        }
    }

    /// podstage was set up anew there, or another device has the address.
    fn changes(&self) -> Fingerprint {
        let other = Arc::new(Identity::new());
        self.host.show(Some(&other));
        Fingerprint::of(other.der())
    }
}

/// A client signed in at `known`, the first used last, from its file.
fn client(known: &[Known], home: &Home) -> Client {
    let mut state = ClientState::default();
    let mut before = String::new();
    for k in known.iter().rev() {
        state.use_first(k.clone(), Some(&before));
        before.clone_from(&k.name);
    }
    state.save(&home.dirs().state_file()).expect("save");
    again(home)
}

/// The client's next start.
fn again(home: &Home) -> Client {
    Client::of(saved(home), home)
}

fn saved(home: &Home) -> ClientState {
    ClientState::load(&home.dirs().state_file())
}

/// The sign-in page of a client without a sign-in, at `address`.
fn new_client(address: &str, home: &Home) -> Client {
    let app = App::new(
        home.env(),
        ClientState::default(),
        StartMode::SignIn,
        address,
        "",
    );
    Client { app, now: 0 }
}

fn trust_open(app: &App) -> bool {
    matches!(app.overlay, Some(Overlay::Trust(_)))
}

fn unreachable(app: &App) -> bool {
    matches!(app.overlay, Some(Overlay::Unreachable(_)))
}

fn on_tiles(app: &App) -> bool {
    matches!(app.page, Page::Tiles(_)) && app.overlay.is_none() && !app.shown().is_empty()
}

fn takes_requests(app: &App) -> bool {
    matches!(&app.page, Page::Host(p) if p.takes_requests)
}

impl Client {
    fn tick(&mut self, times: usize) {
        for _ in 0..times {
            self.now += 500;
            self.app.tick(self.now);
            std::thread::sleep(PAUSE);
        }
    }

    fn texts(self) -> (Client, Vec<String>) {
        let app = Rc::new(RefCell::new(self.app));
        let mut router = Router::new(Box::new(Shell::new(app.clone())));
        let frame = router.frame(1280.0, 0);
        let texts = frame.texts().into_iter().map(str::to_owned).collect();
        drop(router);
        let app = Rc::try_unwrap(app).ok().expect("one owner").into_inner();
        let now = self.now;
        (Client { app, now }, texts)
    }

    /// Presses `row` of the sign-in page, with a code filled in.
    fn press_host(&mut self, row: HostRow) {
        let Page::Host(page) = &mut self.app.page else {
            panic!("the sign-in page");
        };
        page.code = "ABC234".to_owned();
        let at = page.rows().iter().position(|r| *r == row).expect("row");
        press(&mut self.app, at);
    }

    /// The sign-in page's address and note.
    fn sign_in_page(&self) -> (&str, &str) {
        match &self.app.page {
            Page::Host(page) => (&page.address, &page.note),
            _ => panic!("the sign-in page"),
        }
    }

    fn pick(&mut self, pick: Pick) {
        self.app.act(Action::Menu);
        let Some(Overlay::Menu(menu)) = &self.app.overlay else {
            panic!("the menu");
        };
        let at = menu.picks.iter().position(|p| *p == pick).expect("pick");
        press(&mut self.app, at);
    }

    /// The question's second answer.
    fn trust(&mut self) {
        assert!(trust_open(&self.app));
        self.app.act(Action::Move(Dir::Down));
        self.app.act(Action::Confirm);
    }
}

/// Both sides updated: the sign-in there is pinned by itself, with no
/// question and no line, and nothing goes over http after that.
#[test]
fn test_a_known_host_is_pinned_at_the_first_start_without_a_word() {
    covers!("F-CLT-12");
    let pc = Pc::new("pc-a");
    let home = Home::new(&ends("user"));
    let mut c = client(&[pc.known("pc-a", false)], &home);
    c.until("the pin", |a| on_tiles(a) && a.state.cert.is_some());
    assert_eq!(saved(&home).cert, Some(pc.cert()));
    assert_eq!(saved(&home).host, pc.host.base, "the address stays");
    // The hello, and the state asked beside it: until its hello, a host is
    // asked as one of podstage 0.12.
    let before = pc.host.plain();
    assert!(before.len() <= 2, "{before:?}");
    c.tick(20);
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.page, Page::Session(_)));
    press(&mut c.app, 0);
    c.until("the stream", |_| {
        pc.host.count("/api/v1/session/stream") > 0
    });
    c.until("the end of it", |a| !a.streaming());
    c.tick(5);
    assert_eq!(pc.host.plain().len(), before.len(), "no more over http");
    for path in [
        "/api/v1/state",
        "/api/v1/session/start",
        "/api/v1/session/stream",
    ] {
        assert!(pc.host.last(path).tls, "{path}");
    }
    // The next start begins over TLS.
    drop(c);
    let mut c = again(&home);
    c.until("the tiles", on_tiles);
    assert_eq!(pc.host.plain().len(), before.len());
}

/// Neither the code nor the token of a new sign-in crosses http.
#[test]
fn test_a_sign_in_goes_over_tls_after_the_first_hello() {
    covers!("F-CLT-02", "F-CLT-12");
    for row in [HostRow::SignIn, HostRow::Request] {
        let pc = Pc::new("pc-a");
        let home = Home::new("");
        let mut c = new_client(pc.address(), &home);
        c.until("the host", takes_requests);
        c.press_host(row);
        c.until("the tiles", on_tiles);
        let file = saved(&home);
        assert_eq!((&*file.token, file.cert), ("new-pc-a", Some(pc.cert())));
        for r in pc.host.plain() {
            assert_eq!((r.path.as_str(), r.auth), (HELLO, None), "{row:?}");
        }
    }
}

/// Something between both lets http through alone.
#[test]
fn test_where_tls_does_not_come_up_the_run_stays_on_http() {
    covers!("F-CLT-12");
    let pc = Pc::new("pc-a");
    pc.host.show(None);
    let home = Home::new("");
    let mut c = new_client(pc.address(), &home);
    c.press_host(HostRow::SignIn);
    c.until("the tiles", on_tiles);
    let file = saved(&home);
    assert_eq!((&*file.token, file.cert), ("new-pc-a", None));
    assert_eq!(pc.host.turned_away(), 1);
    c.pick(Pick::OtherHost);
    c.app.act(Action::Back);
    c.until("the tiles", on_tiles);
    c.tick(10);
    let (_, page) = c.texts();
    assert!(!page.iter().any(|t| t.contains("PC")), "{page:?}");
    assert_eq!(pc.host.turned_away(), 1, "not again in this run");
    // A certificate whose key is another's is no TLS either.
    pc.host.show(Some(&Arc::new(pc.identity.copied())));
    let mut c = again(&home);
    c.until("the tiles", on_tiles);
    c.until("the hello", |a| a.host().hello.is_some());
    assert_eq!(saved(&home).cert, None);
    // The next start finds the way free.
    pc.host.show(Some(&pc.identity));
    let mut c = again(&home);
    c.until("the pin", |a| a.state.cert == Some(pc.cert()));
}

/// Another certificate at the address of the only host: no request before
/// the person trusts it.
#[test]
fn test_another_certificate_gets_nothing_before_the_answer() {
    covers!("F-CLT-08", "F-CLT-12");
    let pc = Pc::new("pc-a");
    let other = pc.changes();
    let home = Home::new("");
    let mut c = client(&[pc.known("pc-a", true)], &home);
    c.until("the question", trust_open);
    let (mut c, page) = c.texts();
    let line = format!(
        "This is expected when podstage was set up anew there. Otherwise another device answers at {}.",
        pc.address()
    );
    for text in [
        "This PC identifies itself differently than before",
        &line,
        "Cancel",
        "Trust it",
    ] {
        assert!(page.iter().any(|t| t == text), "{text}: {page:?}");
    }
    c.tick(20);
    assert!(pc.host.requests().is_empty());
    // It starts on Cancel, which waits as for a host that is away.
    c.app.act(Action::Confirm);
    assert!(unreachable(&c.app));
    c.until("the reason", |a| {
        a.pc_line(a.host()).is_some_and(|(text, _)| text == CHANGED)
    });
    let (mut c, page) = c.texts();
    assert!(page.iter().any(|t| t == CHANGED), "{page:?}");
    // The next tries do not ask by themselves, "Try now" does.
    c.tick(40);
    assert!(unreachable(&c.app));
    assert!(pc.host.requests().is_empty());
    assert_eq!(saved(&home).cert, Some(pc.cert()));
    c.until(
        "a pause between two tries",
        |a| matches!(&a.overlay, Some(Overlay::Unreachable(u)) if u.seconds().is_some()),
    );
    press(&mut c.app, 0);
    c.until("the question", trust_open);
    c.trust();
    c.until("the tiles", on_tiles);
    assert_eq!(saved(&home).cert, Some(other));
    assert!(pc.host.plain().is_empty());
    let asked = pc.host.last("/api/v1/state");
    assert_eq!(asked.auth.as_deref(), Some("Bearer token-pc-a"));
}

/// The host is back under its own certificate after a Cancel.
#[test]
fn test_the_known_host_is_taken_when_it_is_back() {
    covers!("F-CLT-12");
    let pc = Pc::new("pc-a");
    pc.changes();
    let home = Home::new("");
    let mut c = client(&[pc.known("pc-a", true)], &home);
    c.until("the question", trust_open);
    c.app.act(Action::Back);
    assert!(unreachable(&c.app));
    pc.host.show(Some(&pc.identity));
    c.until("the tiles", on_tiles);
    assert_eq!(saved(&home).cert, Some(pc.cert()));
}

/// The certificate is public: whoever copied it is no answer at all.
#[test]
fn test_a_copied_certificate_is_a_host_that_does_not_answer() {
    covers!("F-CLT-12");
    let pc = Pc::new("pc-a");
    pc.host.show(Some(&Arc::new(pc.identity.copied())));
    let home = Home::new("");
    let mut c = client(&[pc.known("pc-a", true)], &home);
    c.until("the overlay", unreachable);
    c.tick(20);
    assert!(unreachable(&c.app));
    let (_, page) = c.texts();
    assert!(!page.iter().any(|t| t.starts_with("This PC")), "{page:?}");
    assert!(pc.host.requests().is_empty());
}

/// podstage 0.12 put back there, or a peer without TLS: a line, no request
/// over http, and the sign-in as the way out.
#[test]
fn test_a_pinned_host_without_tls_gets_nothing_before_a_new_sign_in() {
    covers!("F-CLT-08", "F-CLT-12");
    for page_alone in [false, true] {
        let pc = Pc::new("pc-a");
        pc.old.store(true, Ordering::SeqCst);
        if !page_alone {
            pc.host.show(None);
        }
        let home = Home::new("");
        let mut c = client(&[pc.known("pc-a", true)], &home);
        c.until("the overlay", unreachable);
        let (mut c, page) = c.texts();
        for text in [PLAIN, "Sign in"] {
            assert!(page.iter().any(|t| t == text), "{text}: {page:?}");
        }
        c.tick(30);
        assert!(unreachable(&c.app));
        assert!(pc.host.plain().is_empty(), "no silent way back");
        press(&mut c.app, 1);
        assert_eq!(c.sign_in_page().0, pc.address());
        c.tick(5);
        assert!(pc.host.plain().is_empty(), "nothing before the press");
        c.press_host(HostRow::SignIn);
        c.until("the tiles", on_tiles);
        let file = saved(&home);
        assert_eq!((&*file.token, file.cert), ("new-pc-a", None));
        assert!(file.hosts.is_empty());
        for r in pc.host.plain() {
            let old = r.auth.as_deref() == Some("Bearer token-pc-a");
            assert!(!old, "the old token over http: {r:?}");
        }
    }
}

/// The way out leads back to TLS where the host has it again, and to no
/// other certificate without the question.
#[test]
fn test_the_new_sign_in_still_knows_the_certificate() {
    covers!("F-CLT-12");
    let pc = Pc::new("pc-a");
    pc.host.show(None);
    let home = Home::new("");
    let mut c = client(&[pc.known("pc-a", true)], &home);
    c.until("the overlay", unreachable);
    press(&mut c.app, 1);
    pc.changes();
    c.press_host(HostRow::SignIn);
    c.until("the question", trust_open);
    let asked = pc.host.requests();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!((asked[0].path.as_str(), &asked[0].auth), (HELLO, &None));
    assert_eq!(c.sign_in_page().1, CHANGED);
    c.app.act(Action::Back);
    assert!(c.app.overlay.is_none(), "back on the sign-in page");
    pc.host.show(Some(&pc.identity));
    c.press_host(HostRow::SignIn);
    c.until("the tiles", on_tiles);
    assert_eq!(saved(&home).cert, Some(pc.cert()));
}

/// The sign-in page at a known host with another certificate: the code goes
/// out after Trust, by itself.
#[test]
fn test_a_sign_in_asks_before_the_code_goes_out() {
    covers!("F-CLT-02", "F-CLT-12");
    for row in [HostRow::SignIn, HostRow::Request] {
        let pc = Pc::new("pc-a");
        let home = Home::new("");
        let mut c = client(&[pc.known("pc-a", true)], &home);
        c.until("the tiles", on_tiles);
        c.pick(Pick::OtherHost);
        c.until("the host", takes_requests);
        let other = pc.changes();
        let before = pc.host.requests().len();
        c.press_host(row);
        c.until("the question", trust_open);
        assert_eq!(c.sign_in_page().1, CHANGED);
        c.tick(5);
        assert_eq!(pc.host.requests().len(), before, "{row:?}");
        c.trust();
        c.until("the tiles", on_tiles);
        let file = saved(&home);
        assert_eq!((&*file.token, file.cert), ("new-pc-a", Some(other)));
        assert!(file.hosts.is_empty());
        assert!(pc.host.plain().is_empty());
    }
}

/// The menu names the address with the scheme it is reached by, and without
/// one where that is http no more.
#[test]
fn test_the_menu_shows_no_http_for_a_pinned_host() {
    covers!("F-CLT-07", "F-CLT-12");
    let pc = Pc::new("pc-a");
    for (pinned, shown) in [(true, pc.address()), (false, &*pc.host.base)] {
        pc.old.store(!pinned, Ordering::SeqCst);
        let home = Home::new("");
        let mut c = client(&[pc.known("pc-a", pinned)], &home);
        c.until("the tiles", |a| on_tiles(a) && a.host().hello.is_some());
        c.app.act(Action::Menu);
        let (_, page) = c.texts();
        let line = format!("Host: pc-a ({shown})");
        assert!(page.contains(&line), "{page:?}");
    }
}

/// Sign out forgets the certificate with the sign-in.
#[test]
fn test_sign_out_forgets_the_certificate() {
    covers!("F-CLT-07", "F-CLT-12");
    let pc = Pc::new("pc-a");
    let home = Home::new("");
    let mut c = client(&[pc.known("pc-a", true)], &home);
    c.until("the tiles", on_tiles);
    c.pick(Pick::SignOut);
    assert_eq!(saved(&home).cert, None);
    let other = pc.changes();
    c.press_host(HostRow::SignIn);
    c.until("the tiles", on_tiles);
    assert_eq!(saved(&home).cert, Some(other), "a first contact again");
}

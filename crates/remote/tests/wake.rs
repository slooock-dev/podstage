//! *Wake up* for a PC that sleeps (F-CLT-14): where it is offered, what is
//! sent and when, and how the wait ends. What goes out is the address each
//! magic packet is for, as the client gave it to [`Env::wake`].
//!
//! [`Env::wake`]: podstage_remote::screens::Env

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use podstage_client::Fingerprint;
use podstage_proto::Mac;
use podstage_remote::screens::{App, Overlay, Page, Shell};
use podstage_remote::state::{ClientState, Known};
use podstage_sdlui::{Action, Dir, Router};
use podstage_testkit::covers;
use podstage_testkit::tls::Identity;
use serde_json::{Value, json};
use support::client::*;
use support::*;

const MAC_A: &str = "02:00:5e:10:00:0a";
const MAC_B: &str = "02:00:5e:10:00:0b";
const IN_VAIN: &str = "The PC did not wake up: check its power, that it is in the same network, and wake-on-LAN in its network settings and firmware.";

fn mac(text: &str) -> Mac {
    text.parse().expect("an address")
}

/// A PC whose API answers over TLS. Asleep it drops every request.
struct Pc {
    host: FakeHost,
    identity: Arc<Identity>,
    name: &'static str,
    asleep: Arc<AtomicBool>,
    /// What its state says wakes it; null for nothing.
    says: Arc<Mutex<Value>>,
}

impl Pc {
    fn new(name: &'static str, says: Value) -> Pc {
        let asleep = Arc::new(AtomicBool::new(false));
        let says = Arc::new(Mutex::new(says));
        let (sleeps, wake) = (asleep.clone(), says.clone());
        let host = FakeHost::start(move |r: &Req| {
            if sleeps.load(Ordering::SeqCst) {
                return Answer {
                    status: 0,
                    headers: String::new(),
                    body: Vec::new(),
                };
            }
            match r.path.as_str() {
                "/api/v1/hello" => {
                    let mut h = hello();
                    (h["host"], h["api_tls"]) = (json!(name), json!(true));
                    ok(h)
                }
                "/api/v1/state" => {
                    let mut s = state(vec![], vec![sandbox("stream-a", true, json!([]))]);
                    let wake = wake.lock().expect("wake").clone();
                    if !wake.is_null() {
                        s["wake"] = wake;
                    }
                    ok(s)
                }
                _ => plain(false)(r),
            }
        });
        let identity = Arc::new(Identity::new());
        host.show(Some(&identity));
        Pc {
            host,
            identity,
            name,
            asleep,
            says,
        }
    }

    fn sleeps(&self, sleeps: bool) {
        self.asleep.store(sleeps, Ordering::SeqCst);
    }

    /// The sign-in there; `wake` is what the client knows from before.
    fn known(&self, wake: Option<&str>) -> Known {
        Known {
            host: self.host.base.clone(),
            token: "test-token".to_owned(),
            device: "tablet".to_owned(),
            name: self.name.to_owned(),
            cert: Some(Fingerprint::of(self.identity.der())),
            wake: wake.map(mac),
        }
    }
}

fn client(known: &[Known], home: &Home) -> Client {
    let mut state = ClientState::default();
    let mut before = String::new();
    for k in known.iter().rev() {
        state.use_first(k.clone(), Some(&before));
        before.clone_from(&k.name);
    }
    state.save(&home.dirs().state_file()).expect("save");
    Client::of(saved(home), home)
}

fn saved(home: &Home) -> ClientState {
    ClientState::load(&home.dirs().state_file())
}

fn woken(home: &Home) -> Vec<String> {
    let all = home.woken.lock().expect("woken");
    all.iter().map(Mac::to_string).collect()
}

fn unreachable(app: &App) -> bool {
    matches!(app.overlay, Some(Overlay::Unreachable(_)))
}

fn waits(app: &App) -> bool {
    matches!(app.overlay, Some(Overlay::Wake(_)))
}

fn texts(c: Client) -> (Client, Vec<String>) {
    let (now, app) = (c.now, Rc::new(RefCell::new(c.app)));
    let mut router = Router::new(Box::new(Shell::new(app.clone())));
    let frame = router.frame(1280.0, 0);
    let texts = frame.texts().into_iter().map(str::to_owned).collect();
    drop(router);
    let app = Rc::try_unwrap(app).ok().expect("one owner").into_inner();
    (Client { app, now }, texts)
}

fn shows(texts: &[String], text: &str) -> bool {
    texts.iter().any(|t| t == text)
}

impl Client {
    /// Lets `ms` pass in steps of a second, each with time for the answers.
    fn pass(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now = (self.now + 1000).min(end);
            self.app.tick(self.now);
            std::thread::sleep(PAUSE);
        }
    }
}

/// Of the one PC of a client, on its unreachable page.
#[test]
fn test_a_press_wakes_the_pc_and_its_answer_goes_on() {
    covers!("F-CLT-14", "F-CLT-08");
    let (pc, home) = (Pc::new("pc-a", json!(MAC_A)), Home::new(""));
    pc.sleeps(true);
    let mut c = client(&[pc.known(Some(MAC_A))], &home);
    c.until("the overlay", unreachable);
    c.pass(20_000);
    assert!(woken(&home).is_empty(), "nothing goes out without a press");
    let (mut c, page) = texts(c);
    assert!(shows(&page, "Wake up"), "{page:?}");
    press(&mut c.app, 1);
    assert!(waits(&c.app));
    c.app.tick(c.now);
    assert_eq!(woken(&home), [MAC_A], "the first one at once");
    c.pass(10_000);
    assert_eq!(woken(&home), [MAC_A; 3]);
    let (mut c, page) = texts(c);
    assert!(
        shows(&page, "Waiting for its answer, 50 s left") && shows(&page, "Cancel"),
        "{page:?}"
    );
    pc.sleeps(false);
    c.until("its tiles", |a| {
        a.overlay.is_none() && a.host().state.is_some()
    });
    assert!(matches!(c.app.page, Page::Tiles(_)));
    c.pass(5000);
    assert_eq!(woken(&home).len(), 3);
}

#[test]
fn test_back_and_cancel_end_the_wait() {
    covers!("F-CLT-14");
    for end in [Action::Back, Action::Confirm] {
        let (pc, home) = (Pc::new("pc-a", json!(MAC_A)), Home::new(""));
        pc.sleeps(true);
        let mut c = client(&[pc.known(Some(MAC_A))], &home);
        c.until("the overlay", unreachable);
        press(&mut c.app, 1);
        c.app.tick(c.now);
        c.app.act(end);
        assert!(unreachable(&c.app));
        c.pass(10_000);
        assert_eq!(woken(&home), [MAC_A], "no packet after the end");
        let (mut c, page) = texts(c);
        assert!(!shows(&page, IN_VAIN), "{page:?}");
        // The page still finds the PC by itself.
        pc.sleeps(false);
        c.until("its tiles", |a| a.overlay.is_none());
    }
}

#[test]
fn test_a_wait_in_vain_ends_after_a_minute_with_what_to_check() {
    covers!("F-CLT-14");
    let (pc, home) = (Pc::new("pc-a", json!(MAC_A)), Home::new(""));
    pc.sleeps(true);
    let mut c = client(&[pc.known(Some(MAC_A))], &home);
    c.until("the overlay", unreachable);
    let asked = pc.host.count("/api/v1/hello");
    press(&mut c.app, 1);
    c.pass(59_000);
    assert!(waits(&c.app));
    assert!(
        pc.host.count("/api/v1/hello") > asked + 5,
        "it is looked for"
    );
    c.pass(1000);
    assert!(unreachable(&c.app));
    let (mut c, page) = texts(c);
    assert!(shows(&page, IN_VAIN) && shows(&page, "Wake up"), "{page:?}");
    // One that comes up late goes on as any other, and the line is gone.
    pc.sleeps(false);
    c.until("its tiles", |a| a.overlay.is_none());
    pc.sleeps(true);
    c.until("the overlay", unreachable);
    let (_, page) = texts(c);
    assert!(!shows(&page, IN_VAIN), "{page:?}");
}

/// The address comes with the state of a PC, stays for the next start and
/// goes once the PC no longer says it.
#[test]
fn test_the_address_is_kept_as_the_pc_last_said() {
    covers!("F-CLT-14", "R-CLT-02");
    let (pc, home) = (Pc::new("pc-a", json!(MAC_A)), Home::new(""));
    let mut c = client(&[pc.known(None)], &home);
    c.until("the address", |_| saved(&home).wake == Some(mac(MAC_A)));
    for (says, kept) in [
        (json!(MAC_B), Some(mac(MAC_B))),
        (json!("ff:ff:ff:ff:ff:ff"), None),
        (json!(MAC_A), Some(mac(MAC_A))),
        (Value::Null, None),
    ] {
        *pc.says.lock().expect("says") = says;
        c.until("the change", |_| saved(&home).wake == kept);
        assert!(c.app.overlay.is_none() && !c.app.shown().is_empty());
    }
    pc.sleeps(true);
    c.until("the overlay", unreachable);
    let (mut c, page) = texts(c);
    assert!(!shows(&page, "Wake up"), "{page:?}");
    // The second button is the one that leaves.
    press(&mut c.app, 1);
    assert!(matches!(c.app.page, Page::Host(_)));
    assert!(woken(&home).is_empty());
}

/// Over http anybody can answer: what says so there is no address.
#[test]
fn test_an_address_said_in_plain_is_not_kept() {
    covers!("F-CLT-14", "F-CLT-12");
    let home = Home::new("");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/state" => {
            let mut s = state(vec![], vec![sandbox("stream-a", true, json!([]))]);
            s["wake"] = json!(MAC_A);
            ok(s)
        }
        _ => plain(false)(r),
    });
    let mut c = Client::new(&host, &home);
    c.until("the tiles", |a| !a.shown().is_empty());
    assert_eq!(c.app.state.wake, None);
}

#[test]
fn test_a_pc_that_answers_as_another_is_not_offered_to_be_woken() {
    covers!("F-CLT-14", "F-CLT-12");
    let (pc, home) = (Pc::new("pc-a", json!(MAC_A)), Home::new(""));
    pc.sleeps(true);
    let mut c = client(&[pc.known(Some(MAC_A))], &home);
    c.until("the overlay", unreachable);
    press(&mut c.app, 1);
    // What wakes is another PC: the wait ends with the question.
    pc.host.show(Some(&Arc::new(Identity::new())));
    pc.sleeps(false);
    c.until("the question", |a| {
        matches!(a.overlay, Some(Overlay::Trust(_)))
    });
    c.app.act(Action::Back);
    let (_, page) = texts(c);
    assert!(
        shows(&page, "Host unreachable") && !shows(&page, "Wake up"),
        "{page:?}"
    );
}

#[test]
fn test_of_several_pcs_only_the_pressed_one_is_woken() {
    covers!("F-CLT-14", "F-CLT-11");
    let (a, b, d) = (
        Pc::new("pc-a", json!(MAC_A)),
        Pc::new("pc-b", json!(MAC_B)),
        Pc::new("pc-d", Value::Null),
    );
    let home = Home::new("");
    for pc in [&b, &d] {
        pc.sleeps(true);
    }
    let all = [a.known(Some(MAC_A)), b.known(Some(MAC_B)), d.known(None)];
    let mut c = client(&all, &home);
    let line = |app: &App, at: usize| app.pc_line(&app.pcs()[at]).map(|(text, _)| text);
    let away = Some("Not reachable".to_owned());
    c.until("the PCs", |app| {
        line(app, 0).is_none() && line(app, 1) == away && line(app, 2) == away
    });
    let (mut c, page) = texts(c);
    let offered = page.iter().filter(|t| *t == "Wake up").count();
    assert_eq!(offered, 1, "of the one whose address is known: {page:?}");
    assert!(c.app.overlay.is_none() && woken(&home).is_empty());
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    assert!(waits(&c.app));
    c.pass(5000);
    assert_eq!(woken(&home), [MAC_B; 3]);
    c.pass(60_000);
    assert!(c.app.overlay.is_none());
    assert_eq!(line(&c.app, 1).as_deref(), Some(IN_VAIN));
    assert_eq!(line(&c.app, 2), away);
    // Again, and this time it comes up: its tile takes the place.
    c.app.act(Action::Confirm);
    assert!(waits(&c.app));
    b.sleeps(false);
    c.until("its tiles", |app| {
        app.overlay.is_none() && line(app, 1).is_none()
    });
    assert_eq!(c.app.host().base, b.host.base);
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.page, Page::Session(_)));
}

/// The page of one among several waits for it, too.
#[test]
fn test_the_page_of_a_silent_pc_among_several_wakes_it() {
    covers!("F-CLT-14", "F-CLT-11");
    let (a, b) = (Pc::new("pc-a", json!(MAC_A)), Pc::new("pc-b", json!(MAC_B)));
    let home = Home::new("");
    let mut c = client(&[a.known(None), b.known(None)], &home);
    c.until("both", |app| {
        app.pcs().iter().all(|pc| app.pc_line(pc).is_none())
            && app.state.wake.is_some()
            && app.state.hosts[0].wake.is_some()
    });
    c.app.act(Action::Confirm);
    a.sleeps(true);
    c.until("the overlay", unreachable);
    press(&mut c.app, 1);
    c.pass(3000);
    assert_eq!(woken(&home), [MAC_A; 3]);
    a.sleeps(false);
    c.until("its page", |app| app.overlay.is_none());
    assert!(matches!(c.app.page, Page::Session(_)));
}

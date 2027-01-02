//! Another PC a known host offers a sign-in at (F-HND-07). What a host got
//! is read off the host.

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use podstage_client::Fingerprint;
use podstage_remote::screens::{Page, Shell};
use podstage_remote::state::{ClientState, Known};
use podstage_sdlui::{Action, Router};
use podstage_testkit::covers;
use podstage_testkit::tls::Identity;
use serde_json::{Value, json};
use support::client::*;
use support::*;

const PAIR: &str = "/api/v1/auth/pair";
const DONE: &str = "/api/v1/auth/handover/done";

fn fingerprint(identity: &Identity) -> Fingerprint {
    Fingerprint::of(identity.der())
}

fn code() -> String {
    "c0de".repeat(16)
}

/// A podstage that answers its API over TLS.
struct Pc {
    host: FakeHost,
    identity: Arc<Identity>,
    /// What its state offers.
    offers: Arc<Mutex<Vec<Value>>>,
    /// The code of its answer to a sign-in: none signs in.
    refuses: Arc<Mutex<Option<&'static str>>>,
    /// Drops every request.
    off: Arc<AtomicBool>,
}

impl Pc {
    fn new(name: &'static str) -> Pc {
        let identity = Arc::new(Identity::new());
        let offers: Arc<Mutex<Vec<Value>>> = Arc::default();
        let refuses: Arc<Mutex<Option<&'static str>>> = Arc::default();
        let off = Arc::new(AtomicBool::new(false));
        let (listed, refused, is_off) = (offers.clone(), refuses.clone(), off.clone());
        let host = FakeHost::start(move |r: &Req| {
            if is_off.load(Ordering::SeqCst) {
                return Answer {
                    status: 0,
                    headers: String::new(),
                    body: Vec::new(),
                };
            }
            match r.path.as_str() {
                "/api/v1/hello" => {
                    let mut h = hello();
                    h["host"] = json!(name);
                    h["api_tls"] = json!(true);
                    ok(h)
                }
                PAIR => match *refused.lock().unwrap() {
                    Some(code) => refuse(403, code, json!({})),
                    None => ok(json!({"token": format!("new-{name}")})),
                },
                DONE => {
                    let id = r.body["id"].clone();
                    listed.lock().unwrap().retain(|o| o["id"] != id);
                    ok(json!({}))
                }
                "/api/v1/state" => {
                    let mut s = state(vec![], vec![sandbox("stream-a", true, json!([]))]);
                    let offers = listed.lock().unwrap().clone();
                    if !offers.is_empty() {
                        s["offers"] = json!(offers);
                    }
                    ok(s)
                }
                _ => plain(false)(r),
            }
        });
        host.show(Some(&identity));
        Pc {
            host,
            identity,
            offers,
            refuses,
            off,
        }
    }

    fn cert(&self) -> Fingerprint {
        fingerprint(&self.identity)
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

    /// The offer of a sign-in at this PC, as another host's state has it.
    fn offer(&self, id: &str) -> Value {
        let address = self.host.base.trim_start_matches("http://");
        let (ip, port) = address.split_once(':').unwrap();
        json!({"id": id, "host": "desk", "address": ip, "port": port.parse::<u16>().unwrap(),
               "cert": self.cert().to_string(), "code": code()})
    }

    fn offers(&self, all: impl IntoIterator<Item = Value>) {
        *self.offers.lock().unwrap() = all.into_iter().collect();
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

/// Ticks long enough for several states, each with time for what follows.
fn tick(c: &mut Client, times: usize) {
    for _ in 0..times {
        c.now += 500;
        c.app.tick(c.now);
        std::thread::sleep(PAUSE);
    }
}

fn texts(c: Client) -> (Client, Vec<String>) {
    let app = Rc::new(RefCell::new(c.app));
    let mut router = Router::new(Box::new(Shell::new(app.clone())));
    let frame = router.frame(1280.0, 0);
    let texts = frame.texts().into_iter().map(str::to_owned).collect();
    drop(router);
    let app = Rc::try_unwrap(app).ok().expect("one owner").into_inner();
    (Client { app, now: c.now }, texts)
}

#[test]
fn test_an_offered_pc_is_added_with_one_line() {
    covers!("F-HND-07");
    let (old, new, home) = (Pc::new("den"), Pc::new("desk"), Home::new(""));
    old.offers([new.offer("0a1b2c3d")]);
    let mut c = client(&[old.known("den", true)], &home);
    // The name of the first PC comes with its hello, before or after the
    // offer, and is saved then.
    c.until("the other PC and the name of the first", |a| {
        a.pcs().len() == 2 && a.pcs()[1].state.is_some() && a.pcs()[0].hello.is_some()
    });
    until("the offer is done", || {
        old.offers.lock().unwrap().is_empty()
    });
    // The code, and nothing before it, went out over TLS.
    let first = &new.host.requests()[0];
    assert_eq!((first.path.as_str(), first.tls), (PAIR, true));
    assert_eq!(first.body, json!({"code": code(), "device": "tablet"}));
    assert_eq!(first.auth, None, "no token of another host");
    assert_eq!(old.host.last(DONE).body, json!({"id": "0a1b2c3d"}));
    assert!(new.host.plain().is_empty() && old.host.plain().is_empty());
    let file = saved(&home);
    assert_eq!((&*file.token, &*file.name), ("token-den", "den"));
    assert_eq!(file.cert, Some(old.cert()));
    let added = Known {
        host: new.host.base.clone(),
        token: "new-desk".to_owned(),
        device: "tablet".to_owned(),
        name: "desk".to_owned(),
        cert: Some(new.cert()),
        wake: None,
    };
    assert!(file.hosts == [added], "{:?}", file.hosts);

    // Who offered it, too: an unknown PC in the list leads back to that one.
    let line = "desk was added, offered by den.";
    let count = |texts: &[String]| texts.iter().filter(|t| *t == line).count();
    let (mut c, page) = texts(c);
    assert_eq!(count(&page), 1, "{page:?}");
    // The line goes with the page.
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.page, Page::Session(_)));
    c.app.act(Action::Back);
    tick(&mut c, 20);
    let (_c, page) = texts(c);
    assert_eq!(count(&page), 0, "{page:?}");
    assert_eq!(new.host.count(PAIR), 1);
}

/// The new PC is off: later states try again, silently.
#[test]
fn test_a_pc_that_is_off_is_tried_again() {
    covers!("F-HND-07");
    let (old, new, home) = (Pc::new("den"), Pc::new("desk"), Home::new(""));
    new.off.store(true, Ordering::SeqCst);
    old.offers([new.offer("0a1b2c3d")]);
    let mut c = client(&[old.known("den", true)], &home);
    c.until("the first try", |_| new.host.count(PAIR) == 1);
    tick(&mut c, 60);
    assert_eq!(new.host.count(PAIR), 1, "not with every state");
    let (mut c, page) = texts(c);
    assert!(!page.iter().any(|t| t.contains("desk")), "{page:?}");
    assert!(c.app.overlay.is_none());
    assert_eq!(old.host.count(DONE), 0);
    new.off.store(false, Ordering::SeqCst);
    c.now += 60_000;
    c.until("the other PC", |a| a.pcs().len() == 2);
    assert_eq!(new.host.count(PAIR), 2);
}

#[test]
fn test_a_refused_code_is_done_and_adds_nothing() {
    covers!("F-HND-07");
    for refusal in ["no_invite", "bad_code"] {
        let (old, new, home) = (Pc::new("den"), Pc::new("desk"), Home::new(""));
        *new.refuses.lock().unwrap() = Some(refusal);
        old.offers([new.offer("0a1b2c3d")]);
        let mut c = client(&[old.known("den", true)], &home);
        let before = std::fs::read(home.dirs().state_file()).unwrap();
        c.until("done", |_| old.host.count(DONE) == 1);
        tick(&mut c, 20);
        assert_eq!((c.app.pcs().len(), new.host.count(PAIR)), (1, 1));
        assert_eq!(std::fs::read(home.dirs().state_file()).unwrap(), before);
    }
    // One that is asked too much is no refusal of the code.
    let (old, new, home) = (Pc::new("den"), Pc::new("desk"), Home::new(""));
    *new.refuses.lock().unwrap() = Some("too_many");
    old.offers([new.offer("0a1b2c3d")]);
    let mut c = client(&[old.known("den", true)], &home);
    c.until("the first try", |_| new.host.count(PAIR) == 1);
    tick(&mut c, 20);
    assert_eq!(old.host.count(DONE), 0);
}

/// The PC of the offered certificate is known, at whatever address: done,
/// and nothing about it changes.
#[test]
fn test_a_known_pc_is_never_changed() {
    covers!("F-HND-07");
    let (old, new, home) = (Pc::new("den"), Pc::new("desk"), Home::new(""));
    let mut offer = new.offer("0a1b2c3d");
    offer["address"] = json!("192.0.2.9");
    offer["host"] = json!("renamed");
    old.offers([offer]);
    let known = [old.known("den", true), new.known("desk", true)];
    let mut c = client(&known, &home);
    c.until("done", |_| old.host.count(DONE) == 1);
    tick(&mut c, 20);
    assert_eq!(new.host.count(PAIR), 0);
    let file = saved(&home);
    assert!(file.hosts == [known[1].clone()], "{:?}", file.hosts);
    assert_eq!(c.app.added_line(), "");
}

/// The address belongs to a known PC with another certificate: that one
/// stays, nothing is sent and the offer waits, although the offered
/// certificate answers there.
#[test]
fn test_an_offer_at_the_address_of_another_known_pc_waits() {
    covers!("F-HND-07");
    let (old, third, home) = (Pc::new("den"), Pc::new("attic"), Home::new(""));
    let other = Arc::new(Identity::new());
    third.host.show(Some(&other));
    let mut offer = third.offer("0a1b2c3d");
    offer["cert"] = json!(fingerprint(&other).to_string());
    old.offers([offer]);
    let known = [old.known("den", true), third.known("attic", true)];
    let mut c = client(&known, &home);
    c.until("the offer", |a| a.pcs()[0].state.is_some());
    tick(&mut c, 40);
    assert_eq!((third.host.count(PAIR), old.host.count(DONE)), (0, 0));
    assert!(saved(&home).hosts == [known[1].clone()]);
}

/// Whoever answers at the offered address with another certificate gets
/// nothing, and the offer stays.
#[test]
fn test_another_certificate_than_the_offered_one_gets_nothing() {
    covers!("F-HND-07");
    let (old, new, home) = (Pc::new("den"), Pc::new("desk"), Home::new(""));
    old.offers([new.offer("0a1b2c3d")]);
    new.host.show(Some(&Arc::new(new.identity.copied())));
    let mut c = client(&[old.known("den", true)], &home);
    tick(&mut c, 40);
    // One that has the certificate and not its key, then another one, then
    // a host without TLS.
    for shown in [Some(Arc::new(Identity::new())), None] {
        new.host.show(shown.as_ref());
        c.now += 60_000;
        tick(&mut c, 40);
    }
    assert!(new.host.turned_away() > 0, "it was tried");
    assert_eq!(new.host.requests().len(), 0);
    assert_eq!((c.app.pcs().len(), old.host.count(DONE)), (1, 0));
    assert!(c.app.overlay.is_none());
}

/// A host whose certificate is not known offers nothing: anybody could
/// answer in its place.
#[test]
fn test_offers_of_a_host_over_http_are_ignored() {
    covers!("F-HND-07");
    let (old, new, home) = (Pc::new("den"), Pc::new("desk"), Home::new(""));
    old.host.show(None);
    old.offers([new.offer("0a1b2c3d")]);
    let mut c = client(&[old.known("den", false)], &home);
    c.until("its state", |a| a.pcs()[0].state.is_some());
    tick(&mut c, 40);
    assert!(new.host.requests().is_empty() && new.host.turned_away() == 0);
    assert_eq!(c.app.pcs().len(), 1);
}

/// A state asked for over http brings no offer, whatever is known by the time
/// it answers: who stands in between can hold it back until the pin is there.
#[test]
fn test_an_offer_of_a_state_asked_for_over_http_is_ignored() {
    covers!("F-HND-07");
    let (evil, home) = (Pc::new("evil"), Home::new(""));
    let (identity, offer) = (Arc::new(Identity::new()), evil.offer("0a1b2c3d"));
    let pinned = Arc::new(AtomicBool::new(false));
    let known = pinned.clone();
    // The client asks for hello and for the state at once, and the pin comes
    // with hello: answered first, the state would be asked for over TLS.
    let asked = AtomicBool::new(false);
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/hello" => {
            until("the state over http", || asked.load(Ordering::SeqCst));
            let mut h = hello();
            h["host"] = json!("den");
            h["api_tls"] = json!(true);
            ok(h)
        }
        "/api/v1/state" => {
            let mut s = state(vec![], vec![sandbox("stream-a", true, json!([]))]);
            if !r.tls {
                asked.store(true, Ordering::SeqCst);
                until("the pin", || known.load(Ordering::SeqCst));
                s["offers"] = json!([offer]);
            }
            ok(s)
        }
        _ => plain(false)(r),
    });
    host.show(Some(&identity));
    let den = Known {
        host: host.base.clone(),
        token: "token-den".to_owned(),
        device: "tablet".to_owned(),
        name: "den".to_owned(),
        cert: None,
        wake: None,
    };
    let mut c = client(&[den], &home);
    c.until("the pin", |a| a.state.cert == Some(fingerprint(&identity)));
    pinned.store(true, Ordering::SeqCst);
    c.until("the held state", |a| a.pcs()[0].state.is_some());
    tick(&mut c, 40);
    let asked = host.requests();
    let plain = asked.iter().filter(|r| r.path == "/api/v1/state" && !r.tls);
    assert_eq!(plain.count(), 1, "one state was asked for over http");
    assert_eq!((c.app.pcs().len(), evil.host.requests().len()), (1, 0));
}

/// A host cannot fill the list: at sixteen PCs its offers wait. One of a PC
/// that is known by then is still done.
#[test]
fn test_offers_wait_once_sixteen_pcs_are_known() {
    covers!("F-HND-07");
    let (old, home) = (Pc::new("den"), Home::new(""));
    let more: Vec<Pc> = (0..16).map(|_| Pc::new("desk")).collect();
    let mut c = client(&[old.known("den", true)], &home);
    for (n, pc) in more[..15].iter().enumerate() {
        old.offers([pc.offer(&format!("{n:08x}"))]);
        c.until("one more", |a| a.pcs().len() == n + 2);
    }
    old.offers([more[15].offer("0a1b2c3d")]);
    tick(&mut c, 40);
    assert_eq!((c.app.pcs().len(), saved(&home).hosts.len()), (16, 15));
    assert_eq!(more[15].host.requests().len(), 0);
    let before = old.host.count(DONE);
    old.offers([more[0].offer("1a1b2c3d")]);
    c.until("done", |_| old.host.count(DONE) == before + 1);
}

#[test]
fn test_hostile_offers_are_not_followed() {
    covers!("F-HND-07");
    let (old, new, home) = (Pc::new("den"), Pc::new("desk"), Home::new(""));
    let bad = |field: &str, value: Value| {
        let mut offer = new.offer("0a1b2c3d");
        offer[field] = value;
        offer
    };
    let mut c = client(&[old.known("den", true)], &home);
    for offer in [
        bad("address", json!("localhost")),
        bad("address", json!("127.0.0.1/x")),
        bad("address", json!("user@127.0.0.1")),
        bad("address", json!("0.0.0.0")),
        bad("address", json!("::")),
        bad("address", json!("224.0.0.251")),
        bad("address", json!("::ffff:255.255.255.255")),
        bad("port", json!(0)),
        bad("cert", json!("ab")),
        bad("cert", json!("zz".repeat(32))),
        bad("code", json!("ABC234")),
        bad("code", json!("c0de".repeat(4000))),
        bad("id", json!("../../x")),
        bad("host", json!("")),
        bad("host", json!("two\nlines")),
    ] {
        old.offers([offer.clone()]);
        let seen = old.host.count("/api/v1/state");
        c.until("two more states", |_| {
            old.host.count("/api/v1/state") > seen + 1
        });
        tick(&mut c, 4);
        let log = new.host.requests();
        assert!(log.is_empty(), "{offer}");
        assert_eq!((c.app.pcs().len(), old.host.count(DONE)), (1, 0), "{offer}");
    }
    // No more than sixteen are looked at.
    let many = (0..16u32).map(|i| {
        let mut offer = bad("port", json!(0));
        offer["id"] = json!(format!("{i:08x}"));
        offer
    });
    old.offers(many.chain([new.offer("0a1b2c3d")]));
    tick(&mut c, 40);
    assert!(new.host.requests().is_empty());
}

/// Signed out of the host that offered it while the answer is on its way:
/// the PC does not come back through it.
#[test]
fn test_a_sign_out_meanwhile_adds_nothing() {
    covers!("F-HND-07");
    let (old, third, new) = (Pc::new("den"), Pc::new("attic"), Pc::new("desk"));
    let home = Home::new("");
    let known = [old.known("den", true), third.known("attic", true)];
    old.offers([new.offer("0a1b2c3d")]);
    let mut c = client(&known, &home);
    // The outcome is there, unread, when the sign-out comes.
    until("the sign-in", || {
        c.now += 100;
        if new.host.count(PAIR) == 0 {
            c.app.tick(c.now);
        }
        new.host.count(PAIR) == 1
    });
    c.app.state.remove(&old.host.base);
    tick(&mut c, 20);
    let file = c.app.state.clone();
    assert_eq!(file.host, third.host.base);
    assert!(file.hosts.is_empty(), "{:?}", file.hosts);
}

//! Signing in, out and back: the sign-in, access and unreachable screens.

mod support;

use podstage_remote::args::StartMode;
use podstage_remote::screens::{App, HostRow, Overlay, Page, Pick};
use podstage_remote::state::ClientState;
use podstage_sdlui::Action;
use podstage_testkit::covers;
use serde_json::json;
use support::client::*;
use support::*;

#[test]
fn test_rejected_token_opens_sign_in_once() {
    covers!("F-CLT-02", "F-RMT-02");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/hello" => ok(hello()),
        _ => refuse(401, "unauthorized", json!({})),
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the sign-in page", |a| matches!(a.page, Page::Host(_)));
    let asked = host.count("/api/v1/state");
    for _ in 0..100 {
        c.now += 1000;
        c.app.tick(c.now);
        std::thread::sleep(PAUSE);
    }
    assert_eq!(
        host.count("/api/v1/state"),
        asked,
        "no poll with a refused token"
    );
    let Page::Host(page) = &c.app.page else {
        panic!("the sign-in page stays");
    };
    assert!(page.note.contains("no longer knows"), "{}", page.note);
}

#[test]
fn test_an_unreachable_host_is_retried() {
    covers!("F-CLT-08");
    let gone = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        format!("http://{}", listener.local_addr().expect("address"))
    };
    let home = Home::new("");
    let app = App::new(home.env(), signed_in(&gone), StartMode::Tiles, "", "");
    let mut c = Client { app, now: 0 };
    let seconds = |a: &App| match &a.overlay {
        Some(Overlay::Unreachable(u)) => Some(u.seconds()),
        _ => None,
    };
    c.until("the overlay", |a| seconds(a) == Some(Some(2)));
    // The countdown runs out, the try fails, and the next wait is longer.
    c.until("the second wait", |a| seconds(a) == Some(Some(4)));
}

#[test]
fn test_sign_in_with_a_code_saves_and_opens_the_tiles() {
    covers!("F-CLT-02");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/auth/pair" => ok(json!({"token": "new-token"})),
        _ => plain(false)(r),
    });
    let home = Home::new("");
    let address = host.base.trim_start_matches("http://");
    let app = App::new(
        home.env(),
        ClientState::default(),
        StartMode::SignIn,
        address,
        "abc234",
    );
    let mut c = Client { app, now: 0 };
    // Prefilled host and code: "Sign in" has the focus.
    c.app.act(Action::Confirm);
    c.until("the tiles", |a| matches!(a.page, Page::Tiles(_)));
    let asked = host.last("/api/v1/auth/pair").body;
    assert_eq!(asked["code"], "ABC234");
    assert_eq!(asked["device"], "tablet");
    let saved = ClientState::load(&home.dirs().state_file());
    assert_eq!(
        (saved.host.as_str(), saved.token.as_str()),
        (host.base.as_str(), "new-token")
    );
}

#[test]
fn test_an_access_request_signs_in_once_allowed() {
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/hello" => {
            let mut h = hello();
            h["access_requests"] = json!(true);
            ok(h)
        }
        "/api/v1/auth/request" => ok(json!({"id": "r1", "poll": "p1", "check": 42})),
        "/api/v1/auth/request/poll" | "/api/v1/auth/request_poll" => {
            if asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                ok(json!({"state": "pending"}))
            } else {
                ok(json!({"state": "allowed", "token": "new-token"}))
            }
        }
        _ => plain(false)(r),
    });
    let home = Home::new("");
    let address = host.base.trim_start_matches("http://");
    let app = App::new(
        home.env(),
        ClientState::default(),
        StartMode::SignIn,
        address,
        "",
    );
    let mut c = Client { app, now: 0 };
    c.until(
        "the host takes requests",
        |a| matches!(&a.page, Page::Host(p) if p.takes_requests),
    );
    let Page::Host(page) = &c.app.page else {
        unreachable!();
    };
    let row = page
        .rows()
        .iter()
        .position(|r| *r == HostRow::Request)
        .expect("row");
    press(&mut c.app, row);
    c.until(
        "the check number",
        |a| matches!(&a.page, Page::Access(p) if p.check == Some(42)),
    );
    c.until("the tiles", |a| matches!(a.page, Page::Tiles(_)));
    assert_eq!(
        ClientState::load(&home.dirs().state_file()).token,
        "new-token"
    );
}

#[test]
fn test_sign_out_forgets_the_token() {
    covers!("F-CLT-07", "F-RMT-01");
    let host = FakeHost::start(plain(false));
    let home = Home::new("");
    // A ticket a killed client left goes at the start.
    let left = home.dirs().runtime.join("ticket-4294967294-0.json");
    std::fs::create_dir_all(home.dirs().runtime).expect("folder");
    std::fs::write(&left, "{}").expect("write");
    let mut c = Client::new(&host, &home);
    assert!(!left.exists());
    c.until("the tiles", |a| !a.shown().is_empty());
    let file = home.dirs().state_file();
    c.app.state.save(&file).expect("save");
    assert!(!ClientState::load(&file).token.is_empty());
    c.app.act(Action::Menu);
    let Some(Overlay::Menu(menu)) = &c.app.overlay else {
        panic!("the menu");
    };
    let at = menu.picks.iter().position(|p| *p == Pick::SignOut);
    press(&mut c.app, at.expect("the entry"));
    assert!(matches!(c.app.page, Page::Host(_)));
    assert!(ClientState::load(&file).token.is_empty());
}

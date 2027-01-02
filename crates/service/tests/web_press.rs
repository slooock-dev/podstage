//! A press while the page learns a new state: the redraw waits for its end,
//! on every view, because the page gets no answer of the host before. Real
//! mouse and key events on live pages over canned answers (`web_support`), a
//! hold in virtual time.

use podstage_testkit::browser::{self, Page, present};
use podstage_testkit::covers;
use podstage_testkit::wait::until;
use serde_json::{Value, json};

use crate::manage::{site, state};
use crate::web_support::Site;

const PLAY: &str = "localStorage.setItem('podstage.mode', 'play');";

/// The polls of Play and Devices every half second: the page gives a press up
/// after three seconds, and Devices asks every five.
const SOON: &str = "{ const plain = window.setTimeout;
  window.setTimeout = (run, ms, ...rest) =>
    plain(run, ms === 2000 || ms === 5000 ? 500 : ms, ...rest); }";

/// Waits until the page asked `path` again and had the time to draw the
/// answer.
fn learned(page: &Page<'_>, s: &Site, path: &str) {
    let asked = || {
        let all = s.requests();
        all.iter().filter(|(_, p, _)| p == path).count()
    };
    let before = asked();
    until("the page's next poll", || asked() > before);
    page.eval(
        "new Promise((done) => setTimeout(() => requestAnimationFrame(() =>
           requestAnimationFrame(() => done(true))), 200))",
    );
}

/// Two tiles change while one is pressed.
fn blocked() -> Value {
    let mut next = state();
    for at in [0, 2] {
        next["sandboxes"][at]["status"] = json!("blocked");
        next["sandboxes"][at]["blockers"] = json!([{"code": "image_missing",
            "detail": "the session image is not built", "answers": []}]);
    }
    next
}

#[test]
fn a_press_in_play_outlasts_a_new_state() {
    covers!("F-WEB-04", "F-UI-01");
    let Some(browser) = browser::open() else {
        return;
    };
    let tile = "[data-key=\"tile:stream-a\"]";
    for by_key in [false, true] {
        let s = site();
        s.answer("POST", "/api/v1/session/connect", 200, connect());
        s.script(&format!("{PLAY} {SOON}"));
        let page = browser.page();
        page.goto(&s.url("/"));
        page.wait_for(tile);
        page.eval(&format!("document.querySelector('{tile}').focus()"));
        let at = if by_key {
            page.key(" ", true);
            None
        } else {
            Some(page.press_on(tile))
        };
        s.answer("GET", "/api/v1/state", 200, blocked());
        learned(&page, &s, "/api/v1/state");
        match at {
            Some(at) => page.release(at),
            None => page.key(" ", false),
        }
        page.wait_for("[data-key=\"back\"]");
        // The press is over: the page shows what it learned.
        page.click_on("[data-key=\"back\"]");
        page.wait_until(&format!(
            "document.querySelector('{tile}')?.textContent.includes('image missing')"
        ));
        assert_eq!(page.console_errors(), Vec::<String>::new(), "{by_key}");
    }
}

/// A page of Manage, which polls and draws by itself: a request that comes in
/// while a button is pressed puts a card above it.
#[test]
fn a_press_in_manage_outlasts_a_new_card() {
    covers!("F-WEB-12", "F-UI-01");
    let Some(browser) = browser::open() else {
        return;
    };
    let s = site();
    s.script(SOON);
    let page = browser.page();
    page.goto(&s.url("/#devices"));
    let at = page.press_on("[data-key=\"rename-d1\"]");
    let request = json!({"id": "0a1b2c3d", "name": "steamdeck", "address": "192.0.2.66",
        "check": 42, "created": 1800000000});
    s.answer(
        "GET",
        "/api/v1/auth/requests",
        200,
        json!({"enabled": true, "requests": [request]}),
    );
    learned(&page, &s, "/api/v1/auth/requests");
    page.release(at);
    page.wait_for(".m-dialog");
    page.wait_for("[data-key=\"deny-0a1b2c3d\"]");
    assert_eq!(page.console_errors(), Vec::<String>::new());
}

/// Holding Stop through a new state still stops: the redraw would let go of
/// the button. The hold begins with the poll that brings the state.
#[test]
fn a_hold_outlasts_a_new_state() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let s = site();
    s.answer("POST", "/api/v1/session/connect", 200, connect());
    s.answer("POST", "/api/v1/session/stop", 202, json!({"job": "j1"}));
    s.answer_partial("GET", "/api/v1/jobs/j1", 200, json!({"state": "done"}));
    let mut next = state();
    next["sessions"][0]["saves_elsewhere"] =
        json!([{"game": "demo-racer", "name": "Demo Racer", "holder": null, "at": 1}]);
    s.script(&format!(
        "{PLAY} after(500, '[data-key=\"tile:stream-b\"]');
         let polls = 0;
         const plain = window.fetch;
         window.fetch = (...args) => {{
           if (String(args[0]).endsWith('/state') && document.querySelector('.stop') && ++polls === 2) {{
             document.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'y' }}));
           }}
           return plain(...args);
         }};"
    ));
    let changed = vec![(200, state()), (200, state()), (200, state()), (200, next)];
    s.answer_queue("GET", "/api/v1/state", changed);
    let dom = s.dom("/", 9000);
    assert_eq!(s.sent("POST", "/api/v1/session/stop").len(), 1, "{dom}");
}

fn connect() -> Value {
    json!({"name": "podstage", "addresses": ["192.168.1.50"], "port": 47989, "app": "stream-a"})
}

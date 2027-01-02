//! The Sandboxes page: its list, the head of the chosen one, its dialogs and
//! its jobs, in headless Chromium over canned answers (`web_support`). The
//! settings are in `web_sandbox_settings.rs`.

use podstage_testkit::browser::{self, Browser, Page, present};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_sandbox_settings::until;
use crate::web_support::{Site, fixture};

/// The page over `s` once the chosen sandbox stands.
pub fn open<'a>(browser: &'a Browser, s: &Site) -> Page<'a> {
    let page = browser.page();
    page.goto(&s.url("/#sandboxes"));
    page.wait_until("document.querySelector('[data-key=\"rename\"]')?.checkVisibility()");
    page
}

/// Chooses a sandbox of the list.
pub fn pick(page: &Page<'_>, name: &str) {
    page.click_on(&format!("[data-key=\"box:{name}\"]"));
    page.wait_until(&format!(
        "document.querySelector('.m-sb-head h1').textContent === '{name}'"
    ));
}

/// The sandboxes of the fixture, each with the changes of its place.
pub fn boxes(changes: &[Value]) -> Value {
    let mut list = fixture(THREE, "sandboxes");
    for (sb, change) in list["sandboxes"]
        .as_array_mut()
        .expect("list")
        .iter_mut()
        .zip(changes)
    {
        for (key, value) in change.as_object().expect("object") {
            sb[key] = value.clone();
        }
    }
    list
}

pub fn shown(page: &Page<'_>, selector: &str) -> bool {
    page.eval(&format!(
        "Boolean([...document.querySelectorAll('{selector}')].find((n) => n.checkVisibility()))"
    )) == json!(true)
}

fn said(page: &Page<'_>, text: &str) {
    page.wait_until(&format!(
        "document.querySelector('.m-sb-said').textContent.includes({})",
        json!(text)
    ));
}

/// Gives the answer of a dialog that takes none in its first moment.
fn answer(page: &Page<'_>, selector: &str) {
    let selector = format!(".m-dialog {selector}");
    page.wait_for(&selector);
    std::thread::sleep(std::time::Duration::from_millis(700));
    page.click_on(&selector);
}

fn focused(page: &Page<'_>) -> Value {
    page.eval("document.activeElement.dataset.key")
}

/// The canned host answers no picture: a frame of a running session.
pub const FRAME: &str = "const plain = window.fetch;
    window.fetch = async (url, options) => {
      if (!String(url).includes('/session/preview.png')) return plain(url, options);
      const frame = new OffscreenCanvas(128, 80);
      const g = frame.getContext('2d');
      const sky = g.createLinearGradient(0, 0, 0, 80);
      sky.addColorStop(0, '#2b5a8c');
      sky.addColorStop(1, '#d8a45c');
      g.fillStyle = sky;
      g.fillRect(0, 0, 128, 80);
      return new Response(await frame.convertToBlob(), { headers: { ETag: '1' } });
    };";

// -- the list and the head --------------------------------------------------

#[test]
fn the_list_names_every_state_and_the_chosen_one_stands_beside_it() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08", "F-UI-04", "R-UI-06");
    let s = site();
    s.answer(
        "GET",
        "/api/v1/sandboxes",
        200,
        boxes(&[json!({}), json!({}), json!({"login": "bootstrapped"})]),
    );
    let page = open(&browser, &s);
    assert_eq!(
        page.eval(
            "[...document.querySelectorAll('.m-sb-item .m-sb-text')].map((n) => n.textContent)"
        ),
        json!([
            "stream-aready",
            "stream-b● running",
            "stream-csign-in missing"
        ])
    );
    assert_eq!(page.text(".m-sb-head h1"), "stream-a");
    assert_eq!(page.text("[data-action=\"session.start\"]"), "Start");
    assert!(shown(&page, "[data-action=\"session.start\"]"));

    // What runs is locked, and says so.
    pick(&page, "stream-b");
    assert!(shown(&page, "[data-action=\"sandboxes.show_session\"]"));
    assert!(!shown(&page, "[data-action=\"session.start\"]"));
    for key in ["rename", "delete", "discard"] {
        assert_eq!(
            page.eval(&format!(
                "document.querySelector('[data-key=\"{key}\"]').getAttribute('aria-disabled')"
            )),
            "true",
            "{key}"
        );
    }
    assert!(page.text(".m-set-end").contains("Locked while running."));
    page.click_on("[data-key=\"delete\"]");
    assert!(!shown(&page, ".m-dialog"));

    // The one without a sign-in asks for it first.
    pick(&page, "stream-c");
    assert!(shown(&page, "[data-action=\"sandboxes.host_login\"]"));
    assert!(page.text(".m-sb-line").contains("Sign in to Steam once"));
}

#[test]
fn a_running_session_has_its_picture_in_the_list_and_the_others_a_letter() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    script(&s, FRAME);
    let page = open(&browser, &s);
    page.wait_for("[data-key=\"box:stream-b\"] canvas:not([hidden])");
    assert!(!shown(
        &page,
        "[data-key=\"box:stream-b\"] .m-sb-tile > span"
    ));
    assert!(!shown(&page, "[data-key=\"box:stream-a\"] canvas"));
    assert_eq!(page.text("[data-key=\"box:stream-a\"] .m-sb-tile"), "S");
    // It goes with the session.
    s.answer("GET", "/api/v1/state", 200, idle_state());
    page.wait_for("[data-key=\"box:stream-b\"] canvas[hidden]");
}

#[test]
fn one_sandbox_shows_its_settings_without_a_list() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, idle_state());
    let mut one = boxes(&[]);
    one["sandboxes"].as_array_mut().expect("list").truncate(1);
    s.answer("GET", "/api/v1/sandboxes", 200, one);
    let page = open(&browser, &s);
    assert!(!shown(&page, ".m-sb-list"));
    assert!(shown(&page, ".m-sb-head [data-action=\"sandboxes.add\"]"));

    let s = site();
    s.answer("GET", "/api/v1/sandboxes", 200, json!({"sandboxes": []}));
    let page = browser.page();
    page.goto(&s.url("/#sandboxes"));
    page.wait_until(
        "[...document.querySelectorAll('.placeholder')].some((n) => n.checkVisibility())",
    );
    assert!(shown(&page, "[data-action=\"sandboxes.add\"]"));
    assert!(!shown(&page, ".m-sb-head"));
}

#[test]
fn back_leads_from_the_settings_to_the_list_and_a_poll_keeps_the_focus() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-02", "F-WEB-08");
    let s = site();
    let page = open(&browser, &s);
    pick(&page, "stream-c");
    page.eval("document.querySelector('[data-key=\"rename\"]').focus()");
    // A new sandbox of another page joins the list meanwhile.
    let mut four = boxes(&[]);
    let mut new = four["sandboxes"][0].clone();
    new["name"] = json!("stream-d");
    four["sandboxes"]
        .as_array_mut()
        .expect("list")
        .insert(0, new);
    s.answer("GET", "/api/v1/sandboxes", 200, four);
    let mut moved = state();
    moved["config_rev"] = json!(2);
    s.answer("GET", "/api/v1/state", 200, moved);
    page.wait_for("[data-key=\"box:stream-d\"]");
    assert_eq!(focused(&page), "rename");
    assert_eq!(page.text(".m-sb-head h1"), "stream-c");

    page.press("Escape");
    page.wait_until("document.activeElement.dataset.key === 'box:stream-c'");
    page.press("ArrowUp");
    assert_eq!(focused(&page), "box:stream-b");
}

#[test]
fn an_unanswered_read_keeps_the_rows() {
    if !present() {
        return;
    }
    covers!("T-UI-06");
    let s = site();
    let ok = (200, fixture(THREE, "sandboxes"));
    s.answer_queue(
        "GET",
        "/api/v1/sandboxes",
        vec![
            ok,
            (
                500,
                json!({"error": {"code": "config_invalid", "detail": "bad file"}}),
            ),
        ],
    );
    let mut moved = state();
    moved["config_rev"] = json!(2);
    s.answer_queue(
        "GET",
        "/api/v1/state",
        vec![(200, state()), (200, state()), (200, moved)],
    );
    let dom = page(&s, "sandboxes", 9000);
    assert!(dom.contains("stream-c"), "{dom}");
    assert!(dom.contains("bad file"), "{dom}");
}

// -- the main button --------------------------------------------------------

#[test]
fn start_asks_what_its_gates_ask_and_says_why_it_does_not() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    s.answer_queue(
        "POST",
        "/api/v1/session/check",
        vec![
            (
                200,
                json!({"blockers": [{"code": "host_lock", "detail": "A game runs.", "answers": ["force"]}]}),
            ),
            (200, json!({"blockers": []})),
        ],
    );
    s.answer("POST", "/api/v1/session/start", 202, started());
    let mut died = job(json!(null));
    died["state"] = json!("failed");
    died["code"] = json!("session_died");
    died["error"] = json!("gone");
    s.answer("GET", "/api/v1/jobs/j1", 200, died);
    let page = open(&browser, &s);
    page.click("session.start");
    answer(&page, "[data-key=\"force\"]");
    page.wait_until("document.querySelector('.m-sb-said.error')?.textContent");
    assert_eq!(
        s.sent("POST", "/api/v1/session/start"),
        [json!({"sandbox": "stream-a", "force": true})]
    );
    assert!(shown(&page, "[data-action=\"session.start\"]"));
}

#[test]
fn show_session_opens_the_sessions_on_it() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    let page = open(&browser, &s);
    pick(&page, "stream-b");
    page.click("sandboxes.show_session");
    page.wait_until("document.querySelector('[data-page=session]').getAttribute('aria-current')");
    page.wait_until(
        "document.querySelector('.m-tabs [aria-selected=true]')?.textContent.includes('stream-b')",
    );
    assert_eq!(
        page.eval("sessionStorage.getItem('podstage.manage.show')"),
        Value::Null
    );
}

/// A device is not at the host's screen: it signs in over the stream.
#[test]
fn a_device_signs_in_over_the_stream_and_finishes_it() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04");
    let s = site();
    let mut idle = idle_state();
    idle["caller"] = json!("device");
    s.answer("GET", "/api/v1/state", 200, idle.clone());
    s.answer(
        "GET",
        "/api/v1/sandboxes",
        200,
        boxes(&[json!({"login": "none"})]),
    );
    s.answer("POST", "/api/v1/session/login", 202, started());
    s.answer("POST", "/api/v1/session/finish-login", 202, started());
    job_of(
        &s,
        json!({"sandbox": "stream-a", "container": "c", "since": 7}),
    );
    let page = open(&browser, &s);
    assert_eq!(
        page.eval("document.querySelector('[data-action=\"sandboxes.host_login\"]')"),
        Value::Null
    );
    page.click("session.login");
    until(|| !s.sent("POST", "/api/v1/session/login").is_empty());
    assert_eq!(
        s.sent("POST", "/api/v1/session/login"),
        [json!({"sandbox": "stream-a"})]
    );

    let mut session = state()["sessions"][0].clone();
    session["sandbox"] = json!("stream-a");
    session["login"] = json!(true);
    session["since"] = json!(7);
    idle["sessions"] = json!([session]);
    s.answer("GET", "/api/v1/state", 200, idle);
    page.click("session.finish_login");
    until(|| !s.sent("POST", "/api/v1/session/finish-login").is_empty());
    assert_eq!(
        s.sent("POST", "/api/v1/session/finish-login"),
        [json!({"sandbox": "stream-a", "since": 7})]
    );
}

#[test]
fn a_host_login_runs_as_a_job_and_says_to_close_steam() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, idle_state());
    s.answer(
        "GET",
        "/api/v1/sandboxes",
        200,
        boxes(&[json!({"login": "none"})]),
    );
    s.answer(
        "POST",
        "/api/v1/sandboxes/stream-a/host-login/run",
        202,
        started(),
    );
    let mut running = job(json!(null));
    running["state"] = json!("running");
    running["progress"] =
        json!({"text": "Steam is open.", "index": null, "total": null, "fraction": null});
    s.answer("GET", "/api/v1/jobs/j1", 200, running);
    let page = open(&browser, &s);
    page.click_on(".m-sb-head [data-action=\"sandboxes.host_login\"]");
    answer(&page, "[data-key=\"host-login-yes\"]");
    said(&page, "close Steam when you are signed in");
    said(&page, "Steam is open.");
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes/stream-a/host-login/run"),
        [json!({})]
    );
    job_of(&s, json!({"name": "stream-a", "login": "logged_in"}));
    said(&page, "can start");
}

// -- a new one, another name, its end ---------------------------------------

#[test]
fn a_new_sandbox_takes_a_name_and_is_the_chosen_one() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04", "F-SBX-01");
    let s = site();
    let mut new = fixture(THREE, "sandboxes")["sandboxes"][0].clone();
    new["name"] = json!("stream-d");
    new["steam"] = json!(false);
    s.answer("POST", "/api/v1/sandboxes", 201, new);
    let page = open(&browser, &s);
    page.click("sandboxes.add");
    page.fill(".m-dialog input[name=name]", "stream-d");
    page.click_on(".m-dialog input[name=steam]");
    page.click_on(".m-dialog button[type=submit]");
    page.wait_until("document.querySelector('.m-sb-head h1').textContent === 'stream-d'");
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes"),
        [json!({"name": "stream-d", "steam": false})]
    );
    assert!(!shown(&page, ".m-dialog"));
    said(&page, "created");
}

#[test]
fn a_new_sandbox_can_adopt_an_existing_folder() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04");
    let s = site();
    s.answer(
        "GET",
        "/api/v1/sandboxes/adoptable",
        200,
        fixture(THREE, "adoptable"),
    );
    let check = fixture(THREE, "adoptable_check");
    s.answer("POST", "/api/v1/sandboxes/adopt-check", 200, check.clone());
    s.answer(
        "POST",
        "/api/v1/sandboxes",
        201,
        fixture(THREE, "sandboxes")["sandboxes"][0].clone(),
    );
    let page = open(&browser, &s);
    page.click("sandboxes.add");
    page.click("sandboxes.adopt");
    page.wait_until("document.querySelector('.m-dialog select option')");
    page.click("sandboxes.adopt_check");
    page.wait_until("document.querySelector('.m-dialog input[name=name]').value");
    page.click_on(".m-dialog button[type=submit]");
    page.wait_until("!document.querySelector('.m-dialog')");
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes"),
        [json!({"name": "spare", "steam": true, "home": check["path"]})]
    );
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes/adopt-check"),
        [json!({"path": check["path"]})]
    );
}

#[test]
fn a_renamed_sandbox_stays_the_chosen_one() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04", "F-SBX-01");
    let s = site();
    let mut row = fixture(THREE, "sandboxes")["sandboxes"][2].clone();
    row["name"] = json!("demo");
    s.answer("POST", "/api/v1/sandboxes/stream-c/rename", 200, row);
    let page = open(&browser, &s);
    pick(&page, "stream-c");
    page.click("sandboxes.rename");
    page.fill(".m-dialog input", "demo");
    page.click_on(".m-dialog [data-action=\"sandboxes.rename\"]");
    page.wait_until("document.querySelector('.m-sb-head h1').textContent === 'demo'");
    said(&page, "'stream-c' is now 'demo'.");
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes/stream-c/rename"),
        [json!({"name": "demo"})]
    );
    assert!(!shown(&page, "[data-key=\"box:stream-c\"]"));
}

#[test]
fn deleting_the_data_asks_for_the_name_and_chooses_another() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04", "R-UI-09");
    let s = site();
    s.answer("DELETE", "/api/v1/sandboxes/stream-a", 202, started());
    job_of(
        &s,
        json!({"name": "stream-a", "home": "/h", "data_deleted": true}),
    );
    let page = open(&browser, &s);
    page.click("sandboxes.delete");
    page.click_on(".m-dialog input[value=data]");
    let locked = "document.querySelector('.m-dialog button[type=submit]').disabled";
    assert_eq!(page.eval(locked), true);
    page.fill(".m-dialog input[type=text]", "stream-a");
    page.wait_until(&format!("!{locked}"));
    let mut rest = boxes(&[]);
    rest["sandboxes"].as_array_mut().expect("list").remove(0);
    s.answer("GET", "/api/v1/sandboxes", 200, rest);
    answer(&page, "button[type=submit]");
    page.wait_until("document.querySelector('.m-sb-head h1').textContent === 'stream-b'");
    assert_eq!(
        s.sent("DELETE", "/api/v1/sandboxes/stream-a"),
        [json!({"delete_data": true})]
    );
    said(&page, "'stream-a' and its folder are deleted.");
    // Not on the delete button of the next one.
    page.wait_until("document.activeElement.dataset.key === 'box:stream-b'");
}

// -- its storage ------------------------------------------------------------

/// A measurement holds the lane of every maintenance job, so the page starts
/// none by itself. It shows the last one.
#[test]
fn the_size_is_measured_at_its_button_only() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04");
    let s = site();
    s.answer(
        "GET",
        "/api/v1/sandboxes/stream-a/sizes",
        200,
        json!({"sandbox": "stream-a", "home": 48_000_000_000_i64, "overlay": null,
            "measured": 1_800_000_000}),
    );
    s.answer("POST", "/api/v1/sandboxes/stream-a/sizes", 202, started());
    let mut done = job(json!({"sandbox": "stream-a", "home": 1_000_000_000,
        "overlay": 3_000_000_000_i64, "measured": 1_800_000_100}));
    s.answer("GET", "/api/v1/jobs/j1", 200, done.clone());
    s.answer(
        "POST",
        "/api/v1/sandboxes/stream-a/clear-overlay",
        202,
        started(),
    );
    let page = open(&browser, &s);
    let text = "[...document.querySelectorAll('.m-set')].filter((n) =>
        n.querySelector('[data-key=\"measure\"], [data-key=\"discard\"]')).map((n) => n.textContent).join()";
    page.wait_until(&format!("({text}).includes('As of')"));
    assert!(
        page.eval(text)
            .as_str()
            .expect("text")
            .contains("not measurable")
    );
    assert!(
        s.sent("POST", "/api/v1/sandboxes/stream-a/sizes")
            .is_empty()
    );

    page.click("sandboxes.measure");
    page.wait_until(&format!("!({text}).includes('not measurable')"));
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes/stream-a/sizes"),
        [json!({})]
    );

    // The host keeps the measurement from before the discard.
    done["result"] = json!({});
    done["finished"] = json!(1_800_000_200);
    s.answer("GET", "/api/v1/jobs/j1", 200, done);
    page.click("sandboxes.clear_overlay");
    answer(&page, "[data-key=\"clear-yes\"]");
    said(&page, "are gone");
    page.wait_until(&format!("({text}).includes('none yet')"));
}

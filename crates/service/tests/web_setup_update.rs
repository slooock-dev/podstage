//! The Updates card of Setup in headless Chromium over canned answers: the
//! look, the update by button, its end either way, and the way back.

use podstage_testkit::browser::{self, present};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::{Site, fixture};

const NEW: &str = "999.1.0";

fn hello(version: &str) -> Value {
    let mut hello = fixture("one-sandbox", "hello");
    hello["version"] = json!(version);
    hello
}

fn own() -> String {
    fixture("one-sandbox", "hello")["version"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn found(more: Value) -> Value {
    let mut info = json!({"current": own(), "latest": NEW, "newer": true,
        "url": "https://github.com/slooock-dev/podstage/releases/tag/v999.1.0",
        "image_rebuild": false});
    for (key, value) in more.as_object().unwrap() {
        info[key] = value.clone();
    }
    info
}

fn service_with(update: Value) -> Value {
    let mut service = service();
    service["update"] = update;
    service
}

/// The page of a device that manages, where a look finds `more`.
fn site_of(more: Value) -> Site {
    let s = site();
    s.answer("GET", "/api/v1/state", 200, device_state());
    s.answer("POST", "/api/v1/update", 200, found(more));
    s
}

/// Presses on the first load only: the page of the new version loads anew.
fn press_update(s: &Site) {
    script(
        s,
        &format!(
            "if (!sessionStorage.pressed) {{ sessionStorage.pressed = 1; {} {} }}",
            click(900, "setup.update"),
            click(1700, "setup.update_install")
        ),
    );
}

#[test]
fn nothing_is_looked_up_and_no_button_offered_without_a_press() {
    if !present() {
        return;
    }
    covers!("F-UPD-05", "F-UI-09");
    let s = site_of(json!({"install": true}));
    let dom = page(&s, "setup", 4000);
    assert!(has_action(&dom, "setup.update"), "{dom}");
    assert!(!has_action(&dom, "setup.update_install"), "{dom}");
    assert!(s.sent("POST", "/api/v1/update").is_empty());
    let back = element(&dom, "data-action=\"setup.update_back\"", ">");
    assert!(back.contains("hidden"), "{back}");
}

#[test]
fn a_release_that_cannot_be_installed_from_here_says_why() {
    if !present() {
        return;
    }
    covers!("F-UPD-05");
    let s = site_of(json!({"why": "This release is not complete yet."}));
    script(&s, &click(900, "setup.update"));
    let dom = page(&s, "setup", 4000);
    assert!(
        dom.contains("This release is not complete yet. Install the update by hand."),
        "{dom}"
    );
    assert!(has_action(&dom, "setup.open_release"), "{dom}");
    assert!(!has_action(&dom, "setup.update_install"), "{dom}");
}

#[test]
fn a_press_installs_what_the_page_showed_and_comes_back_as_it() {
    if !present() {
        return;
    }
    covers!("F-UPD-05");
    let s = site_of(json!({"install": true}));
    s.answer("POST", "/api/v1/update/install", 202, started());
    job_of(&s, json!({"version": NEW}));
    s.answer_queue(
        "GET",
        "/api/v1/hello",
        vec![
            (200, hello(&own())),
            (200, hello(&own())),
            (200, hello(NEW)),
        ],
    );
    press_update(&s);
    let dom = page(&s, "setup", 9000);
    assert_eq!(
        s.sent("POST", "/api/v1/update/install"),
        [json!({"version": NEW})]
    );
    // The page of the new version, loaded anew.
    assert!(dom.contains(&format!("mono\">{NEW}<")), "{dom}");
}

#[test]
fn a_version_that_did_not_start_is_told_of() {
    if !present() {
        return;
    }
    covers!("F-UPD-06");
    let why = "It did not answer. The version before runs again, with its settings and devices.";
    let gone = json!({"failed": {"version": NEW, "why": why}});
    let s = site_of(json!({"install": true}));
    s.answer("POST", "/api/v1/update/install", 202, started());
    job_of(&s, json!({"version": NEW}));
    s.answer_queue(
        "GET",
        "/api/v1/service",
        vec![
            (200, service()),
            (200, service_with(json!({"running": NEW}))),
            (200, service_with(gone.clone())),
        ],
    );
    press_update(&s);
    let dom = page(&s, "setup", 9000);
    let line = format!("podstage did not change to version {NEW}. {why}");
    assert!(dom.contains(&line), "{dom}");

    // Whoever opens the page later reads it too.
    let s = site_of(json!({"why": "This version did not start here before."}));
    s.answer("GET", "/api/v1/service", 200, service_with(gone));
    let dom = page(&s, "setup", 4000);
    assert!(dom.contains(&line), "{dom}");
}

/// The new version answers, and the host goes back all the same: nothing is
/// said to have worked before the host says that the change is over.
#[test]
fn a_version_on_trial_is_no_success_yet() {
    if !present() {
        return;
    }
    covers!("F-UPD-06");
    let why = "It did not answer. The version before runs again, with its settings and devices.";
    let s = site_of(json!({"install": true}));
    s.answer("POST", "/api/v1/update/install", 202, started());
    job_of(&s, json!({"version": NEW}));
    let (old, new) = ((200, hello(&own())), (200, hello(NEW)));
    s.answer_queue(
        "GET",
        "/api/v1/hello",
        vec![old.clone(), new.clone(), new, old],
    );
    let trial = (200, service_with(json!({"running": NEW})));
    let gone = json!({"failed": {"version": NEW, "why": why}});
    s.answer_queue(
        "GET",
        "/api/v1/service",
        vec![
            (200, service()),
            trial.clone(),
            trial,
            (200, service_with(gone)),
        ],
    );
    press_update(&s);
    let dom = page(&s, "setup", 9000);
    let line = format!("podstage did not change to version {NEW}. {why}");
    assert!(dom.contains(&line), "{dom}");
}

#[test]
fn a_refused_update_says_why_and_the_buttons_come_back() {
    if !present() {
        return;
    }
    covers!("F-UPD-05");
    let s = site_of(json!({"install": true}));
    s.answer("POST", "/api/v1/update/install", 202, started());
    let mut job = job(json!(null));
    job["state"] = json!("failed");
    job["code"] = json!("update_failed");
    job["error"] = json!("the file of version 999.1.0 says something else of itself (exit 0)");
    s.answer("GET", "/api/v1/jobs/j1", 200, job);
    press_update(&s);
    let dom = page(&s, "setup", 5000);
    assert!(
        dom.contains("the file of version 999.1.0 says something else of itself"),
        "{dom}"
    );
    assert!(!element(&dom, "data-action=\"setup.update\"", ">").contains("disabled"));
}

#[test]
fn the_way_back_asks_first_and_a_local_page_says_how_to_go_on() {
    if !present() {
        return;
    }
    covers!("F-UPD-06");
    let s = site();
    s.answer(
        "GET",
        "/api/v1/service",
        200,
        service_with(json!({"previous": "0.0.9"})),
    );
    s.answer("POST", "/api/v1/update/back", 202, started());
    job_of(&s, json!({"version": "0.0.9"}));
    script(&s, &click(900, "setup.update_back"));
    let dom = page(&s, "setup", 4000);
    assert!(dom.contains("Back to 0.0.9?"), "{dom}");
    assert!(s.sent("POST", "/api/v1/update/back").is_empty());

    s.answer_queue(
        "GET",
        "/api/v1/hello",
        vec![(200, hello(&own())), (200, hello("0.0.9"))],
    );
    script(
        &s,
        &format!(
            "{} after(1700, '[data-key=\"update-back-yes\"]');",
            click(900, "setup.update_back")
        ),
    );
    let dom = page(&s, "setup", 7000);
    assert_eq!(s.sent("POST", "/api/v1/update/back"), [json!({})]);
    assert!(dom.contains("podstage runs as version 0.0.9."), "{dom}");
    assert!(
        dom.contains("Open this page again from the tray icon or the menu."),
        "{dom}"
    );
}

/// Keeps a picture of the card in `$PODSTAGE_UI_SHOTS` when it is set.
#[test]
fn the_card_fits_a_phone_in_every_state() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UPD-05");
    let why = "It did not answer. The version before runs again, with its settings and devices.";
    let folder = "podstage cannot put a new file into the folder of its AppImage.";
    let gone = json!({"previous": "0.10.4", "failed": {"version": NEW, "why": why}});
    for lang in ["en", "de"] {
        let states = [
            (
                "offer",
                json!({"install": true}),
                json!({"previous": "0.10.4"}),
            ),
            ("why", json!({"why": folder}), json!({})),
            ("failed", json!({"newer": false}), gone.clone()),
        ];
        for (name, more, update) in states {
            let s = site_of(more);
            if lang == "de" {
                german(&s);
            }
            s.answer("GET", "/api/v1/service", 200, service_with(update));
            let page = browser.page();
            page.goto(&s.url("/#setup"));
            // What the service says moves the button: it is there first.
            page.wait_until(
                "document.querySelector('[data-action=\"setup.host_name\"]')?.value === 'podstage'",
            );
            page.click("setup.update");
            page.wait_until(
                "document.querySelector('[data-action=\"setup.update\"]').closest('.card')\
                 .querySelector('[role=status]').childElementCount > 0",
            );
            for (width, height) in [(1280, 800), (390, 844)] {
                page.resize(width, height);
                let wide = page.eval("document.documentElement.scrollWidth - window.innerWidth");
                assert!(wide.as_i64().is_some_and(|w| w <= 0), "{width}: {wide}");
                page.eval(
                    "document.querySelector('[data-action=\"setup.update\"]').closest('.card')\
                     .scrollIntoView({block: 'center'})",
                );
                if let Some(dir) = std::env::var_os("PODSTAGE_UI_SHOTS") {
                    let dir = std::path::PathBuf::from(dir);
                    std::fs::create_dir_all(&dir).expect("the folder");
                    page.screenshot(&dir.join(format!("update-{name}-{lang}-{width}.png")));
                }
            }
        }
    }
}

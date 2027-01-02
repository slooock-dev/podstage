//! The settings of a sandbox on the Sandboxes page: each saves by itself
//! and sends only what changed (`web/js/manage/sandbox_settings.mjs`), in
//! headless Chromium over canned answers.

use podstage_testkit::browser::{self, Page};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_sandboxes::{FRAME, boxes, open, pick, shown};
use crate::web_support::{Site, fixture};

const A: &str = "/api/v1/sandboxes/stream-a";
const GAME: &str = "/api/v1/sandboxes/stream-a/games/example-game";

/// The host takes a change of stream-a and answers it with `change`.
fn takes(s: &Site, change: Value) {
    s.answer("PATCH", A, 200, boxes(&[change])["sandboxes"][0].clone());
}

fn refuses(s: &Site, field: &str, why: &str) {
    s.answer(
        "PATCH",
        A,
        400,
        json!({"error": {"code": "invalid", "detail": "no", "fields": {field: why}}}),
    );
}

/// The text of the row that holds the control `key`.
fn row(key: &str) -> String {
    format!("document.querySelector('[data-key=\"{key}\"]').closest('.m-set').textContent")
}

fn says(page: &Page<'_>, key: &str, text: &str) {
    page.wait_until(&format!("{}.includes({})", row(key), json!(text)));
}

/// The control `key` is saved; from now on the host lists stream-a with
/// `change`, which a read every ten seconds would else take back.
fn saved(page: &Page<'_>, s: &Site, key: &str, change: Value) {
    says(page, key, "Saved.");
    s.answer("GET", "/api/v1/sandboxes", 200, boxes(&[change]));
}

fn value(page: &Page<'_>, key: &str) -> Value {
    page.eval(&format!(
        "(({{ type, checked, value }}) => type === 'checkbox' ? checked : value)(
           document.querySelector('[data-key=\"{key}\"]'))"
    ))
}

/// Chooses an option as its picker does.
fn select(page: &Page<'_>, key: &str, value: &str) {
    page.eval(&format!(
        "(() => {{ const s = document.querySelector('[data-key=\"{key}\"]'); s.focus();
           s.value = {}; s.dispatchEvent(new Event('change')); }})()",
        json!(value)
    ));
}

fn advanced(page: &Page<'_>) {
    page.click_on("[data-key=\"advanced\"]");
}

fn polls(s: &Site) -> usize {
    s.sent("GET", "/api/v1/state").len()
}

/// Waits for what the page sends.
pub fn until(sent: impl Fn() -> bool) {
    for _ in 0..1000 {
        if sent() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    panic!("the page did not send it");
}

/// Waits until the page has read the state twice more.
fn two_polls(s: &Site) {
    let seen = polls(s);
    until(|| polls(s) >= seen + 2);
}

#[test]
fn a_switch_saves_at_once_and_only_itself() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04", "F-SBX-01");
    let s = site();
    takes(&s, json!({"dynamic_resolution": true}));
    let page = open(&browser, &s);
    page.click_on("[data-key=\"dynamic_resolution\"]");
    says(&page, "dynamic_resolution", "Saved.");
    assert_eq!(s.sent("PATCH", A), [json!({"dynamic_resolution": true})]);
    assert!(
        page.eval(&row("resolution"))
            .as_str()
            .is_some_and(|t| t.starts_with("Otherwise"))
    );

    // A refused one shows what the host has, and the reason in its row.
    advanced(&page);
    refuses(&s, "library_rw", "runs alone");
    page.click_on("[data-key=\"library_rw\"]");
    says(&page, "library_rw", "runs alone");
    assert_eq!(value(&page, "library_rw"), false);
    assert_eq!(s.sent("PATCH", A)[1], json!({"library_rw": true}));
}

#[test]
fn a_refused_text_stays_in_its_field_and_no_poll_takes_it() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04", "T-UI-06");
    let s = site();
    refuses(&s, "port_base", "taken by stream-b");
    let page = open(&browser, &s);
    advanced(&page);

    // Typed and not sent: a poll leaves it.
    page.eval(
        "(() => { const n = document.querySelector('[data-key=\"port_base\"]'); n.focus();
           n.value = '52020'; n.dispatchEvent(new Event('input', { bubbles: true })); })()",
    );
    page.press("Escape");
    two_polls(&s);
    assert_eq!(value(&page, "port_base"), "52020");
    assert!(s.sent("PATCH", A).is_empty());

    page.fill("[data-key=\"port_base\"]", "52020");
    page.press("Enter");
    says(&page, "port_base", "taken by stream-b");
    page.eval("document.activeElement.blur()");
    two_polls(&s);
    assert_eq!(value(&page, "port_base"), "52020");
    says(&page, "port_base", "taken by stream-b");
    // Leaving the field after Enter sends nothing again.
    assert_eq!(s.sent("PATCH", A), [json!({"port_base": 52020})]);

    takes(&s, json!({"port_base": 52060}));
    page.fill("[data-key=\"port_base\"]", "52060");
    saved(&page, &s, "port_base", json!({"port_base": 52060}));
    // Enter once more sends nothing and takes nothing back.
    page.press("Enter");
    two_polls(&s);
    says(&page, "port_base", "Saved.");
    assert_eq!(s.sent("PATCH", A).len(), 2);
    assert_eq!(s.sent("PATCH", A)[1], json!({"port_base": 52060}));
}

#[test]
fn the_resolution_is_a_mode_a_question_or_a_size_of_its_own() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    takes(&s, json!({"resolution": "ask"}));
    let page = open(&browser, &s);
    assert_eq!(value(&page, "resolution"), "deck");
    select(&page, "resolution", "ask");
    saved(&page, &s, "resolution", json!({"resolution": "ask"}));
    says(&page, "dynamic_resolution", "chosen at each start");
    assert_eq!(
        page.eval("document.querySelector('[data-key=\"dynamic_resolution\"]').disabled"),
        true
    );

    // A size of its own opens its field and sends nothing before it is typed.
    select(&page, "resolution", "custom");
    page.wait_until("document.activeElement.dataset.key === 'resolution_text'");
    assert_eq!(s.sent("PATCH", A).len(), 1);
    takes(&s, json!({"resolution": "1600x900@60"}));
    page.fill("[data-key=\"resolution_text\"]", "1600x900@60");
    page.press("Enter");
    says(&page, "resolution", "Saved.");
    assert_eq!(
        s.sent("PATCH", A),
        [
            json!({"resolution": "ask"}),
            json!({"resolution": "1600x900@60"})
        ]
    );
    assert_eq!(value(&page, "resolution"), "custom");
}

#[test]
fn the_keyboard_is_the_one_of_the_pc_or_another() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    takes(&s, json!({"keyboard_layout": "", "keyboard_variant": ""}));
    let page = open(&browser, &s);
    assert_eq!(value(&page, "keyboard"), "own");
    select(&page, "keyboard", "host");
    saved(&page, &s, "keyboard", json!({"keyboard_layout": ""}));
    assert!(!shown(&page, "[data-key=\"keyboard_layout\"]"));
    assert_eq!(s.sent("PATCH", A), [json!({"keyboard_layout": ""})]);

    select(&page, "keyboard", "own");
    page.wait_until("document.activeElement.dataset.key === 'keyboard_layout'");
    takes(&s, json!({"keyboard_layout": "de", "keyboard_variant": ""}));
    page.fill("[data-key=\"keyboard_layout\"]", "de");
    page.press("Enter");
    says(&page, "keyboard", "Saved.");
    assert_eq!(s.sent("PATCH", A)[1], json!({"keyboard_layout": "de"}));
}

fn library() -> Value {
    json!({"apps": [
        {"appid": 1_000_010, "name": "Amber Coast"},
        {"appid": 1_000_020, "name": "Castle of Paper"},
        {"appid": 1_000_030, "name": "Hollow Peaks"},
    ]})
}

#[test]
fn the_games_that_show_are_picked_and_never_none() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04");
    let s = site();
    s.answer("GET", "/api/v1/steam/library", 200, library());
    takes(&s, json!({"apps": [1_000_020]}));
    let page = open(&browser, &s);
    says(&page, "games", "2 of 3");
    page.click_on("[data-key=\"games\"]");
    page.click_on(".m-dialog input[value=\"1000010\"]");
    page.click_on(".m-dialog input[value=\"1000020\"]");
    page.click_on(".m-dialog button[type=submit]");
    page.wait_until("document.querySelector('.m-dialog .error').textContent");
    assert!(s.sent("PATCH", A).is_empty());
    page.click_on(".m-dialog input[value=\"1000020\"]");
    page.click_on(".m-dialog button[type=submit]");
    says(&page, "games", "1 of 3");
    assert_eq!(s.sent("PATCH", A), [json!({"apps": [1_000_020]})]);
}

#[test]
fn a_steam_game_or_an_own_one_starts_with_the_session() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-06");
    let s = site();
    s.answer("GET", "/api/v1/steam/library", 200, library());
    let mut games = fixture(THREE, "games");
    games["games"][0]["appears_in"] =
        json!([{"sandbox": "stream-a", "status": "ready", "left_out": "", "autostart": false}]);
    let id = games["games"][0]["id"].as_str().expect("id").to_owned();
    assert!(GAME.ends_with(&id), "{id}");
    s.answer("GET", "/api/v1/games", 200, games.clone());
    takes(&s, json!({"autostart_app": 1_000_010}));
    let page = open(&browser, &s);
    page.wait_for("[data-key=\"autostart\"] option[value=\"app:1000010\"]");
    select(&page, "autostart", "app:1000010");
    saved(&page, &s, "autostart", json!({"autostart_app": 1_000_010}));

    let moved = json!({"game": games["games"][0], "autostart_from": ""});
    s.answer("PATCH", GAME, 200, moved);
    select(&page, "autostart", &format!("game:{id}"));
    until(|| !s.sent("PATCH", GAME).is_empty());
    saved(&page, &s, "autostart", json!({"autostart_game": id}));
    select(&page, "autostart", "");
    until(|| s.sent("PATCH", GAME).len() == 2);
    let sent = s.sent("PATCH", GAME);
    let starts: Vec<&Value> = sent.iter().map(|body| &body["autostart"]).collect();
    assert_eq!(starts, [true, false], "{sent:?}");
    assert_eq!(s.sent("PATCH", A), [json!({"autostart_app": 1_000_010})]);
}

#[test]
fn a_running_session_locks_what_the_host_locks_and_takes_the_rest() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04", "R-UI-06");
    let s = site();
    s.answer(
        "PATCH",
        "/api/v1/sandboxes/stream-b",
        200,
        boxes(&[json!({}), json!({"port_base": 52080})])["sandboxes"][1].clone(),
    );
    let page = open(&browser, &s);
    assert!(!page.text(".m-cards").contains("● running"));
    pick(&page, "stream-b");
    assert!(shown(&page, ".m-set-next"));
    assert!(
        page.text(".m-set-next")
            .contains("Changes count from the next start.")
    );
    advanced(&page);
    assert_eq!(
        page.eval("document.querySelector('[data-key=\"steam\"]').disabled"),
        true
    );
    says(&page, "steam", "Locked while running.");
    page.fill("[data-key=\"port_base\"]", "52080");
    page.press("Enter");
    says(&page, "port_base", "Saved.");
}

/// Another sandbox is chosen before the host refused: the reason is said
/// with the name, not in the row of the one that is shown now.
#[test]
fn a_refusal_after_another_was_chosen_names_its_sandbox() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-04");
    let s = site();
    refuses(&s, "port_base", "taken");
    let page = open(&browser, &s);
    advanced(&page);
    page.fill("[data-key=\"port_base\"]", "52020");
    pick(&page, "stream-c");
    page.wait_until("document.querySelector('.m-sb-said').textContent.startsWith('stream-a: ')");
    assert_eq!(value(&page, "port_base"), "52040");
}

/// Keeps a picture of every state in `$PODSTAGE_UI_SHOTS` when it is set.
#[test]
fn the_page_fits_a_phone_in_every_state() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let mut one = boxes(&[json!({"apps": [], "keyboard_layout": ""})]);
    one["sandboxes"].as_array_mut().expect("list").truncate(1);
    let names = ["Living room", "Desk", "Kids"];
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the time")
        .as_secs();
    let mut three = boxes(&[
        json!({"name": names[0], "apps": [1_000_010], "dynamic_resolution": true}),
        json!({"name": names[1]}),
        json!({"name": names[2], "login": "none"}),
    ]);
    three["sandboxes"][1]["running"] = json!(true);
    let named = |mut state: Value| {
        for (sb, name) in state["sandboxes"]
            .as_array_mut()
            .expect("list")
            .iter_mut()
            .zip(names)
        {
            sb["name"] = json!(name);
        }
        if let Some(session) = state["sessions"].get_mut(0) {
            session["sandbox"] = json!(names[1]);
            session["since"] = json!(now - 2640);
            session["stream"] = json!({"state": "streaming", "device": "tablet",
                "since": now - 600, "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": "hevc"});
        }
        state
    };
    for lang in ["en", "de"] {
        for (name, chosen) in [
            ("one", ""),
            ("three", names[0]),
            ("running", names[1]),
            ("sign-in", names[2]),
            ("advanced", names[0]),
            ("new", names[0]),
        ] {
            let s = site();
            if lang == "de" {
                german(&s);
            }
            let (list, state) = if name == "one" {
                (&one, idle_state())
            } else {
                (&three, named(state()))
            };
            script(&s, FRAME);
            s.answer("GET", "/api/v1/sandboxes", 200, list.clone());
            s.answer("GET", "/api/v1/state", 200, state);
            s.answer("GET", "/api/v1/steam/library", 200, library());
            s.answer(
                "GET",
                "/api/v1/sandboxes/Living%20room/sizes",
                200,
                json!({"sandbox": names[0], "home": 51_500_000_000_i64, "overlay": 3_300_000_000_i64,
                    "measured": 1_800_000_000}),
            );
            let page = open(&browser, &s);
            if !chosen.is_empty() {
                pick(&page, chosen);
            }
            page.wait_for("[data-key=\"autostart\"] optgroup");
            if name != "one" {
                page.wait_for(".m-sb-item canvas:not([hidden])");
            }
            if name == "advanced" {
                advanced(&page);
            }
            if name == "new" {
                page.click("sandboxes.add");
            }
            for (width, height) in [(1280, 800), (390, 844)] {
                page.resize(width, height);
                if name == "advanced" {
                    page.eval("scrollTo(0, document.documentElement.scrollHeight)");
                }
                let wide = page.eval("document.documentElement.scrollWidth - window.innerWidth");
                assert!(
                    wide.as_i64().is_some_and(|w| w <= 0),
                    "{name} {width}: {wide}"
                );
                if let Some(dir) = std::env::var_os("PODSTAGE_UI_SHOTS") {
                    let dir = std::path::PathBuf::from(dir);
                    std::fs::create_dir_all(&dir).expect("the folder");
                    page.screenshot(&dir.join(format!("sandboxes-{name}-{lang}-{width}.png")));
                }
            }
            let mut errors = page.console_errors();
            errors.retain(|e| !e.contains("Failed to load resource"));
            assert!(errors.is_empty(), "{errors:?}");
        }
    }
}

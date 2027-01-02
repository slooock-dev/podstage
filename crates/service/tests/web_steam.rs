//! The tab of Steam's games on the Games page over canned answers
//! (`web_support`): what the account owns, the orders, one game's dialog.

use podstage_testkit::browser::{self, Page};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::{Site, fixture};

pub(crate) const GAMES: &str = "/api/v1/steam/games";
pub(crate) const ORDERS: &str = "/api/v1/steam/orders";
const LIBRARY: &str = "/api/v1/steam/library";
const BOX_A: &str = "/api/v1/sandboxes/stream-a";
const BOX_B: &str = "/api/v1/sandboxes/stream-b";
pub(crate) const GB: u64 = 1 << 30;

pub(crate) fn owned(appid: u32, name: &str, size: Option<u64>) -> Value {
    let mut game = json!({"appid": appid, "name": name, "linux": false, "installed": false,
        "place": null, "removable": false, "art": false, "prefix": false, "sandboxes": []});
    if let Some(size) = size {
        game["size_bytes"] = json!(size);
        game["size_estimated"] = json!(true);
    }
    game
}

pub(crate) fn installed(appid: u32, name: &str, update: &str, sandboxes: &[&str]) -> Value {
    let mut game = owned(appid, name, Some(6 * GB));
    game["installed"] = json!(true);
    game["removable"] = json!(true);
    game["place"] = json!("shared");
    game["update"] = json!(update);
    game["sandboxes"] = json!(sandboxes);
    game
}

/// What the account of stream-a owns; stream-b is signed in too.
pub(crate) fn games() -> Value {
    let mut with_saves = installed(
        1_000_010,
        "Amber Coast",
        "waiting",
        &["stream-a", "stream-b"],
    );
    with_saves["prefix"] = json!(true);
    let mut desktop = installed(
        1_000_020,
        "Blue Racer",
        "current",
        &["stream-a", "stream-c"],
    );
    desktop["place"] = json!("desktop");
    desktop["removable"] = json!(false);
    json!({
        "sandbox": "stream-a", "sandboxes": ["stream-a", "stream-b"], "place": "shared",
        "free_bytes": 412 * GB, "spare_bytes": 20 * GB, "unnamed": 2,
        "games": [
            with_saves, desktop,
            owned(1_000_030, "Castle of Paper", Some(42 * GB)),
            owned(1_000_040, "Echoes of the Long Winter: Complete Anniversary Edition", None),
        ],
    })
}

pub(crate) fn order(appid: u32, name: &str, action: &str, state: &str) -> Value {
    json!({"appid": appid, "name": name, "action": action, "sandbox": "stream-a", "state": state})
}

pub(crate) fn work(waits: Value, orders: Value) -> Value {
    json!({"run": "off", "sandbox": null, "waits": waits, "orders": orders})
}

/// The state with both accounts signed in and `work`.
pub(crate) fn signed_in(work: &Value) -> Value {
    let mut state = state();
    for i in 0..2 {
        state["sandboxes"][i]["steam_login"] = json!(true);
    }
    state["steam"] = work.clone();
    state
}

fn boxes() -> Value {
    let mut all = fixture(THREE, "sandboxes");
    all["sandboxes"][0]["apps"] = json!([]);
    all["sandboxes"][1]["apps"] = json!([1_000_010]);
    all["sandboxes"][2]["apps"] = json!([1_000_020]);
    all
}

pub(crate) fn steam_site(work: &Value) -> Site {
    let s = site();
    s.answer("GET", "/api/v1/state", 200, signed_in(work));
    s.answer("GET", "/api/v1/sandboxes", 200, boxes());
    for query in ["", "?sandbox=stream-a", "?sandbox=stream-b"] {
        s.answer("GET", &format!("{GAMES}{query}"), 200, games());
    }
    let apps = json!({"apps": [{"appid": 1_000_010, "name": "Amber Coast"},
        {"appid": 1_000_020, "name": "Blue Racer"}]});
    s.answer("GET", LIBRARY, 200, apps);
    s
}

pub(crate) fn open<'a>(browser: &'a browser::Browser, s: &Site) -> Page<'a> {
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.wait_for("[data-action=\"games.steam_open\"]");
    page
}

/// The tab, whatever it lists.
pub(crate) fn open_tab<'a>(browser: &'a browser::Browser, s: &Site) -> Page<'a> {
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.wait_for("[data-action=\"games.steam_install_open\"]");
    page.wait_until(
        "document.querySelector('[data-action=\"games.steam_install_open\"]').checkVisibility()",
    );
    page
}

/// An account with two installed games and `n` others.
pub(crate) fn long_account(n: u32) -> Value {
    let mut all = games();
    let names = ["Amber Coast", "Blue Racer", "Castle of Paper"];
    let other = |i: u32| {
        let name = format!("{} {i:03}", names[i as usize % names.len()]);
        owned(
            2_000_000 + i,
            &name,
            (i % 7 > 0).then(|| u64::from(i % 90 + 1) * GB),
        )
    };
    let games = all["games"].as_array_mut().expect("games");
    games.truncate(2);
    games.extend((0..n).map(other));
    all
}

/// Keeps a picture in `$PODSTAGE_UI_SHOTS` when it is set.
pub(crate) fn shot(page: &Page<'_>, name: &str) {
    if let Some(dir) = std::env::var_os("PODSTAGE_UI_SHOTS") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("the folder");
        page.screenshot(&dir.join(format!("{name}.png")));
    }
}

/// The texts of every `selector`, joined with ";".
pub(crate) fn texts(page: &Page<'_>, selector: &str) -> String {
    let all = format!(
        "[...document.querySelectorAll('{selector}')].filter((n) => n.checkVisibility())\
         .map((n) => n.textContent).join(';')"
    );
    page.eval(&all).as_str().expect("text").to_owned()
}

pub(crate) fn visible(page: &Page<'_>, selector: &str) -> bool {
    let shown = format!("Boolean(document.querySelector('{selector}')?.checkVisibility())");
    page.eval(&shown) == true
}

fn open_game(page: &Page<'_>, appid: u32) {
    page.click_on(&format!("[data-key=\"app:{appid}\"]"));
    page.wait_for("[data-action=\"games.steam_start\"]");
}

/// Presses the answer `key` of a question, which takes no press in its first
/// moments.
fn press_answer(page: &Page<'_>, key: &str) {
    let answer = format!("[data-key=\"{key}\"]");
    page.wait_for(&answer);
    std::thread::sleep(std::time::Duration::from_millis(700));
    page.click_on(&answer);
}

pub(crate) fn wait_sent(
    page: &Page<'_>,
    s: &Site,
    method: &str,
    path: &str,
    count: usize,
) -> Vec<Value> {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while s.sent(method, path).len() < count && std::time::Instant::now() < end {
        page.eval("0");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let sent = s.sent(method, path);
    assert_eq!(sent.len(), count, "{method} {path}: {sent:?}");
    sent
}

/// Without a sandbox that has Steam there are no tabs, and nothing of Steam
/// is asked for.
#[test]
fn the_tabs_are_there_with_a_sandbox_that_has_steam() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-09", "F-STM-01");
    let s = site();
    let mut without = fixture(THREE, "sandboxes");
    for sandbox in without["sandboxes"].as_array_mut().expect("list") {
        sandbox["steam"] = json!(false);
    }
    s.answer("GET", "/api/v1/sandboxes", 200, without);
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.wait_for("[data-key=\"example-game\"]");
    assert!(!visible(&page, "[data-action=\"games.steam_tab\"]"));
    assert!(visible(&page, "[data-key=\"example-game\"]"));
    assert_eq!(texts(&page, "h1"), "Non-Steam games");

    // With one and nobody signed in the other games show, and Steam's tab
    // says what is missing.
    let s = site();
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.wait_until("document.querySelector('[data-key=\"tab-steam\"]').checkVisibility()");
    assert!(visible(&page, "[data-key=\"example-game\"]"));
    page.click_on("[data-key=\"tab-steam\"]");
    assert!(!visible(&page, "[data-key=\"example-game\"]"));
    assert!(texts(&page, ".m-steam .m-banner").contains("No sandbox is signed in to Steam."));
    let asked = s
        .requests()
        .into_iter()
        .filter(|r| r.1.starts_with("/api/v1/steam/"));
    assert_eq!(asked.count(), 0);
    page.click("games.steam_sign_in");
    page.wait_for("[data-page=\"sandboxes\"][aria-current=\"page\"]");
}

/// A cover is the picture the account's Steam keeps; a game without one
/// shows its name.
#[test]
fn a_game_shows_the_picture_steam_keeps_of_it() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01", "F-WEB-09");
    let s = steam_site(&work(json!(null), json!([])));
    let mut answer = games();
    answer["games"][0]["art"] = json!(true);
    s.answer("GET", GAMES, 200, answer);
    let page = open(&browser, &s);
    let cover = |appid: u32| format!("[data-key=\"app:{appid}\"] .m-cover");
    let src = format!(
        "document.querySelector('{} img').getAttribute('src')",
        cover(1_000_010)
    );
    let want = "/api/v1/steam/art/1000010?sandbox=stream-a";
    assert_eq!(page.eval(&src), want);
    assert_eq!(texts(&page, &cover(1_000_010)), "");
    assert_eq!(texts(&page, &cover(1_000_020)), "Blue Racer");
}

#[test]
fn the_tab_lists_what_the_account_owns_and_orders_it() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01", "F-WEB-09");
    let nothing = work(json!(null), json!([]));
    let s = steam_site(&nothing);
    let page = open(&browser, &s);
    assert!(!visible(&page, "[data-key=\"example-game\"]"));
    let tiles = texts(&page, ".m-steam .m-tile");
    let want = "Amber CoastAmber Coast6.0 GBUpdate waitingstream-astream-b;\
                Blue RacerBlue Racer6.0 GBstream-astream-c";
    assert_eq!(tiles, want);
    assert!(page.text(".m-steam").contains("Update all (1)"));
    page.fill("[data-action=\"games.steam_filter\"]", "blue");
    page.wait_until("document.querySelectorAll('.m-steam .m-tile').length === 1");
    page.fill("[data-action=\"games.steam_filter\"]", "castle");
    page.wait_until("!document.querySelector('.m-steam .m-tile')");
    assert!(page.text(".m-steam").contains("No game has this name."));
    page.fill("[data-action=\"games.steam_filter\"]", "");

    let waits = work(
        json!("session"),
        json!([order(1_000_030, "Castle of Paper", "install", "waiting")]),
    );
    s.answer("POST", ORDERS, 200, waits.clone());
    s.answer("GET", "/api/v1/state", 200, signed_in(&waits));
    page.click("games.steam_install_open");
    page.click_on("[data-app=\"1000030\"] button");
    let sent = wait_sent(&page, &s, "POST", ORDERS, 1);
    assert_eq!(
        sent,
        [json!({"action": "install", "appid": 1_000_030, "sandbox": "stream-a"})]
    );
    page.click_on("[data-key=\"install-close\"]");
    page.wait_for(".m-order");
    let strip = texts(&page, ".m-steam section.card");
    let want = "WaitingWaits until nobody plays.Castle of Paperwill be installedCancel";
    assert_eq!(strip, want);

    s.answer("DELETE", &format!("{ORDERS}/1000030"), 200, nothing.clone());
    s.answer("GET", "/api/v1/state", 200, signed_in(&nothing));
    page.click("games.steam_cancel");
    wait_sent(&page, &s, "DELETE", &format!("{ORDERS}/1000030"), 1);
    page.wait_until("!document.querySelector('.m-order')");

    page.click("games.steam_update_all");
    let sent = wait_sent(&page, &s, "POST", ORDERS, 2);
    assert_eq!(sent[1], json!({"action": "update", "sandbox": "stream-a"}));
}

/// The dialog has the games of the account that was chosen.
#[test]
fn another_account_is_chosen_and_installs_its_games() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let s = steam_site(&work(json!(null), json!([])));
    let mut other = games();
    other["sandbox"] = json!("stream-b");
    other["games"] = json!([owned(1_000_050, "Deep Signal", Some(3 * GB))]);
    s.answer("GET", &format!("{GAMES}?sandbox=stream-b"), 200, other);
    let page = open(&browser, &s);
    page.eval(
        "(() => { const s = document.querySelector('[data-action=\"games.steam_account\"]');\
         s.value = 'stream-b'; s.dispatchEvent(new Event('change')); })()",
    );
    page.wait_until("!document.querySelector('.m-steam .m-tile')");
    page.click("games.steam_install_open");
    page.click_on("[data-app=\"1000050\"] button");
    let sent = wait_sent(&page, &s, "POST", ORDERS, 1);
    assert_eq!(sent[0]["sandbox"], "stream-b");
}

#[test]
fn a_failed_order_says_why_and_is_sent_again() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let mut failed = order(1_000_010, "Amber Coast", "remove", "failed");
    failed["prefix"] = json!(true);
    let s = steam_site(&work(json!(null), json!([failed])));
    s.answer("POST", ORDERS, 200, work(json!("soon"), json!([])));
    let page = open(&browser, &s);
    let strip = texts(&page, ".m-steam section.card");
    assert_eq!(
        strip,
        "Not doneAmber CoastSteam did not manage it.Try againRemove from the list"
    );
    page.click("games.steam_again");
    let sent = wait_sent(&page, &s, "POST", ORDERS, 1);
    let want =
        json!({"action": "remove", "appid": 1_000_010, "sandbox": "stream-a", "prefix": true});
    assert_eq!(sent, [want]);
}

#[test]
fn the_dialog_of_a_game_changes_the_sandboxes_at_once() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01", "F-STM-02");
    let s = steam_site(&work(json!(null), json!([])));
    let all = boxes();
    let (mut a, b) = (all["sandboxes"][0].clone(), all["sandboxes"][1].clone());
    a["apps"] = json!([1_000_020]);
    s.answer("PATCH", BOX_A, 200, a.clone());
    let page = open(&browser, &s);
    open_game(&page, 1_000_010);
    let dialog = page.text(".m-dialog");
    let line = "Once a game is taken out of a sandbox that shows all of them, games installed later are added there by hand.";
    for said in [
        "6.0 GB | Update waiting",
        "In these sandboxes",
        line,
        "Update",
        "Remove",
    ] {
        assert!(dialog.contains(said), "{said}: {dialog}");
    }
    // Out of the sandbox that shows every game: it gets the others' list.
    page.click_on("[data-key=\"shown:stream-a\"]");
    let sent = wait_sent(&page, &s, "PATCH", BOX_A, 1);
    assert_eq!(sent, [json!({"apps": [1_000_020]})]);
    page.wait_until("document.querySelector('[data-key=\"start:stream-a\"]').disabled");
    // The last one of a list stays.
    page.click_on("[data-key=\"shown:stream-b\"]");
    page.wait_until(
        "document.querySelector('.m-dialog .error').textContent\
         === 'The last game of a sandbox cannot be taken out of it.'",
    );
    assert!(s.sent("PATCH", BOX_B).is_empty());
    assert_eq!(
        page.eval("document.querySelector('[data-key=\"shown:stream-b\"]').checked"),
        true
    );

    let mut starts = b.clone();
    starts["autostart_app"] = json!(1_000_010);
    s.answer("PATCH", BOX_B, 200, starts);
    page.click_on("[data-key=\"start:stream-b\"]");
    let sent = wait_sent(&page, &s, "PATCH", BOX_B, 1);
    assert_eq!(sent, [json!({"autostart_app": 1_000_010})]);
    page.wait_until("document.querySelector('[data-key=\"start:stream-b\"]').checked");
    s.answer("PATCH", BOX_B, 200, b);
    page.click_on("[data-key=\"start:stream-b\"]");
    let sent = wait_sent(&page, &s, "PATCH", BOX_B, 2);
    assert_eq!(sent[1], json!({"autostart_app": null}));
}

/// Only one game starts with a sandbox: a No leaves the box as it was.
#[test]
fn another_game_that_starts_with_the_sandbox_is_asked_about() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-02");
    let s = steam_site(&work(json!(null), json!([])));
    let mut all = boxes();
    all["sandboxes"][0]["autostart_app"] = json!(1_000_020);
    s.answer("GET", "/api/v1/sandboxes", 200, all.clone());
    let mut now = all["sandboxes"][0].clone();
    now["autostart_app"] = json!(1_000_010);
    s.answer("PATCH", BOX_A, 200, now);
    let page = open(&browser, &s);
    open_game(&page, 1_000_010);
    for yes in [false, true] {
        page.click_on("[data-key=\"start:stream-a\"]");
        page.wait_for("[data-key=\"start-yes\"]");
        let asked = texts(&page, ".m-dialog:last-of-type p");
        assert!(
            asked.contains("stream-a starts with Blue Racer now."),
            "{asked}"
        );
        if yes {
            press_answer(&page, "start-yes");
            wait_sent(&page, &s, "PATCH", BOX_A, 1);
        } else {
            page.press("Escape");
            page.wait_until("!document.querySelector('[data-key=\"start-yes\"]')");
            assert!(s.sent("PATCH", BOX_A).is_empty());
            let on = "document.querySelector('[data-key=\"start:stream-a\"]').checked";
            assert_eq!(page.eval(on), false);
        }
    }
    page.wait_until("document.querySelector('[data-key=\"start:stream-a\"]').checked");
}

#[test]
fn a_remove_asks_and_takes_the_saves_only_when_ticked() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    for ticked in [false, true] {
        let s = steam_site(&work(json!(null), json!([])));
        let order = order(1_000_010, "Amber Coast", "remove", "waiting");
        s.answer("POST", ORDERS, 200, work(json!("soon"), json!([order])));
        let page = open(&browser, &s);
        open_game(&page, 1_000_010);
        page.click_on("[data-key=\"remove\"]");
        page.wait_for("[data-key=\"remove-saves\"]");
        let asked = texts(&page, ".m-dialog:last-of-type p");
        assert!(asked.contains("6.0 GB get free."), "{asked}");
        assert!(s.sent("POST", ORDERS).is_empty());
        if ticked {
            page.click_on("[data-key=\"remove-saves\"]");
        }
        press_answer(&page, "remove-yes");
        let sent = wait_sent(&page, &s, "POST", ORDERS, 1);
        let want = json!({"action": "remove", "appid": 1_000_010, "sandbox": "stream-a",
            "prefix": ticked});
        assert_eq!(sent, [want]);
        page.wait_until("!document.querySelector('.m-dialog')");
    }
    // One of the desktop's Steam is that Steam's.
    let s = steam_site(&work(json!(null), json!([])));
    let page = open(&browser, &s);
    open_game(&page, 1_000_020);
    assert!(!visible(&page, "[data-key=\"remove\"]"));
    assert!(!visible(&page, "[data-key=\"update\"]"));
    assert!(
        page.text(".m-dialog")
            .contains("in the desktop's Steam library")
    );
}

/// A game of the desktop's Steam the sandbox may update, and never remove.
#[test]
fn an_update_of_the_desktops_game_is_ordered_where_the_host_takes_it() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    for updatable in [false, true] {
        let s = steam_site(&work(json!(null), json!([])));
        let mut all = games();
        all["games"][1]["update"] = json!("waiting");
        if updatable {
            all["games"][1]["updatable"] = json!(true);
        }
        for query in ["", "?sandbox=stream-a"] {
            s.answer("GET", &format!("{GAMES}{query}"), 200, all.clone());
        }
        let order = order(1_000_020, "Blue Racer", "update", "waiting");
        s.answer("POST", ORDERS, 200, work(json!("soon"), json!([order])));
        let page = open(&browser, &s);
        let count = if updatable { 2 } else { 1 };
        let tab = page.text(".m-steam");
        assert!(tab.contains(&format!("Update all ({count})")), "{tab}");
        open_game(&page, 1_000_020);
        assert!(!visible(&page, "[data-key=\"remove\"]"));
        assert_eq!(visible(&page, "[data-key=\"update\"]"), updatable);
        if updatable {
            page.click_on("[data-key=\"update\"]");
            let sent = wait_sent(&page, &s, "POST", ORDERS, 1);
            let want = json!({"action": "update", "appid": 1_000_020, "sandbox": "stream-a"});
            assert_eq!(sent, [want]);
        }
    }
}

/// Keeps a picture of every state in `$PODSTAGE_UI_SHOTS` when it is set.
#[test]
fn the_steam_tab_fits_a_phone_in_every_state() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let mut loads = order(1_000_060, "Hollow Peaks", "install", "running");
    (loads["done_bytes"], loads["total_bytes"]) = (json!(18 * GB), json!(42 * GB));
    let mut failed = order(1_000_070, "Iron Orchard", "update", "failed");
    failed["why"] = json!("Steam did not manage it.");
    let running = work(
        json!(null),
        json!([
            loads,
            order(1_000_010, "Amber Coast", "update", "waiting"),
            failed
        ]),
    );
    let waiting = work(
        json!("session"),
        json!([order(1_000_060, "Hollow Peaks", "install", "waiting")]),
    );
    let nothing = work(json!(null), json!([]));
    let states = [
        ("signed-out", &nothing),
        ("list", &nothing),
        ("running", &running),
        ("waiting", &waiting),
        ("game", &nothing),
        ("remove", &nothing),
    ];
    for lang in ["en", "de"] {
        for (name, work) in states {
            let s = steam_site(work);
            if lang == "de" {
                german(&s);
            }
            if name == "signed-out" {
                s.answer("GET", "/api/v1/state", 200, state());
            }
            let page = browser.page();
            page.goto(&s.url("/#games"));
            page.wait_until(
                "document.querySelector('[data-key=\"tab-steam\"]')?.checkVisibility()",
            );
            if name == "signed-out" {
                page.click_on("[data-key=\"tab-steam\"]");
            } else {
                page.wait_for("[data-action=\"games.steam_open\"]");
            }
            if ["game", "remove"].contains(&name) {
                open_game(&page, 1_000_010);
            }
            if name == "remove" {
                page.click_on("[data-key=\"remove\"]");
                page.wait_for("[data-key=\"remove-saves\"]");
            }
            for (width, height) in [(1280, 800), (390, 844)] {
                page.resize(width, height);
                let wide = page.eval("document.documentElement.scrollWidth - window.innerWidth");
                assert!(
                    wide.as_i64().is_some_and(|w| w <= 0),
                    "{name} {width}: {wide}"
                );
                shot(&page, &format!("steam-{name}-{lang}-{width}"));
            }
            // The list of the other games has no answers for its pictures.
            let mut errors = page.console_errors();
            errors.retain(|e| !e.contains("Failed to load resource"));
            assert!(errors.is_empty(), "{errors:?}");
        }
    }
}

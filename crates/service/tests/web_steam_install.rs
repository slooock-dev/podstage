//! The dialog that installs a Steam game, on the Games page over canned
//! answers (`web_support`).

use podstage_testkit::browser::{self, Page};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_steam::*;
use crate::web_support::Site;

const ROWS: &str = ".m-install-rows > :not([hidden])";

/// The dialog, opened on the page of `s`.
fn dialog<'a>(browser: &'a browser::Browser, s: &Site) -> Page<'a> {
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.click("games.steam_install_open");
    page.wait_for(".m-install-rows");
    page
}

fn row(appid: u32) -> String {
    format!(".m-install-rows [data-app=\"{appid}\"]")
}

fn focused(page: &Page<'_>) -> Value {
    page.eval("document.activeElement.dataset.key ?? null")
}

/// The state and every list answer as of now.
fn now(s: &Site, work: &Value, games: &Value) {
    s.answer("GET", "/api/v1/state", 200, signed_in(work));
    for query in ["", "?sandbox=stream-a"] {
        s.answer("GET", &format!("{GAMES}{query}"), 200, games.clone());
    }
}

#[test]
fn what_is_not_installed_is_in_a_dialog_of_its_own() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01", "F-WEB-09");
    let s = steam_site(&work(json!(null), json!([])));
    let page = open(&browser, &s);
    let tab = page.text(".m-steam");
    for gone in ["Castle of Paper", "free", "has not named", "Not installed"] {
        assert!(!tab.contains(gone), "{gone}: {tab}");
    }
    page.click("games.steam_install_open");
    page.wait_for(".m-install-rows");
    assert_eq!(focused(&page), "install-filter", "typing starts at once");
    let want = "Castle of Paper42.0 GBInstall;\
                Echoes of the Long Winter: Complete Anniversary Editionsize unknownInstall";
    assert_eq!(texts(&page, ROWS), want);
    let said = page.text(".m-dialog");
    for line in ["412.0 GB free", "Steam has not named 2 games yet."] {
        assert!(said.contains(line), "{line}: {said}");
    }
    page.fill("[data-action=\"games.steam_install_filter\"]", "LONG w");
    page.wait_until(&format!("document.querySelectorAll('{ROWS}').length === 1"));
    page.fill("[data-action=\"games.steam_install_filter\"]", "zebra");
    page.wait_until(&format!("!document.querySelector('{ROWS}')"));
    assert!(page.text(".m-dialog").contains("No game has this name."));
    page.click_on("[data-key=\"install-close\"]");
    page.wait_until("!document.querySelector('.m-dialog')");
    assert_eq!(focused(&page), "install-open", "back at the button");
}

/// Several games one after another: the row says what became of its order,
/// and nobody loses the place in the list.
#[test]
fn the_dialog_stays_and_a_row_says_what_its_order_does() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let s = steam_site(&work(json!(null), json!([])));
    let page = dialog(&browser, &s);
    let castle = (1_000_030, "Castle of Paper");
    let echoes = 1_000_040;
    let waits = work(
        json!("session"),
        json!([order(castle.0, castle.1, "install", "waiting")]),
    );
    s.answer("POST", ORDERS, 200, waits.clone());
    s.answer("GET", "/api/v1/state", 200, signed_in(&waits));
    let below = format!(
        "document.querySelector('{}').getBoundingClientRect().top",
        row(echoes)
    );
    let before = page.eval(&below);
    page.click_on(&format!("{} button", row(castle.0)));
    let sent = wait_sent(&page, &s, "POST", ORDERS, 1);
    let want = json!({"action": "install", "appid": castle.0, "sandbox": "stream-a"});
    assert_eq!(sent, [want]);
    page.wait_until(&format!(
        "!document.querySelector('{} button')",
        row(castle.0)
    ));
    assert_eq!(page.text(&row(castle.0)), "Castle of Paper42.0 GBwaits");
    assert_eq!(page.eval(&below), before, "no row moves under the pointer");
    // The focus stays with the game, where a second press orders nothing.
    assert_eq!(focused(&page), format!("install:{}", castle.0));
    page.press("Enter");
    page.press("ArrowDown");
    assert_eq!(focused(&page), format!("install:{echoes}"));
    page.press("ArrowUp");

    let mut loads = order(castle.0, castle.1, "install", "running");
    (loads["done_bytes"], loads["total_bytes"]) = (json!(21 * GB), json!(42 * GB));
    now(&s, &work(json!(null), json!([loads])), &games());
    page.wait_until(&format!(
        "document.querySelector('{} progress')?.value === 0.5",
        row(castle.0)
    ));
    assert!(page.text(&row(castle.0)).contains("is being installed"));
    assert!(page.text(&row(castle.0)).contains("50 %"));
    assert_eq!(focused(&page), format!("install:{}", castle.0));

    let mut failed = order(castle.0, castle.1, "install", "failed");
    failed["why"] = json!("There is not enough free space for this game.");
    now(&s, &work(json!(null), json!([failed])), &games());
    page.wait_until(&format!(
        "document.querySelector('{}').textContent.includes('There is not enough free space')",
        row(castle.0)
    ));
    assert_eq!(s.sent("POST", ORDERS).len(), 1);
    assert_eq!(focused(&page), format!("install:{}", castle.0));

    // Installed: it leaves the list, and the next game has the focus.
    let mut all = games();
    all["games"][2] = installed(castle.0, castle.1, "current", &["stream-a"]);
    now(&s, &work(json!(null), json!([])), &all);
    page.wait_until(&format!("!document.querySelector('{}')", row(castle.0)));
    assert_eq!(focused(&page), format!("install:{echoes}"));
    assert!(visible(&page, ".m-install-rows"), "the dialog is open");
}

/// A failed order is sent again from its row, as the strip on the page sends
/// it: to the sandbox it was for, whatever account shows. A refusal then
/// stands in the place of the old reason.
#[test]
fn a_failed_order_is_tried_again_at_its_row() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let castle = (1_000_030, "Castle of Paper");
    let of_b = |action: &str, state: &str| {
        let mut order = order(castle.0, castle.1, action, state);
        order["sandbox"] = json!("stream-b");
        order
    };
    let why = "There is not enough free space for this game.";
    for (action, prefix) in [("install", false), ("remove", true)] {
        let mut failed = of_b(action, "failed");
        failed["why"] = json!(why);
        if prefix {
            failed["prefix"] = json!(true);
        }
        let s = steam_site(&work(json!(null), json!([])));
        now(&s, &work(json!(null), json!([failed])), &games());
        let page = dialog(&browser, &s);
        let button = format!("{} button", row(castle.0));
        assert!(page.text(&row(castle.0)).contains(why));
        assert_eq!(page.text(&button), "Try again");

        let error = json!({"error": {"code": "desktop_steam", "detail": "x"}});
        s.answer("POST", ORDERS, 409, error);
        page.click_on(&button);
        let said = format!("document.querySelector('{}').textContent", row(castle.0));
        page.wait_until(&format!("{said}.includes('Close it there and try again.')"));
        assert!(!page.text(&row(castle.0)).contains(why));
        assert_eq!(focused(&page), format!("install:{}", castle.0));

        let waits = work(json!("soon"), json!([of_b(action, "waiting")]));
        s.answer("GET", "/api/v1/state", 200, signed_in(&waits));
        s.answer("POST", ORDERS, 200, waits);
        page.press("Enter");
        let want = json!({"action": action, "appid": castle.0, "sandbox": "stream-b",
            "prefix": prefix});
        let sent = wait_sent(&page, &s, "POST", ORDERS, 2);
        assert_eq!(sent, [want.clone(), want]);
        page.wait_until(&format!("!document.querySelector('{button}')"));
        assert_eq!(page.text(&row(castle.0)), "Castle of Paper42.0 GBwaits");
        assert_eq!(focused(&page), format!("install:{}", castle.0));
    }
}

/// What the host did not take stands at the game, which can be ordered
/// again.
#[test]
fn a_refused_install_says_why_at_its_row() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let s = steam_site(&work(json!(null), json!([])));
    let page = dialog(&browser, &s);
    let space = json!({"need_bytes": 23 * GB, "free_bytes": 10 * GB});
    for (code, extra, want) in [
        (
            "no_space",
            space,
            "Not enough space: 23.0 GB are needed, 10.0 GB are free.",
        ),
        (
            "desktop_steam",
            json!({}),
            "Steam is open on the host's desktop. Close it there and try again.",
        ),
    ] {
        let mut error = json!({"code": code, "detail": "x"});
        for (key, value) in extra.as_object().expect("extra") {
            error[key] = value.clone();
        }
        s.answer("POST", ORDERS, 409, json!({"error": error}));
        page.click_on(&format!("{} button", row(1_000_030)));
        page.wait_until(&format!(
            "document.querySelector('{} [role=alert]')?.textContent === \"{want}\"",
            row(1_000_030)
        ));
        assert_eq!(focused(&page), "install:1000030");
    }
}

/// An account of several hundred games: the list scrolls inside the dialog,
/// and a state every two seconds moves nothing.
#[test]
fn a_long_list_keeps_its_filter_place_and_focus() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let long = long_account(600);
    for (width, height) in [(1280, 800), (390, 844)] {
        let s = steam_site(&work(json!(null), json!([])));
        now(&s, &work(json!(null), json!([])), &long);
        let page = dialog(&browser, &s);
        page.resize(width, height);
        assert_eq!(
            page.eval(&format!("document.querySelectorAll('{ROWS}').length")),
            600
        );
        let fits = "(() => { const b = document.querySelector('.m-dialog-box');\
                    const l = document.querySelector('.m-install-rows');\
                    const r = b.getBoundingClientRect();\
                    return [b.scrollHeight <= b.clientHeight + 1, l.scrollHeight > l.clientHeight,\
                    l.scrollWidth <= l.clientWidth, document.documentElement.scrollWidth <= innerWidth,\
                    innerWidth > 480 || r.width === innerWidth && r.height === innerHeight]; })()";
        page.wait_until(&format!("{fits}.every(Boolean)"));

        page.fill("[data-action=\"games.steam_install_filter\"]", "racer");
        page.eval("document.querySelector('.m-install-rows').scrollTop = 2000");
        let key = "install:2000301";
        page.eval(&format!(
            "document.querySelector('[data-key=\"{key}\"]').focus({{ preventScroll: true }})"
        ));
        let place = "(() => { const l = document.querySelector('.m-install-rows');\
                     return [l.scrollTop, document.activeElement.dataset.key,\
                     document.querySelector('[data-key=\"install-filter\"]').value,\
                     [...l.children].filter((n) => !n.hidden).length]; })()";
        let before = page.eval(place);
        assert_eq!(before[2], "racer");
        assert!(
            before[0].as_f64().is_some_and(|top| top > 1000.0),
            "{before}"
        );
        // Another game of the list is ordered elsewhere, and one is new.
        let mut more = long.clone();
        more["games"]
            .as_array_mut()
            .unwrap()
            .push(owned(2_009_999, "Zzz Coast", None));
        let other = order(2_000_599, "x", "install", "waiting");
        now(&s, &work(json!("session"), json!([other])), &more);
        page.wait_until("Boolean(document.querySelector('[data-app=\"2009999\"]'))");
        page.wait_until("!document.querySelector('[data-app=\"2000599\"] button')");
        assert_eq!(page.eval(place), before);
        shot(&page, &format!("install-600-{width}x{height}"));
    }
}

/// The times of what the dialog does with 600 games, in the page's own
/// clock: far from a frame too many, also on a busy machine.
#[test]
fn six_hundred_games_open_and_filter_in_no_time() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let s = steam_site(&work(json!(null), json!([])));
    now(&s, &work(json!(null), json!([])), &long_account(600));
    let page = open_tab(&browser, &s);
    let took = page.eval(
        "(() => { const time = (act) => { const t = performance.now(); act();\
         document.body.getBoundingClientRect(); return performance.now() - t; };\
         const open = time(() => document.querySelector('[data-key=\"install-open\"]').click());\
         const field = document.querySelector('[data-key=\"install-filter\"]');\
         const type = time(() => { field.value = 'coast';\
         field.dispatchEvent(new Event('input', { bubbles: true })); });\
         return [open, type]; })()",
    );
    println!("open and filter, ms: {took}");
    for ms in took.as_array().expect("times") {
        assert!(ms.as_f64().expect("ms") < 500.0, "{took}");
    }
}

/// With nothing installed the page says so beside the button; with nothing
/// left to install the dialog does.
#[test]
fn an_empty_side_is_one_line() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let s = steam_site(&work(json!(null), json!([])));
    let mut none = games();
    none["games"] = json!([owned(1_000_030, "Castle of Paper", Some(GB))]);
    now(&s, &work(json!(null), json!([])), &none);
    let page = open_tab(&browser, &s);
    let head = page.text(".m-steam > .m-row");
    assert_eq!(head, "Steam gamesNo games installed yet.Install a game …");
    assert!(!visible(&page, "[data-action=\"games.steam_filter\"]"));

    let mut full = games();
    full["games"] = json!([installed(
        1_000_010,
        "Amber Coast",
        "current",
        &["stream-a"]
    )]);
    now(&s, &work(json!(null), json!([])), &full);
    let page = dialog(&browser, &s);
    assert!(
        page.text(".m-dialog")
            .contains("There is nothing left to install.")
    );
}

/// Keeps a picture of the dialog in `$PODSTAGE_UI_SHOTS` when it is set.
#[test]
fn the_install_dialog_fits_a_phone_in_every_state() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-STM-01");
    let mut long = long_account(600);
    // Below the two that are installed.
    long["games"][4]["name"] = json!("Echoes of the Long Winter: Complete Anniversary Edition");
    let name = |i: usize| long["games"][i + 2]["name"].as_str().unwrap().to_owned();
    let mut loads = order(2_000_000, &name(0), "install", "running");
    (loads["done_bytes"], loads["total_bytes"]) = (json!(18 * GB), json!(42 * GB));
    let mut failed = order(2_000_002, &name(2), "install", "failed");
    failed["why"] = json!(
        "Steam asks something for this game or the account may not own it. Open Steam once in the stream."
    );
    let all = json!([
        loads,
        order(2_000_001, &name(1), "install", "waiting"),
        failed
    ]);
    for lang in ["en", "de"] {
        let s = steam_site(&work(json!(null), json!([])));
        if lang == "de" {
            german(&s);
        }
        now(&s, &work(json!(null), all.clone()), &long);
        let page = dialog(&browser, &s);
        for (width, height) in [(1280, 800), (390, 844)] {
            page.resize(width, height);
            let wide = "document.documentElement.scrollWidth <= innerWidth\
                        && [...document.querySelectorAll('.m-dialog-box, .m-install-rows')]\
                        .every((n) => n.scrollWidth <= n.clientWidth)";
            page.wait_until(wide);
            shot(&page, &format!("install-orders-{lang}-{width}x{height}"));
        }
        page.click_on("[data-key=\"install-close\"]");
        for (width, height) in [(1280, 800), (390, 844)] {
            page.resize(width, height);
            shot(&page, &format!("steam-tab-{lang}-{width}x{height}"));
        }
    }
}

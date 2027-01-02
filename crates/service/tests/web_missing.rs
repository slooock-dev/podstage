//! The Games page with games whose start file is not on the host: the
//! button that removes them all, its question and what it leaves alone.
//! Loaded in headless Chromium over canned answers (`web_support`).

use podstage_testkit::browser::{Page, open};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::{Site, fixture};

/// The games of the canned host, those of `missing` without their start
/// file: the status and the reason of every sandbox say so.
fn without(missing: &[&str]) -> Value {
    let mut games = fixture(THREE, "games");
    for g in games["games"].as_array_mut().expect("games") {
        if !missing.contains(&g["id"].as_str().expect("id")) {
            continue;
        }
        for a in g["appears_in"].as_array_mut().expect("sandboxes") {
            a["status"] = json!("path_missing");
            a["left_out"] = json!(
                "not installed on the host; a drive mounted later counts \
                                   from the next session start"
            );
        }
    }
    games
}

const MISSING: &str = "[data-key=\"remove-missing\"]";
const REMOVE: &str = "[data-key=\"remove-missing-yes\"]";

/// Both games of the canned host without their start file, on the Games
/// page, the question open; no list is asked for by the page's own poll
/// once it is.
fn asked<'a>(page: Page<'a>, s: &Site) -> Page<'a> {
    let gone = without(&["example-game", "demo-racer"]);
    s.answer("GET", "/api/v1/games", 200, gone);
    s.script(
        "sessionStorage.setItem('podstage.doctor_shown', '1');
         const plain = window.setTimeout;
         window.setTimeout = (run, ms, ...rest) => plain(run, ms === 2000 ? 600000 : ms, ...rest);",
    );
    page.goto(&s.url("/#games"));
    page.click_on(MISSING);
    page.wait_for(REMOVE);
    page
}

/// Answers the open question with Remove. A destructive answer takes no
/// press right after it appeared (focus.mjs, SETTLE_MS).
fn remove(page: &Page) {
    page.wait_for(REMOVE);
    std::thread::sleep(std::time::Duration::from_millis(800));
    page.click_on(REMOVE);
}

fn deleted(status: u16, id: &str) -> (u16, Value) {
    let body = match status {
        200 => json!({"id": id, "sandbox_count": 3, "own_errors": [], "prefix_deleted": false,
            "prefix_error": ""}),
        _ => json!({"error": {"code": "invalid", "detail": "demo reason"}}),
    };
    (status, body)
}

const EXAMPLE: &str = "/api/v1/games/example-game";
const RACER: &str = "/api/v1/games/demo-racer";

/// With every start file there the page is as before; a missing one brings
/// the button beside the count, and the tile says it once.
#[test]
fn the_button_for_missing_games_is_there_only_with_one() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-UI-05");
    let s = site();
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.wait_for("[data-key=\"demo-racer\"]");
    let hidden = format!("document.querySelector('{MISSING}').hidden");
    assert_eq!(page.eval(&hidden), json!(true));
    s.answer("GET", "/api/v1/games", 200, without(&["demo-racer"]));
    page.goto(&s.url("/?again#games"));
    page.wait_until(&format!("{hidden} === false"));
    assert_eq!(page.text(MISSING), "Remove missing games …");
    let tile = page.text("[data-key=\"demo-racer\"]");
    assert_eq!(tile.matches("Path missing").count(), 1, "{tile}");
    assert!(!tile.contains("left out"), "{tile}");
    assert_eq!(s.sent("DELETE", RACER), Vec::<Value>::new());
}

/// The question names the games, what stays and the unmounted drive;
/// nothing is sent before the answer. One refusal is named and the other
/// games go on.
#[test]
fn missing_games_go_after_one_question_and_a_refusal_is_named() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-UI-05", "F-GAC-05");
    let s = site();
    let page = asked(browser.page(), &s);
    let question = page.text(".m-dialog");
    for part in [
        "Example Game, Demo Racer",
        "saves stay",
        "Attach in 'Add games …'",
        "unmounted",
    ] {
        assert!(question.contains(part), "{part}: {question}");
    }
    assert_eq!(page.text(":focus"), "Cancel");
    page.click_on(".m-dialog [data-back]");
    page.wait_until("!document.querySelector('.m-dialog')");
    let sent = |path: &str| s.sent("DELETE", path);
    assert_eq!((sent(EXAMPLE), sent(RACER)), (vec![], vec![]));

    let (status, body) = deleted(400, "example-game");
    s.answer("DELETE", EXAMPLE, status, body);
    let (status, body) = deleted(200, "demo-racer");
    s.answer("DELETE", RACER, status, body);
    page.click_on(MISSING);
    remove(&page);
    page.wait_until("document.querySelector('.m-detail').textContent !== ''");
    assert_eq!(
        page.text(".m-detail"),
        "Removed: Demo Racer. 'Example Game' not removed: demo reason"
    );
    let entry = vec![json!({"delete_prefix": false})];
    assert_eq!((sent(EXAMPLE), sent(RACER)), (entry.clone(), entry));
}

/// A drive mounted while the question was open keeps its game, also when
/// it comes back between two deletes.
#[test]
fn a_game_back_on_the_host_is_not_removed() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-UI-05", "F-GAC-05");
    let s = site();
    let page = asked(browser.page(), &s);
    let (status, body) = deleted(200, "example-game");
    s.answer("DELETE", EXAMPLE, status, body);
    s.answer_queue(
        "GET",
        "/api/v1/games",
        vec![
            (200, without(&["example-game", "demo-racer"])),
            (200, without(&[])),
        ],
    );
    remove(&page);
    page.wait_until("document.querySelector('.m-detail').textContent !== ''");
    assert_eq!(
        page.text(".m-detail"),
        "Removed: Example Game. Back on the host and kept: Demo Racer."
    );
    assert_eq!(s.sent("DELETE", EXAMPLE).len(), 1);
    assert_eq!(s.sent("DELETE", RACER), Vec::<Value>::new());
    // The button is gone with the last missing game, the focus is not.
    page.wait_until(&format!("document.querySelector('{MISSING}').hidden"));
    page.wait_until("document.activeElement.dataset.key === 'example-game'");
}

/// A list that does not answer right before a delete removes nothing.
#[test]
fn without_the_list_no_missing_game_is_removed() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-UI-05");
    let s = site();
    let page = asked(browser.page(), &s);
    let refused = json!({"error": {"code": "internal", "detail": "demo reason"}});
    s.answer("GET", "/api/v1/games", 500, refused);
    remove(&page);
    page.wait_until("document.querySelector('.m-detail').textContent.includes('demo reason')");
    for path in [EXAMPLE, RACER] {
        assert_eq!(s.sent("DELETE", path), Vec::<Value>::new());
    }
}

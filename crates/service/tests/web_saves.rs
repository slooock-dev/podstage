//! The saves view of the Games page over canned answers (`web_support`): the
//! order of the host, a row's way into the editor, and no view while no game
//! syncs saves.

use std::time::{Duration, Instant};

use podstage_testkit::browser::{self, Page};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::{Site, fixture};

const SAVES: &str = "/api/v1/saves";

/// The fixture's first game with a save folder pair in both sandboxes.
fn syncing() -> Site {
    let s = site();
    let mut games = fixture(THREE, "games");
    let g = &mut games["games"][0];
    g["saves"] = json!([{"host": "/srv/saves/example", "sandbox": ""}]);
    g["save_sync"] = json!(true);
    let mut second = g["appears_in"][0].clone();
    second["sandbox"] = json!("stream-b");
    g["appears_in"][0]["sandbox"] = json!("stream-a");
    g["appears_in"] = json!([g["appears_in"][0], second]);
    s.answer("GET", "/api/v1/games", 200, games);
    s.answer(
        "GET",
        "/api/v1/games/example-game/status",
        200,
        json!({"game": "example-game", "lock": null, "proton_change": null, "backups": 0,
            "saves_status": [{"sandbox": "stream-a", "status": "synced"},
                {"sandbox": "stream-b", "status": "conflict"}]}),
    );
    s
}

fn entry(name: &str, sandbox: Value, state: &str, last: Value, snapshots: u32) -> Value {
    json!({"game": "example-game", "name": name, "sandbox": sandbox, "state": state,
        "last_sync": last, "snapshots": snapshots})
}

/// One entry of each state, in the order the host sends.
fn every_state() -> Value {
    json!({"saves": [
        entry("Example Game", json!("stream-b"), "conflict", json!(1_800_000_000), 12),
        entry("Sample Quest", json!(null), "problem", json!(null), 0),
        entry("Demo Racer", json!(null), "locked", json!(1_799_900_000), 4),
        entry("A game with a name long enough to take more than one line", json!("stream-a"),
            "waiting", json!(1_799_990_000), 1),
        entry("Example Game", json!("stream-a"), "synced", json!(1_800_000_000), 10)]})
}

/// What a session of `sandbox` says of the game's saves.
fn status(sandbox: &str, word: &str) -> Value {
    let conflicts = match word {
        "conflict" => json!([{"pair": 0, "host_snapshot": null, "sandbox_snapshot": null,
            "host_mtime": 1_800_000_000, "sandbox_mtime": 1_800_000_500}]),
        _ => json!([]),
    };
    json!({"status": word, "last_sync": 1_800_000_000, "pending_resolution": null,
        "running": null, "conflicts": conflicts, "snapshots": [
            {"name": "20270115T080000Z-host-interim", "when": 1_800_000_000, "side": "host",
                "reason": "interim", "held": false}],
        "problems": [], "pairs": [{"host": "/srv/saves/example", "sandbox": "", "default": "x",
            "missing": "", "reason": "", "status": word}],
        "scope": "sandbox", "sandbox": sandbox, "save_sync": true, "save_lock": null})
}

/// Keeps a picture in `$PODSTAGE_UI_SHOTS` when it is set.
fn shot(page: &Page<'_>, name: &str) {
    if let Some(dir) = std::env::var_os("PODSTAGE_UI_SHOTS") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("the folder");
        page.screenshot(&dir.join(format!("{name}.png")));
    }
}

const SHOWN: &str =
    "!document.querySelector('[data-action=\"games.saves_list\"]').closest('.m-tabs').hidden";

#[test]
fn the_saves_view_lists_each_game_and_opens_its_own_save_section() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-SAV-13", "F-WEB-09");
    let s = syncing();
    s.answer("GET", SAVES, 200, every_state());
    for (sandbox, word) in [("stream-a", "synced"), ("stream-b", "conflict")] {
        s.answer(
            "GET",
            &format!("/api/v1/sandboxes/{sandbox}/games/example-game/saves"),
            200,
            status(sandbox, word),
        );
    }
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.wait_until(SHOWN);
    assert!(s.sent("GET", SAVES).is_empty(), "asked for before it shows");
    page.click("games.saves_list");
    page.wait_for("[data-action=\"games.saves_open\"]");
    let words = page.eval(
        "[...document.querySelectorAll('.m-save-row')].map((r) => r.children[1].textContent).join(';')",
    );
    assert_eq!(
        words,
        "● Conflict;Cannot sync;Locked: runs on the desktop;Waiting for its next sync;Synced"
    );
    let facts = page.eval("document.querySelector('.m-save-row').children[2].textContent");
    let facts = facts.as_str().expect("text");
    assert!(facts.starts_with("stream-b | Last sync: "), "{facts}");
    assert!(facts.ends_with(" | 12 snapshots"), "{facts}");
    assert!(
        page.text("[data-key=\"example-game/stream-b\"] + button")
            .contains("All sandboxes")
    );
    assert_eq!(
        page.eval("document.querySelector('.m-covers').checkVisibility()"),
        false
    );
    for (width, height) in [(1280, 800), (390, 844)] {
        page.resize(width, height);
        let wide = page.eval("document.documentElement.scrollWidth - window.innerWidth");
        assert!(wide.as_i64().is_some_and(|w| w <= 0), "{width}: {wide}");
        shot(&page, &format!("saves-{width}"));
    }

    // The row of stream-b: the editor shows the saves of that sandbox, its
    // first action focused, and has the actions; the view has none.
    page.click_on("[data-key=\"example-game/stream-b\"]");
    page.wait_for("[data-action=\"games.saves_keep_host\"]");
    page.wait_until("document.activeElement.dataset.action === 'games.saves_keep_host'");
    assert_eq!(
        page.eval("document.querySelector('[data-action=\"games.saves_sandbox\"]').value"),
        "stream-b"
    );
    assert!(page.text(".m-dialog").contains("Host, while the game ran"));
    shot(&page, "saves-editor-390");
    let asked = s.sent("GET", SAVES).len();
    page.press("Escape");
    page.wait_until("!document.querySelector('.m-dialog')");
    page.wait_until("document.activeElement.dataset.key === 'example-game/stream-b'");
    // The list is asked for again: the editor may have resolved it.
    let until = Instant::now() + Duration::from_secs(10);
    while s.sent("GET", SAVES).len() == asked {
        assert!(Instant::now() < until, "not asked again after the editor");
        std::thread::sleep(Duration::from_millis(20));
    }

    page.click("games.saves_back");
    page.wait_until("document.querySelector('.m-covers').checkVisibility()");
    // The canned site has no covers and no status of the other games.
    let mut errors = page.console_errors();
    errors.retain(|e| !e.contains("status of 404"));
    assert_eq!(errors, Vec::<String>::new());
}

/// An answer that fails leaves no old "Synced" on the page.
#[test]
fn a_saves_list_that_fails_shows_why_and_no_state() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-SAV-13");
    let s = syncing();
    s.answer_queue(
        "GET",
        SAVES,
        vec![
            (200, every_state()),
            (
                500,
                json!({"error": {"code": "internal", "detail": "the processes do not list"}}),
            ),
        ],
    );
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.wait_until(SHOWN);
    page.click("games.saves_list");
    page.wait_for(".m-save-row");
    page.click("games.saves_back");
    page.click("games.saves_list");
    page.wait_until("document.body.textContent.includes('the processes do not list')");
    assert_eq!(
        page.eval("document.querySelectorAll('.m-save-row').length"),
        0
    );
}

/// The fixture's games have no save folders, or their sync is off: no way
/// into the view and no request for it.
#[test]
fn without_save_sync_there_is_no_saves_view() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-SAV-13");
    for off in [false, true] {
        let s = site();
        if off {
            let mut games = fixture(THREE, "games");
            games["games"][0]["saves"] = json!([{"host": "/srv/saves/example", "sandbox": ""}]);
            s.answer("GET", "/api/v1/games", 200, games);
        }
        let page = browser.page();
        page.goto(&s.url("/#games"));
        page.wait_for("[data-key=\"example-game\"]");
        page.wait_until("document.querySelector('.m-covers').checkVisibility()");
        // The list is drawn a second time once every status answered.
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(page.eval(SHOWN), false);
        assert_eq!(
            page.eval(
                "document.querySelector('[data-action=\"games.saves_list\"]').checkVisibility()"
            ),
            false
        );
        assert!(s.sent("GET", SAVES).is_empty());
    }
}

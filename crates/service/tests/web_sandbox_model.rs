//! What the Sandboxes page decides without the DOM
//! (`web/js/manage/sandbox_model.mjs`), asked in headless Chromium.

use podstage_testkit::browser::{self, Browser, Page};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::{Site, fixture};

/// A page of `s` that can import the module and has the words of the blocker
/// codes. No page of the front end: those load their words and move on to
/// another page at a time of their own.
fn blank<'a>(browser: &'a Browser, s: &Site) -> Page<'a> {
    let page = browser.page();
    page.goto(&s.url("/static/i18n/en.json"));
    page.eval("import('/static/js/i18n.mjs').then((m) => m.loadCatalog('en'))");
    page
}

/// The value of `expression` over the module `m`.
fn ask(page: &Page<'_>, expression: &str) -> Value {
    page.eval(&format!(
        "import('/static/js/manage/sandbox_model.mjs').then((m) => ({expression}))"
    ))
}

fn sandbox() -> Value {
    fixture(THREE, "sandboxes")["sandboxes"][0].clone()
}

fn with(changes: Value) -> Value {
    let mut sb = sandbox();
    for (key, value) in changes.as_object().expect("object") {
        sb[key] = value.clone();
    }
    sb
}

#[test]
fn a_sandbox_is_named_by_its_state_and_has_one_main_action() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    let page = blank(&browser, &s);
    let idle = idle_state();
    let mut runs = idle_state();
    runs["sessions"] = json!([state()["sessions"][0].clone()]);
    runs["sessions"][0]["sandbox"] = json!("stream-a");
    runs["sandboxes"][0]["status"] = json!("running");
    let mut signing = runs.clone();
    signing["sessions"][0]["login"] = json!(true);
    let mut blocked = idle_state();
    blocked["sandboxes"][0]["status"] = json!("blocked");
    blocked["sandboxes"][0]["blockers"] =
        json!([{"code": "image_missing", "detail": "no image", "answers": []}]);
    let job = |kind: &str, lane: &str| {
        let mut state = idle_state();
        state["jobs"] = json!([{"id": "j1", "lane": lane, "kind": kind, "sandbox": "stream-a",
            "state": "running", "progress": null}]);
        state
    };
    let signed_in = sandbox();
    let signed_out = with(json!({"login": "bootstrapped"}));
    let without = with(json!({"steam": false, "login": "none"}));
    for (sb, state, label, main) in [
        (&signed_in, &idle, "ready", "start"),
        (&signed_in, &runs, "● running", "show"),
        (&signed_in, &blocked, "image missing", "start"),
        (&signed_out, &idle, "sign-in missing", "host_login"),
        (&signed_out, &blocked, "sign-in missing", "host_login"),
        (&signed_out, &signing, "● running", "show"),
        (&without, &idle, "without Steam", "start"),
        (&without, &runs, "● running", "show"),
        (
            &signed_in,
            &job("play.start", "session:stream-a"),
            "starting",
            "show",
        ),
        (
            &signed_in,
            &job("sandboxes.sizes_run", "maintenance"),
            "measuring …",
            "start",
        ),
        (
            &signed_out,
            &job("sandboxes.host_login_run", "session:stream-a"),
            "Steam open on the host …",
            "host_login",
        ),
    ] {
        let got = ask(
            &page,
            &format!("[m.stateOf({sb}, {state}, '')[0], m.mainOf({sb}, {state}, true)]"),
        );
        assert_eq!(got, json!([label, main]), "{sb} {state}");
    }
    // A device signs in over the stream.
    let got = ask(&page, &format!("m.mainOf({signed_out}, {idle}, false)"));
    assert_eq!(got, "login");
}

#[test]
fn the_line_of_a_sandbox_says_what_it_does_or_needs() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    let page = blank(&browser, &s);
    let idle = idle_state();
    let mut runs = idle_state();
    runs["sessions"] = json!([state()["sessions"][0].clone()]);
    runs["sessions"][0]["sandbox"] = json!("stream-a");
    runs["sessions"][0]["since"] = json!(null);
    let mut streams = runs.clone();
    streams["sessions"][0]["stream"] = json!({"state": "streaming", "device": "tablet"});
    let mut blocked = idle_state();
    blocked["sandboxes"][0]["status"] = json!("blocked");
    blocked["sandboxes"][0]["blockers"] =
        json!([{"code": "image_missing", "detail": "no image", "answers": []}]);
    for (sb, state, line) in [
        (sandbox(), &idle, "2 games, signed in to Steam"),
        (
            with(json!({"apps": [1_000_010]})),
            &idle,
            "1 game, signed in to Steam",
        ),
        (
            with(json!({"apps": []})),
            &idle,
            "All games, signed in to Steam",
        ),
        (
            with(json!({"login": "none"})),
            &idle,
            "Sign in to Steam once, then it can start.",
        ),
        (
            with(json!({"steam": false})),
            &idle,
            "Without Steam, for the games you added yourself",
        ),
        (sandbox(), &runs, "Example Game, no device is streaming"),
        (sandbox(), &streams, "Example Game on tablet"),
        (
            sandbox(),
            &blocked,
            "The streaming image is missing or outdated. Build it, then start the session again.",
        ),
    ] {
        let got = ask(&page, &format!("m.lineOf({sb}, {state})"));
        assert_eq!(got, line, "{sb}");
    }
}

/// An empty list means every game to the host: a selection without one must
/// not turn into all of them.
#[test]
fn a_selection_without_a_game_is_none_and_not_every_game() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    let page = blank(&browser, &s);
    let got = ask(
        &page,
        "[m.pickedApps(true, [1, 2], [9]), m.pickedApps(false, [1, 2], [9]), m.pickedApps(false, [], [9]),
          m.pickedApps(false, [], [])]",
    );
    assert_eq!(got, json!([[], [1, 2, 9], [9], null]));
}

#[test]
fn what_starts_with_the_session_is_written_as_the_game_pages_write_it() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    let page = blank(&browser, &s);
    let library = json!([{"appid": 1_000_010, "name": "Amber Coast"},
        {"appid": 1_000_030, "name": "Castle of Paper"}]);
    let mut own = fixture(THREE, "games")["games"][0].clone();
    own["id"] = json!("demo");
    own["name"] = json!("Demo");
    own["appears_in"] = json!([{"sandbox": "stream-a", "status": "ok", "autostart": false}]);
    let mut elsewhere = own.clone();
    elsewhere["id"] = json!("other");
    elsewhere["appears_in"] = json!([{"sandbox": "stream-b", "status": "ok", "autostart": false}]);
    let games = json!([own, elsewhere]);

    // Only what the sandbox shows; a start game no list holds keeps a name.
    let options = |sb: &Value| ask(&page, &format!("m.starts({sb}, {library}, {games})"));
    assert_eq!(
        options(&sandbox()),
        json!({"value": "", "steam": [["app:1000010", "Amber Coast"]], "own": [["game:demo", "Demo"]]})
    );
    assert_eq!(
        options(&with(json!({"apps": [], "autostart_app": 1_000_077}))),
        json!({"value": "app:1000077", "steam": [["app:1000010", "Amber Coast"],
            ["app:1000030", "Castle of Paper"], ["app:1000077", "Steam game 1000077"]],
            "own": [["game:demo", "Demo"]]})
    );
    assert_eq!(
        options(&with(
            json!({"steam": false, "autostart_game": "gone-game"})
        )),
        json!({"value": "game:gone-game", "steam": [],
            "own": [["game:demo", "Demo"], ["game:gone-game", "gone-game"]]})
    );

    let none = sandbox();
    let app = with(json!({"autostart_app": 1_000_010}));
    let game = with(json!({"autostart_game": "demo"}));
    for (sb, pick, plan) in [
        (
            &none,
            "app:1000010",
            json!([{"patch": {"autostart_app": 1_000_010}}]),
        ),
        (
            &none,
            "game:demo",
            json!([{"game": "demo", "autostart": true}]),
        ),
        (&app, "", json!([{"patch": {"autostart_app": null}}])),
        (&game, "", json!([{"game": "demo", "autostart": false}])),
        (
            &app,
            "game:demo",
            json!([{"game": "demo", "autostart": true}]),
        ),
        (&none, "", json!([])),
    ] {
        let got = ask(&page, &format!("m.startPlan({sb}, '{pick}')"));
        assert_eq!(got, plan, "{pick}");
    }
}

#[test]
fn a_resolution_is_found_among_the_modes_by_its_size() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    let page = blank(&browser, &s);
    let got = ask(
        &page,
        "['deck', '1280x800', '1920x1080@120', '1600x900@60', 'ask', ''].map(m.modeOf)",
    );
    assert_eq!(
        got,
        json!(["deck", "deck", "1080p120", "custom", "ask", "custom"])
    );
    let modes = ask(&page, "m.modes()");
    assert_eq!(modes[1], json!(["1080p60", "1920x1080, 60 Hz"]));
}

/// The host keeps the last measurement over a discard: one from before it
/// names changes that are gone.
#[test]
fn a_measurement_from_before_a_discard_names_no_changes() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08");
    let s = site();
    let page = blank(&browser, &s);
    let sizes = json!({"sandbox": "stream-a", "home": 5, "overlay": 7, "measured": 100});
    let got = ask(
        &page,
        &format!(
            "[m.sizesAfter({sizes}, undefined), m.sizesAfter({sizes}, 90), m.sizesAfter({sizes}, 100),
              m.sizesAfter(null, 90)]"
        ),
    );
    let mut gone = sizes.clone();
    gone["overlay"] = json!(0);
    assert_eq!(got, json!([sizes, sizes, gone, null]));
}

#[test]
fn a_save_holds_only_what_differs() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-08", "F-SBX-01");
    let s = site();
    let page = blank(&browser, &s);
    let sb = with(json!({"keyboard_layout": "de", "keyboard_variant": "", "extra_mounts": ["/a"]}));
    let got = ask(
        &page,
        &format!(
            "[m.differs({sb}, {{ keyboard_layout: '', keyboard_variant: '' }}),
              m.differs({sb}, {{ extra_mounts: ['/a'] }}), m.differs({sb}, {{ extra_mounts: ['/a', '/b:rw'] }})]"
        ),
    );
    assert_eq!(
        got,
        json!([{"keyboard_layout": ""}, {}, {"extra_mounts": ["/a", "/b:rw"]}])
    );
}

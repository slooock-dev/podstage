//! Play over the stream of another device: allowed sandboxes, the Moonlight
//! connect info, the streamed sign-in and the session's notices, loaded in
//! headless Chromium over canned answers (`web_support`).

use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::web_support::{Site, fixture};

const PLAY: &str = "localStorage.setItem('podstage.mode', 'play');";
const THREE: &str = "three-sandboxes-one-running";
const BRIDGE: &str = "window.sent = []; window.podstageAndroid = { postMessage: (m) => {
  document.body.dataset.bridge = m; } };";

fn state() -> Value {
    let mut state = fixture(THREE, "state");
    state["host"]["up"] = json!(true);
    state
}

fn connect() -> Value {
    json!({"name": "podstage", "addresses": ["192.168.1.50"], "port": 47989, "app": "stream-a"})
}

fn blocked(code: &str) -> Value {
    json!({"code": code, "detail": "", "answers": []})
}

fn open(site: &Site, sandbox: &str, extra: &str, budget_ms: u32) -> String {
    site.script(&format!(
        "{PLAY} {extra} after(500, '[data-key=\"tile:{sandbox}\"]');"
    ));
    site.dom("/", budget_ms)
}

fn site_with(state: Value) -> Site {
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/state", 200, state);
    site.answer("POST", "/api/v1/session/connect", 200, connect());
    site
}

#[test]
fn play_hides_forbidden_sandboxes() {
    if !present() {
        return;
    }
    covers!("F-WEB-04", "F-DEV-06");
    let mut state = state();
    state["caller"] = json!("device");
    state["sandboxes"][2]["allowed"] = json!(false);
    let site = site_with(state);
    site.script(PLAY);
    let dom = site.dom("/", 3000);
    assert!(dom.contains("tile:stream-a"), "{dom}");
    assert!(!dom.contains("tile:stream-c"), "{dom}");
}

#[test]
fn play_shows_the_moonlight_connect_info_and_opens_moonlight_through_the_bridge() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let site = site_with(state());
    let dom = open(&site, "stream-a", "", 4000);
    assert_eq!(
        site.sent("POST", "/api/v1/session/connect"),
        [json!({"sandbox": "stream-a"})]
    );
    assert!(dom.contains("192.168.1.50"), "{dom}");
    assert!(dom.contains("47989"), "{dom}");
    assert!(!dom.contains("Open in Moonlight"), "no bridge: {dom}");

    let site = site_with(state());
    let dom = open(
        &site,
        "stream-a",
        &format!("{BRIDGE} after(1500, '[data-action=\"session.open_moonlight\"]');"),
        4000,
    );
    assert!(
        dom.contains("data-bridge=\"{&quot;name&quot;:&quot;podstage&quot;,&quot;app&quot;:&quot;stream-a&quot;}\""),
        "{dom}"
    );
}

#[test]
fn play_says_the_stream_host_is_down_and_offers_no_moonlight() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let mut down = state();
    down["host"]["up"] = json!(false);
    let site = site_with(down);
    let dom = open(&site, "stream-a", BRIDGE, 4000);
    assert!(dom.contains("The stream host is not running."), "{dom}");
    assert!(!dom.contains("Open in Moonlight"), "{dom}");
}

/// No address leads to the head while its ports are closed: the screen says
/// what to switch on instead of what to add.
#[test]
fn play_says_what_opens_the_moonlight_ports() {
    if !present() {
        return;
    }
    covers!("F-WEB-05", "F-HST-33");
    let site = site_with(state());
    let mut closed = connect();
    closed["addresses"] = json!([]);
    site.answer("POST", "/api/v1/session/connect", 200, closed);
    let dom = open(&site, "stream-a", "", 4000);
    assert!(
        dom.contains("Moonlight cannot reach podstage: access from the network is off."),
        "{dom}"
    );
    assert!(!dom.contains("47989"), "{dom}");
}

#[test]
fn play_shows_the_refused_and_saves_lines() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let mut state = state();
    state["sessions"][0]["refused"] =
        json!([{"game": "example-game", "name": "Example Game", "holder": "stream-a", "at": 1}]);
    state["sessions"][0]["saves_elsewhere"] =
        json!([{"game": "demo-racer", "name": "Demo Racer", "holder": null, "at": 1}]);
    let site = site_with(state);
    let dom = open(&site, "stream-b", "", 4000);
    assert!(
        dom.contains("Example Game not started: its prefix is in use by stream-a."),
        "{dom}"
    );
    assert!(
        dom.contains("Saves of Demo Racer are not synced: they are in use."),
        "{dom}"
    );
    assert!(!dom.contains("null"), "{dom}");
}

#[test]
fn a_sandbox_without_a_login_signs_in_over_the_stream() {
    if !present() {
        return;
    }
    covers!("F-SES-02", "F-WEB-05");
    let mut state = state();
    state["sandboxes"][0]["status"] = json!("blocked");
    state["sandboxes"][0]["blockers"] = json!([blocked("no_login")]);
    let site = site_with(state);
    site.answer_queue(
        "POST",
        "/api/v1/session/login",
        vec![
            (
                409,
                json!({"error": {"code": "blocked", "detail": "", "blockers": [
                    {"code": "desktop_steam", "detail": "", "answers": ["confirm_desktop_steam"]}]}}),
            ),
            (202, json!({"job": "j1"})),
        ],
    );
    site.answer_partial(
        "GET",
        "/api/v1/jobs/j1",
        200,
        json!({"state": "done", "result": {"sandbox": "stream-a", "since": 1}}),
    );
    let dom = open(
        &site,
        "stream-a",
        "after(1500, '[data-action=\"session.login\"]');
         setTimeout(() => { document.querySelector('[data-key=\"confirm_desktop_steam\"]')
           .dispatchEvent(new PointerEvent('pointerdown'));
           document.querySelector('[data-key=\"confirm_desktop_steam\"]')
           .dispatchEvent(new MouseEvent('click', {detail: 1})); }, 3000);",
        6000,
    );
    assert_eq!(
        site.sent("POST", "/api/v1/session/login"),
        [
            json!({"sandbox": "stream-a"}),
            json!({"sandbox": "stream-a", "confirm_desktop_steam": true})
        ],
        "{dom}"
    );
}

/// A device that only plays: closing the Steam of the desktop is no answer
/// of it, on the page of the sandbox and at the start.
#[test]
fn a_steam_left_to_the_host_names_who_closes_it() {
    if !present() {
        return;
    }
    covers!("F-WEB-05", "F-DEV-16");
    let line = "Desktop Steam is open. Someone at the PC has to close it.";
    let mut state = state();
    state["right"] = json!("play");
    state["sandboxes"][0]["status"] = json!("blocked");
    state["sandboxes"][0]["blockers"] = json!([blocked("desktop_steam")]);
    let site = site_with(state.clone());
    let dom = open(&site, "stream-a", "", 4000);
    assert!(dom.contains(line), "{dom}");
    assert!(dom.contains("Steam open on the desktop"), "the tile: {dom}");

    // The same account: the start without the taken-over games is left.
    state["sandboxes"][0]["blockers"] = json!([blocked("no_login")]);
    let site = site_with(state);
    let account = json!({"code": "desktop_steam_account", "detail": "",
        "answers": ["leave_out_taken_over"]});
    site.answer(
        "POST",
        "/api/v1/session/login",
        409,
        json!({"error": {"code": "blocked", "detail": "", "blockers": [account]}}),
    );
    let dom = open(
        &site,
        "stream-a",
        "after(1500, '[data-action=\"session.login\"]');",
        4000,
    );
    assert!(dom.contains("session.answer_leave_out"), "{dom}");
    assert!(!dom.contains("session.answer_close_desktop_steam"), "{dom}");
    assert!(dom.contains(line), "{dom}");
}

#[test]
fn a_login_session_offers_to_finish_the_sign_in() {
    if !present() {
        return;
    }
    covers!("F-SES-03", "F-WEB-05");
    // A browser that never saw the sandbox before: the session says it.
    let mut login = state();
    login["sessions"][0]["login"] = json!(true);
    let site = site_with(login);
    site.answer(
        "POST",
        "/api/v1/session/finish-login",
        202,
        json!({"job": "j1"}),
    );
    site.answer_partial("GET", "/api/v1/jobs/j1", 200, json!({"state": "done"}));
    let dom = open(
        &site,
        "stream-b",
        "after(1500, '[data-action=\"session.finish_login\"]');",
        4000,
    );
    assert_eq!(
        site.sent("POST", "/api/v1/session/finish-login"),
        [json!({"sandbox": "stream-b", "since": 1799999000})],
        "{dom}"
    );
}

#[test]
fn a_regular_session_offers_no_finish() {
    if !present() {
        return;
    }
    covers!("F-SES-03", "F-WEB-05");
    // Also with blockers that name a missing login, and with a leftover of
    // an earlier browser memory.
    let mut regular = state();
    regular["sandboxes"][1]["blockers"] = json!([blocked("no_login")]);
    let site = site_with(regular);
    let dom = open(
        &site,
        "stream-b",
        "localStorage.setItem('podstage.login', '[\"stream-b\"]');",
        4000,
    );
    assert!(dom.contains("data-action=\"session.stop\""), "{dom}");
    assert!(!dom.contains("session.finish_login"), "{dom}");
}

#[test]
fn a_forbidden_refusal_is_said_in_words() {
    if !present() {
        return;
    }
    covers!("F-DEV-05");
    let mut state = state();
    state["sandboxes"][0]["status"] = json!("blocked");
    state["sandboxes"][0]["blockers"] = json!([blocked("no_login")]);
    let site = site_with(state);
    site.answer(
        "POST",
        "/api/v1/session/login",
        403,
        json!({"error": {"code": "forbidden", "detail": "this device may not open stream-a"}}),
    );
    let dom = open(
        &site,
        "stream-a",
        "after(1500, '[data-action=\"session.login\"]');",
        4000,
    );
    assert!(
        dom.contains("This device may not open this sandbox."),
        "{dom}"
    );
    assert!(!dom.contains("this device may not open stream-a"), "{dom}");
}

/// The Android app's bridge where the WebView can play the browser stream.
const PLAYER_BRIDGE: &str = "window.podstageAndroid = { postMessage: () => {},
  canPlay: () => true, play: (t) => { document.body.dataset.ticket = t; } };";

fn ticket() -> Value {
    json!({"sandbox": "stream-b", "url": "https://192.168.1.50:48111/stream?token=00ff",
        "cert_hash": "ab".repeat(32), "token": "00ff"})
}

#[test]
fn play_here_shows_only_with_the_bridge_capability() {
    if !present() {
        return;
    }
    covers!("F-BRS-07", "F-AND-02");
    let offers = |bridge: &str| {
        let site = site_with(state());
        let dom = open(&site, "stream-b", bridge, 4000);
        assert!(dom.contains("data-action=\"session.stop\""), "{dom}");
        dom.contains("data-action=\"session.play_here\"")
    };
    assert!(!offers(""), "a browser");
    assert!(!offers(BRIDGE), "a WebView without the stream page");
    assert!(!offers(
        "window.podstageAndroid = { postMessage: () => {}, canPlay: () => false, play: () => {} };"
    ));
    assert!(offers(PLAYER_BRIDGE));
}

#[test]
fn play_here_hands_the_app_the_ticket_of_the_running_session() {
    if !present() {
        return;
    }
    covers!("F-BRS-07", "F-AND-02");
    let site = site_with(state());
    site.answer("POST", "/api/v1/session/stream", 200, ticket());
    let dom = open(
        &site,
        "stream-b",
        &format!("{PLAYER_BRIDGE} after(1500, '[data-action=\"session.play_here\"]');"),
        4000,
    );
    let sent = site.sent("POST", "/api/v1/session/stream");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["sandbox"], "stream-b");
    assert_eq!(sent[0]["kind"], "browser");
    // The test browser's screen, 1280x800 at a device ratio of 1, and no
    // refresh rate: a bridge without one.
    assert_eq!(sent[0]["mode"]["fps"], 60);
    let width = sent[0]["mode"]["width"].as_u64().unwrap_or(0);
    let height = sent[0]["mode"]["height"].as_u64().unwrap_or(0);
    assert!((320..=7680).contains(&width) && (200..=4320).contains(&height));
    assert!(width >= height && width.is_multiple_of(2) && height.is_multiple_of(2));
    assert!(site.sent("POST", "/api/v1/session/start").is_empty());
    assert!(dom.contains("data-ticket="), "{dom}");
    assert!(dom.contains("192.168.1.50:48111"), "{dom}");
}

#[test]
fn play_here_asks_for_the_rate_of_the_apps_display() {
    if !present() {
        return;
    }
    covers!("F-BRS-07", "F-AND-02");
    let site = site_with(state());
    site.answer("POST", "/api/v1/session/stream", 200, ticket());
    open(
        &site,
        "stream-b",
        &format!(
            "{PLAYER_BRIDGE} window.podstageAndroid.refreshRate = () => 119.88;
             after(1500, '[data-action=\"session.play_here\"]');"
        ),
        4000,
    );
    let sent = site.sent("POST", "/api/v1/session/stream");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["mode"]["fps"], 120);
}

#[test]
fn the_screen_mode_takes_the_devices_rate_within_the_page_modes() {
    if !present() {
        return;
    }
    covers!("F-BRS-07");
    let site = site_with(state());
    site.script(
        r#"
import("/static/js/play_state.mjs").then(({ screenMode }) => {
  const rates = [24, 60, 90, 119.88, 120, 144, 480, undefined, null, 0, -60, "nonsense", Infinity];
  document.documentElement.dataset.fps =
    rates.map((rate) => screenMode({ width: 1280, height: 800 }, 1, rate).fps).join(" ");
});
"#,
    );
    let dom = site.dom("/", 3000);
    assert!(
        dom.contains("data-fps=\"24 60 90 120 120 144 240 60 60 60 60 60 60\""),
        "{dom}"
    );
}

#[test]
fn play_here_starts_an_idle_sandbox_first() {
    if !present() {
        return;
    }
    covers!("F-BRS-07");
    let site = site_with(state());
    site.answer("POST", "/api/v1/session/start", 202, json!({"job": "j1"}));
    site.answer_partial("GET", "/api/v1/jobs/j1", 200, json!({"state": "done"}));
    site.answer("POST", "/api/v1/session/stream", 200, ticket());
    let dom = open(
        &site,
        "stream-a",
        &format!("{PLAYER_BRIDGE} after(1500, '[data-action=\"session.play_here\"]');"),
        5000,
    );
    assert_eq!(
        site.sent("POST", "/api/v1/session/start"),
        [json!({"sandbox": "stream-a"})],
        "{dom}"
    );
    assert_eq!(
        site.sent("POST", "/api/v1/session/stream").len(),
        1,
        "{dom}"
    );
    assert!(dom.contains("data-ticket="), "{dom}");
}

#[test]
fn play_here_names_the_device_that_streams() {
    if !present() {
        return;
    }
    covers!("F-BRS-07", "F-BRS-05");
    let site = site_with(state());
    site.answer(
        "POST",
        "/api/v1/session/stream",
        409,
        json!({"error": {"code": "busy", "detail": "", "in_use_by": "tablet"}}),
    );
    let dom = open(
        &site,
        "stream-b",
        &format!("{PLAYER_BRIDGE} after(1500, '[data-action=\"session.play_here\"]');"),
        4000,
    );
    assert!(
        dom.contains("stream-b is in use by tablet. Disconnect there first."),
        "{dom}"
    );
    assert!(!dom.contains("data-ticket="), "{dom}");
}

/// "Play here" pressed on the running session, its ticket refused with `error`.
fn refused_here(error: Value) -> String {
    let site = site_with(state());
    site.answer(
        "POST",
        "/api/v1/session/stream",
        409,
        json!({ "error": error }),
    );
    open(
        &site,
        "stream-b",
        &format!("{PLAYER_BRIDGE} after(1500, '[data-action=\"session.play_here\"]');"),
        4000,
    )
}

#[test]
fn play_here_says_why_a_browser_cannot_join() {
    if !present() {
        return;
    }
    covers!("F-BRS-07", "F-BRS-05");
    let detail = format!(
        "stream-b streams to Moonlight or the podstage client; {}",
        podstage_core::ops::play::BROWSER_JOIN_REFUSED
    );
    let dom = refused_here(json!({"code": "busy", "detail": detail}));
    assert!(dom.contains("a browser cannot join that stream."), "{dom}");
    assert!(!dom.contains("is in use by"), "{dom}");
}

#[test]
fn play_here_says_a_held_stream_whose_device_is_unknown() {
    if !present() {
        return;
    }
    covers!("F-BRS-07", "F-BRS-05");
    let dom = refused_here(json!({"code": "busy", "detail": "", "in_use_by": ""}));
    assert!(
        dom.contains("stream-b is in use by another device. Disconnect there first."),
        "{dom}"
    );
}

#[test]
fn play_here_says_a_session_that_does_not_run() {
    if !present() {
        return;
    }
    covers!("F-BRS-07");
    let dom = refused_here(json!({"code": "not_running", "detail": "no session"}));
    assert!(
        dom.contains("stream-b does not run. Open it again."),
        "{dom}"
    );
}

#[test]
fn a_webview_that_cannot_play_says_why() {
    if !present() {
        return;
    }
    covers!("F-BRS-07", "F-AND-02");
    const WHY: &str = "This WebView cannot open the stream. Update Android System WebView.";
    let shown = |bridge: &str| {
        let site = site_with(state());
        open(&site, "stream-b", bridge, 4000)
    };
    let old = shown(
        "window.podstageAndroid = { postMessage: () => {}, canPlay: () => false, play: () => {} };",
    );
    assert!(old.contains(WHY), "{old}");
    assert!(!old.contains("session.play_here"), "{old}");
    for bridge in ["", BRIDGE, PLAYER_BRIDGE] {
        let dom = shown(bridge);
        assert!(!dom.contains(WHY), "{dom}");
    }
}

//! The Manage Session tab's stream, quality and notice lines, loaded in
//! headless Chromium over canned answers (`web_support`).

mod web_support;

#[path = "web_support/manage.rs"]
mod manage;

use manage::*;
use podstage_testkit::browser::{self, present};
use podstage_testkit::covers;
use serde_json::{Value, json};
use web_support::{Site, fixture};

fn streaming(change: impl FnOnce(&mut Value)) -> Site {
    let s = site();
    let mut state = state();
    state["host"]["up"] = json!(true);
    state["sessions"][0]["stream"] = json!({"state": "streaming", "device": "tablet",
        "since": 1, "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": "hevc"});
    state["sessions"][0]["quality"] = json!({"fps": 59.6, "bitrate_kbps": 20000.0,
        "encode_ms": 3.24, "round_trip_ms": 8.2, "loss_percent": 2.5, "hint": "network"});
    change(&mut state);
    s.answer("GET", "/api/v1/state", 200, state);
    s
}

#[test]
fn session_tab_shows_quality_and_hint() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(&streaming(|_| {}), "session", 3000);
    for (caption, expected) in [
        ("Device", "tablet"),
        ("Resolution", "1280x800"),
        ("Frame rate", "60 fps"),
        ("Codec", "HEVC"),
        ("Stream FPS", "60 fps"),
        ("Bitrate", "20.0 Mbit/s"),
        ("Encode time", "3.2 ms"),
        ("Round trip", "8 ms"),
        ("Loss", "2.5 %"),
    ] {
        assert_eq!(value(&dom, caption), Some(expected), "{caption}: {dom}");
    }
    assert!(dom.contains("Packets get lost on the way"), "{dom}");
    let dom = page(
        &streaming(|s| s["sessions"][0]["quality"]["hint"] = json!("host")),
        "session",
        3000,
    );
    assert!(dom.contains("The host encodes slower"), "{dom}");
}

#[test]
fn session_tab_shows_round_trip() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(&streaming(|_| {}), "session", 3000);
    assert_eq!(value(&dom, "Round trip"), Some("8 ms"), "{dom}");
    let dom = page(
        &streaming(|s| {
            s["sessions"][0]["quality"]["round_trip_ms"] = json!(null);
            s["sessions"][0]["quality"]["loss_percent"] = json!(null);
            s["sessions"][0]["quality"]["hint"] = json!(null);
        }),
        "session",
        3000,
    );
    assert_eq!(value(&dom, "Round trip"), None, "{dom}");
    assert!(!dom.contains("null"), "{dom}");
}

#[test]
fn session_tab_says_when_the_loss_is_not_measured() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let unmeasured = |s: &mut Value| {
        s["sessions"][0]["quality"]["loss_percent"] = json!(null);
        s["sessions"][0]["quality"]["hint"] = json!(null);
    };
    let dom = page(&streaming(unmeasured), "session", 3000);
    assert_eq!(value(&dom, "Loss"), Some("not measured"), "{dom}");
    let site = streaming(unmeasured);
    german(&site);
    let dom = page(&site, "session", 3000);
    assert_eq!(value(&dom, "Verlust"), Some("nicht gemessen"), "{dom}");
}

/// The shown session's own value while it runs (its streamer read it at
/// the start), the host's where none runs; a difference is named.
#[test]
fn session_tab_says_when_mouse_and_keyboard_are_off() {
    if !present() {
        return;
    }
    covers!("F-WEB-07", "F-SES-09");
    let until = "off until the session restarts";
    for (session, host, want) in [
        (Some(true), true, None),
        (Some(false), false, Some("off")),
        (Some(false), true, Some(until)),
        (Some(true), false, Some("on until the session restarts")),
        (None, false, Some("off")),
    ] {
        let site = streaming(|s| {
            match session {
                Some(on) => s["sessions"][0]["mouse_keyboard"] = json!(on),
                None => s["sessions"] = json!([]),
            }
            s["host"]["mouse_keyboard"] = json!(host);
        });
        let dom = page(&site, "session", 3000);
        let case = format!("{session:?} {host}");
        assert_eq!(value(&dom, "Mouse and keyboard"), want, "{case}: {dom}");
    }
    let site = streaming(|s| s["sessions"][0]["mouse_keyboard"] = json!(false));
    german(&site);
    let dom = page(&site, "session", 3000);
    let german_until = "aus bis zum Neustart der Session";
    assert_eq!(
        value(&dom, "Maus und Tastatur"),
        Some(german_until),
        "{dom}"
    );
}

#[test]
fn session_tab_shows_refused_and_saves_lines() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(
        &streaming(|s| {
            s["sessions"][0]["refused"] = json!([{"game": "example-game", "name": "Example Game",
                "holder": null, "at": 1}]);
            s["sessions"][0]["saves_elsewhere"] = json!([{"game": "demo-racer",
                "name": "Demo Racer", "holder": "stream-a", "at": 1}]);
        }),
        "session",
        3000,
    );
    assert!(dom.contains("Example Game is in use."), "{dom}");
    assert!(
        dom.contains("Demo Racer runs without save sync: its saves sync in stream-a."),
        "{dom}"
    );
    assert!(!dom.contains("null"), "{dom}");
}

#[test]
fn host_offline_line_shows() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(
        &streaming(|s| s["host"]["up"] = json!(false)),
        "session",
        3000,
    );
    let line = element(&dom, "class=\"warn m-host-down\"", "</p>");
    assert!(line.contains("The stream host is not running."), "{line}");
    assert!(!line.contains("hidden"), "{line}");
    let dom = page(&streaming(|_| {}), "session", 3000);
    let line = element(&dom, "class=\"warn m-host-down\"", "</p>");
    assert!(line.contains("hidden"), "{line}");
}

#[test]
fn session_tab_says_when_the_surface_is_not_measured() {
    if !present() {
        return;
    }
    covers!("F-WEB-07", "F-MON-04");
    let perf = |surface: &str, fps: Value| {
        let dom = page(
            &streaming(|s| {
                s["sessions"][0]["surface"] = json!(surface);
                s["sessions"][0]["perf"] = json!({"fps": fps, "samples": 0});
            }),
            "session",
            3000,
        );
        ["not measured", "no new frames", "30 fps<"].map(|text| dom.contains(text))
    };
    assert_eq!(perf("podstage", json!(null)), [true, false, false]);
    assert_eq!(perf("bigpicture", json!(null)), [false, true, false]);
    assert_eq!(perf("podstage", json!(30.0)), [false, false, true]);
}

/// stream-b follows its client: the host names the session's start mode, the
/// stream runs at the client's.
fn following(stream_mode: bool) -> Site {
    let s = site();
    let mut state = state();
    state["sandboxes"][1]["dynamic_resolution"] = json!(true);
    state["sandboxes"][1]["resolution"] = json!("1080p60");
    state["sessions"][0]["resolution"] = json!("1920x1080@60");
    if stream_mode {
        state["sessions"][0]["stream"] = json!({"state": "streaming", "device": "tablet",
            "since": 1799999000, "mode": {"width": 1280, "height": 800, "fps": 60},
            "codec": "hevc"});
    }
    s.answer("GET", "/api/v1/state", 200, state);
    let mut list = fixture(THREE, "sandboxes");
    list["sandboxes"][1]["dynamic_resolution"] = json!(true);
    list["sandboxes"][1]["resolution"] = json!("1080p60");
    s.answer("GET", "/api/v1/sandboxes", 200, list);
    s
}

/// The value beside `caption` in a label/value row, None for a hidden row.
fn value<'a>(dom: &'a str, caption: &str) -> Option<&'a str> {
    let at = dom
        .find(&format!(">{caption}</span>"))
        .unwrap_or_else(|| panic!("no row {caption}: {dom}"));
    let row = dom[..at].rfind("<div").expect("row");
    if dom[row..at]
        .split('>')
        .next()
        .expect("tag")
        .contains("hidden")
    {
        return None;
    }
    let rest = &dom[at + caption.len() + "></span>".len()..];
    let start = rest.find('>').expect("value") + 1;
    Some(&rest[start..start + rest[start..].find('<').expect("end")])
}

#[test]
fn session_tab_shows_the_streams_mode_as_resolution() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(&following(true), "session", 3000);
    assert_eq!(value(&dom, "Resolution"), Some("1280x800"), "{dom}");
    assert_eq!(value(&dom, "Frame rate"), Some("60 fps"), "{dom}");
    assert!(!dom.contains("1920x1080"), "{dom}");

    let dom = page(&following(false), "session", 3000);
    assert_eq!(
        value(&dom, "Resolution"),
        Some("follows the device, otherwise 1080p60"),
        "{dom}"
    );
    assert_eq!(value(&dom, "Frame rate"), None, "{dom}");
}

#[test]
fn play_shows_the_streams_mode_as_resolution() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let play = "localStorage.setItem('podstage.mode', 'play');";
    let s = following(true);
    s.script(play);
    let dom = s.dom("/", 3000);
    assert!(dom.contains("1280x800 at 60 fps"), "tile: {dom}");

    s.script(&format!(
        "{play} after(500, '[data-key=\"tile:stream-b\"]');"
    ));
    let dom = s.dom("/", 4000);
    assert!(dom.contains("1280x800 at 60 fps"), "session: {dom}");
}

// -- tabs -----------------------------------------------------------------

/// The tabs in order as `(text, selected, disabled)`; "+" is the last.
fn tabs(dom: &str) -> Vec<(String, bool, bool)> {
    dom.match_indices("role=\"tab\"")
        .map(|(at, _)| {
            let start = dom[..at].rfind('<').expect("tag");
            let end = at + dom[at..].find("</button>").expect("end");
            let button = &dom[start..end];
            let (tag, text) = button.rsplit_once('>').expect("text");
            (
                text.to_owned(),
                tag.contains("aria-selected=\"true\""),
                tag.contains("disabled"),
            )
        })
        .collect()
}

fn names(dom: &str) -> Vec<String> {
    tabs(dom).into_iter().map(|t| t.0).collect()
}

/// The Session page over `state` with `stored` as the remembered sandbox.
fn tabbed(state: Value, stored: Option<&str>) -> String {
    let s = site();
    s.answer("GET", "/api/v1/state", 200, state);
    if let Some(name) = stored {
        script(
            &s,
            &format!("localStorage.setItem('podstage.manage.sandbox', '{name}');"),
        );
    }
    page(&s, "session", 3000)
}

/// stream-b and stream-c run.
fn two() -> Value {
    let mut state = state();
    let mut second = state["sessions"][0].clone();
    second["sandbox"] = json!("stream-c");
    state["sessions"]
        .as_array_mut()
        .expect("array")
        .push(second);
    state["limits"] = json!({"max_sessions": 3, "running": 2});
    state
}

#[test]
fn the_standard_tab_comes_first_and_plus_last() {
    if !present() {
        return;
    }
    covers!("F-UI-02", "F-WEB-07");
    let mut idle = idle_state();
    idle["limits"] = json!({"max_sessions": 2, "running": 0});
    for (case, state, stored, expected, selected) in [
        ("no session", idle, None, vec!["stream-a", "+"], 0),
        ("standard runs", state(), None, vec!["stream-b", "+"], 0),
        (
            "standard and another",
            two(),
            None,
            vec!["stream-b", "stream-c", "+"],
            0,
        ),
        (
            "only another",
            state(),
            Some("stream-a"),
            vec!["stream-a", "stream-b", "+"],
            0,
        ),
    ] {
        let dom = tabbed(state, stored);
        assert_eq!(names(&dom), expected, "{case}: {dom}");
        let marked: Vec<bool> = tabs(&dom).iter().map(|t| t.1).collect();
        assert!(
            marked[selected] && marked.iter().filter(|m| **m).count() == 1,
            "{case}: {dom}"
        );
        assert!(dom.contains(">Sessions</h1>"), "{case}: {dom}");
        assert!(dom.contains("aria-label=\"New session\""), "{case}: {dom}");
    }
    let dom = tabbed(state(), Some("stream-a"));
    assert!(dom.contains("stopped"), "{dom}");
}

#[test]
fn an_older_versions_session_says_how_to_stop_it() {
    if !present() {
        return;
    }
    covers!("F-UI-02", "F-WEB-07");
    let mut state = two();
    let mut foreign = state["sessions"][0].clone();
    foreign["foreign"] = json!(true);
    foreign["sandbox"] = json!(null);
    foreign["container"] = json!("podstage-runtime");
    state["sessions"]
        .as_array_mut()
        .expect("array")
        .push(foreign);
    let dom = tabbed(state, None);
    assert_eq!(names(&dom), ["stream-b", "stream-c", "+"], "{dom}");
    assert!(dom.contains("podman stop podstage-runtime"), "{dom}");
}

#[test]
fn plus_is_disabled_at_the_session_limit_with_the_reason() {
    if !present() {
        return;
    }
    covers!("F-UI-02", "F-WEB-07");
    let reason = "title=\"The limit of sessions at once is reached. Stop one first.\"";
    let mut full = two();
    full["limits"] = json!({"max_sessions": 2, "running": 2});
    let dom = tabbed(full, None);
    assert!(tabs(&dom).last().expect("plus").2, "{dom}");
    assert!(
        element(&dom, "aria-label=\"New session\"", "</button>").contains(reason),
        "{dom}"
    );
    let dom = tabbed(two(), None);
    assert!(!tabs(&dom).last().expect("plus").2, "{dom}");
    assert!(!dom.contains(reason), "{dom}");
}

#[test]
fn plus_starts_another_sandbox_and_keeps_the_standard_tab() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-02", "R-UI-06");
    let s = site();
    s.answer(
        "POST",
        "/api/v1/session/check",
        200,
        json!({"blockers": []}),
    );
    let page = browser.page();
    page.goto(&s.url("/#session"));
    page.wait_for("[data-action=\"session.new\"]");
    let texts = "[...document.querySelectorAll('[role=tab]')].map((n) => n.textContent).join()";
    let options = "[...document.querySelector('[data-action=\"session.pick\"]').options].map((o) => o.value).join()";
    let focused = "document.activeElement.dataset.key";
    let picked = "document.querySelector('[data-action=\"session.pick\"]').value";

    page.click("session.new");
    page.wait_until(&format!("{options} === 'stream-a,stream-c'"));
    assert_eq!(page.eval(texts), "stream-b,+");
    assert_eq!(page.eval(focused), "tab:+");
    page.fill("[data-action=\"session.pick\"]", "stream-c");
    assert_eq!(page.eval(picked), "stream-c");
    assert_eq!(page.eval(texts), "stream-b,+");

    page.click_on("[data-key=\"tab:stream-b\"]");
    assert_eq!(page.eval(focused), "tab:stream-b");
    assert_eq!(page.eval(picked), "stream-b");
    // The first tab's sandbox list is today's: choosing there moves the tab.
    page.fill("[data-action=\"session.pick\"]", "stream-a");
    page.wait_until(&format!("{texts} === 'stream-a,stream-b,+'"));
    assert_eq!(
        page.eval("localStorage.getItem('podstage.manage.sandbox')"),
        "stream-a"
    );
}

/// The tray opens `#session:<sandbox>`: that session's tab is shown, once,
/// and the stored standard sandbox stays.
#[test]
fn a_session_link_shows_that_tab_and_keeps_the_standard() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-02", "F-WEB-07");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, two());
    s.script("localStorage.setItem('podstage.manage.sandbox', 'stream-b');");
    let page = browser.page();
    page.goto(&s.url("/#session:stream-c"));
    page.wait_for("[data-key=\"tab:stream-c\"][aria-selected=\"true\"]");
    assert_eq!(
        page.eval("localStorage.getItem('podstage.manage.sandbox')"),
        "stream-b"
    );
    assert_eq!(
        page.eval("[...document.querySelectorAll('[role=tab]')].map((n) => n.textContent).join()"),
        "stream-b,stream-c,+"
    );
    // Consumed: the next load shows the standard tab again.
    assert_eq!(
        page.eval("String(sessionStorage.getItem('podstage.manage.show'))"),
        "null"
    );
}

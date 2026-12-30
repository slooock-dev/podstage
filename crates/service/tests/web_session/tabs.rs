//! The tab row of the Sessions page: its tabs, "+", focus and links.

use podstage_testkit::browser::{self, present};
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::manage::*;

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

/// The Sessions page over `state` with `stored` as the remembered sandbox.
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
    assert_eq!(
        shown_reason(&dom),
        Some("The limit of sessions at once is reached. Stop one first."),
        "{dom}"
    );
    let dom = tabbed(two(), None);
    assert!(!tabs(&dom).last().expect("plus").2, "{dom}");
    assert!(!dom.contains(reason), "{dom}");
    assert_eq!(shown_reason(&dom), None, "{dom}");
}

/// The text under the tab row, None while it is hidden.
fn shown_reason(dom: &str) -> Option<&str> {
    element(dom, "m-tabs-reason", "</p>")
        .split("<span")
        .skip(1)
        .find_map(|span| {
            let (open, text) = span.split_once('>').expect("text");
            (!open.contains("m-unshown")).then(|| text.split('<').next().unwrap_or(text))
        })
}

#[test]
fn plus_is_disabled_without_a_free_sandbox_with_the_reason() {
    if !present() {
        return;
    }
    covers!("F-UI-02", "F-WEB-07");
    let mut all = two();
    let mut third = all["sessions"][0].clone();
    third["sandbox"] = json!("stream-a");
    all["sessions"].as_array_mut().expect("array").push(third);
    all["limits"] = json!({"max_sessions": 5, "running": 3});
    let dom = tabbed(all, None);
    assert!(tabs(&dom).last().expect("plus").2, "{dom}");
    assert_eq!(
        shown_reason(&dom),
        Some("No other sandbox is free."),
        "{dom}"
    );
}

const FOCUSED: &str = "String(document.activeElement.dataset.key)";
const TEXTS: &str = "[...document.querySelectorAll('[role=tab]')].map((n) => n.textContent).join()";

/// A session stopped or started elsewhere never leaves the focus on the body
/// or on a disabled "+": gamepad and keyboard keep their place.
#[test]
fn a_change_of_tabs_keeps_the_focus_in_the_row() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-02", "F-WEB-07");
    let limited = |max: u32, mut state: Value| {
        let running = state["sessions"].as_array().expect("array").len();
        state["limits"] = json!({"max_sessions": max, "running": running});
        state
    };
    // (limit, before, focused, after, tabs after, focus after)
    for (case, max, before, focused, after, texts, want) in [
        (
            "\"+\" is enabled by the stop",
            2,
            two(),
            "tab:stream-c",
            state(),
            "stream-b,+",
            "tab:+",
        ),
        (
            "\"+\" stays disabled",
            1,
            two(),
            "tab:stream-c",
            state(),
            "stream-b,+",
            "tab:stream-b",
        ),
        (
            "the focused \"+\" gets disabled",
            2,
            state(),
            "tab:+",
            two(),
            "stream-b,stream-c,+",
            "tab:stream-c",
        ),
    ] {
        let s = site();
        s.answer("GET", "/api/v1/state", 200, limited(max, before));
        let page = browser.page();
        page.goto(&s.url("/#session"));
        page.wait_for(&format!("[data-key=\"{focused}\"]:not(:disabled)"));
        page.eval(&format!(
            "document.querySelector('[data-key=\"{focused}\"]').focus()"
        ));
        assert_eq!(page.eval(FOCUSED), focused, "{case}");
        s.answer("GET", "/api/v1/state", 200, limited(max, after));
        page.wait_until(&format!(
            "{TEXTS} === '{texts}' && ({FOCUSED}) === '{want}'"
        ));
    }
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

/// The idle host with one session counted against a limit of `max`, so that
/// only "+" and its reason differ between two limits.
fn idle_with_limit(max: u32) -> Value {
    let mut state = idle_state();
    state["limits"] = json!({"max_sessions": max, "running": 1});
    state
}

const PLUS_DISABLED: &str = "document.querySelector('[data-key=\\\"tab:+\\\"]').disabled";

#[test]
fn the_reason_of_plus_moves_nothing_on_a_narrow_window() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-02", "F-WEB-07");
    let top = "Math.round(document.querySelector('[data-action=\\\"session.start\\\"]')\
        .getBoundingClientRect().top)";
    for language in ["en", "de"] {
        let s = site();
        if language == "de" {
            german(&s);
        }
        s.answer("GET", "/api/v1/state", 200, idle_with_limit(3));
        let page = browser.page();
        page.resize(360, 800);
        page.goto(&s.url("/#session"));
        page.wait_for("[data-action=\"session.start\"]");
        page.wait_until(&format!("!{PLUS_DISABLED} && {top} > 0"));
        let before = page.eval(top);
        for (max, disabled) in [(1, true), (3, false)] {
            s.answer("GET", "/api/v1/state", 200, idle_with_limit(max));
            page.wait_until(&format!("{PLUS_DISABLED} === {disabled}"));
            assert_eq!(page.eval(top), before, "{language}, limit {max}");
        }
    }
}

#[test]
fn a_poll_that_disables_the_focused_plus_does_not_scroll() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-02", "F-WEB-07");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, idle_with_limit(3));
    let page = browser.page();
    page.resize(360, 400);
    page.goto(&s.url("/#session"));
    page.wait_for("[data-key=\"tab:+\"]:not(:disabled)");
    page.eval("document.querySelector('[data-key=\"tab:+\"]').focus()");
    page.eval("window.scrollTo(0, 100000)");
    let scrolled = page.eval("Math.round(window.scrollY)");
    assert!(scrolled.as_u64() > Some(200), "{scrolled}");
    s.answer("GET", "/api/v1/state", 200, idle_with_limit(1));
    page.wait_until(&format!(
        "{PLUS_DISABLED} && ({FOCUSED}) === 'tab:stream-a'"
    ));
    assert_eq!(page.eval("Math.round(window.scrollY)"), scrolled);
}

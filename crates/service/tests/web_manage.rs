//! The Manage pages (Session, Sandboxes, Logs, Devices) and their shell,
//! loaded in headless Chromium over canned answers (`web_support`).

use std::time::{Duration, Instant};

use podstage_testkit::browser::{self, present};
use podstage_testkit::covers;
use serde_json::json;

use crate::manage::*;
use crate::web_support::{Site, fixture};

// -- shell ----------------------------------------------------------------

#[test]
fn the_sidebar_lists_the_pages_and_quit_is_for_the_local_session() {
    if !present() {
        return;
    }
    covers!("F-UI-01", "F-UI-12");
    let s = site();
    let dom = page(&s, "session", 3000);
    for name in ["session", "sandboxes", "games", "setup", "logs", "devices"] {
        assert!(
            dom.contains(&format!("data-page=\"{name}\"")),
            "{name}: {dom}"
        );
    }
    assert!(has_action(&dom, "session.quit"), "{dom}");

    let s = site();
    s.answer("GET", "/api/v1/state", 200, device_state());
    let dom = page(&s, "session", 3000);
    assert!(!has_action(&dom, "session.quit"), "{dom}");
}

#[test]
fn the_quit_address_asks_and_stops_the_sessions() {
    if !present() {
        return;
    }
    covers!("F-UI-12", "R-UI-09");
    let s = site();
    s.answer("POST", "/api/v1/service/quit", 200, json!({}));
    script(
        &s,
        "setTimeout(() => { document.body.dataset.focus = document.activeElement.textContent; }, 900);
         after(1200, '.m-dialog [data-key=\"quit-stop\"]');",
    );
    let dom = page(&s, "quit", 4000);
    assert_eq!(
        s.sent("POST", "/api/v1/service/quit"),
        [json!({"stop_sessions": true})]
    );
    assert!(dom.contains("data-focus=\"Cancel\""), "{dom}");
    assert!(dom.contains("podstage has quit."), "{dom}");
}

#[test]
fn a_failing_check_opens_setup_once() {
    if !present() {
        return;
    }
    covers!("T-UI-04");
    let s = site();
    s.script("");
    let dom = s.dom("/", 3000);
    assert!(
        element(&dom, "data-page=\"setup\"", ">").contains("aria-current=\"page\""),
        "{dom}"
    );
}

/// The canned host whose doctor has not run yet and takes two polls, so a
/// person can act before the first run answers. The check it ends with
/// fails.
fn slow_doctor() -> Site {
    let s = site();
    s.answer_queue(
        "GET",
        "/api/v1/doctor",
        vec![
            (404, json!({"error": {"code": "not_found", "detail": ""}})),
            (200, fixture(THREE, "doctor")),
        ],
    );
    s.answer("POST", "/api/v1/doctor", 202, started());
    let mut running = job(json!(null));
    running["state"] = json!("running");
    s.answer_queue(
        "GET",
        "/api/v1/jobs/j1",
        vec![
            (200, running.clone()),
            (200, running),
            (200, job(json!(null))),
        ],
    );
    let mut state = state();
    state["hint"] = json!(true);
    s.answer("GET", "/api/v1/state", 200, state);
    s
}

#[test]
fn the_first_run_jump_leaves_a_person_who_navigated_alone() {
    if !present() {
        return;
    }
    covers!("T-UI-04", "F-WEB-01");
    let on_setup = |dom: &str| dom.contains("data-page=\"setup\" aria-current=\"page\"");
    // Without an action the slow answer still opens Setup: the cases below
    // act before the jump.
    let s = slow_doctor();
    s.script("");
    let dom = s.dom("/", 7000);
    assert!(on_setup(&dom), "{dom}");

    let switch = "after(700, '#mode-switch');";
    let cases = [
        ("to Play", switch.to_owned(), "play"),
        (
            "to Play and back",
            format!("{switch} after(900, '#mode-switch');"),
            "manage",
        ),
        (
            "by hash",
            "setTimeout(() => { location.hash = '#elsewhere'; }, 700);".to_owned(),
            "manage",
        ),
        (
            "by a link",
            "document.addEventListener('click', (e) => e.preventDefault());
             after(700, '#hint a');"
                .to_owned(),
            "manage",
        ),
        (
            "by the shown page's button",
            "after(700, '[data-page=\\\"session\\\"]');".to_owned(),
            "manage",
        ),
        ("with a dialog open", click(700, "session.quit"), "manage"),
    ];
    for (case, steps, mode) in cases {
        let s = slow_doctor();
        s.script(&steps);
        let dom = s.dom("/", 7000);
        assert!(!on_setup(&dom), "{case}: {dom}");
        assert!(
            dom.contains(&format!("data-mode=\"{mode}\"")),
            "{case}: {dom}"
        );
    }
}

// -- render errors --------------------------------------------------------

#[test]
fn a_page_that_fails_to_render_says_so_in_the_console_too() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-01");
    // What each page's poll catches: a read of the list, and the drawing
    // after it, which only the poll loop catches.
    for (name, path, body) in [
        ("sandboxes", "/api/v1/sandboxes", json!({"sandboxes": null})),
        (
            "sandboxes",
            "/api/v1/sandboxes",
            json!({"sandboxes": [{"name": "stream-a"}]}),
        ),
        ("games", "/api/v1/games", json!({"games": null})),
    ] {
        let s = site();
        s.answer_partial("GET", path, 200, body.clone());
        let page = browser.page();
        page.goto(&s.url(&format!("/#{name}")));
        page.wait_for("#manage .m-content > *");
        let logged = || {
            page.console_errors()
                .iter()
                .any(|e| e.contains("TypeError"))
        };
        let until = podstage_testkit::wait::deadline();
        while !logged() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(logged(), "{name} {body}: {:?}", page.console_errors());
    }
}

// -- session --------------------------------------------------------------

#[test]
fn the_start_dialog_is_built_from_the_blockers_answers() {
    if !present() {
        return;
    }
    covers!("F-UI-03", "F-WEB-07", "F-UI-02");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, idle_state());
    s.answer(
        "POST",
        "/api/v1/session/check",
        200,
        json!({"blockers": [{"code": "host_lock", "detail": "A game runs.", "answers": ["force"]}]}),
    );
    script(
        &s,
        &format!(
            "{} {}",
            click(700, "session.start"),
            click(1400, "session.answer_force")
        ),
    );
    let dom = page(&s, "session", 4000);
    let sent = s.sent("POST", "/api/v1/session/check");
    assert_eq!(sent[0], json!({"sandbox": "stream-a"}), "{dom}");
    assert_eq!(
        sent[1],
        json!({"sandbox": "stream-a", "force": true}),
        "{dom}"
    );
}

#[test]
fn a_resolution_is_chosen_from_the_blocker_and_the_start_is_sent() {
    if !present() {
        return;
    }
    covers!("F-UI-03");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, idle_state());
    s.answer_queue(
        "POST",
        "/api/v1/session/check",
        vec![
            (
                200,
                json!({"blockers": [{"code": "resolution_needed", "detail": "",
                "answers": ["resolution"], "choices": ["1280x800", "1920x1080"]}]}),
            ),
            (200, json!({"blockers": []})),
        ],
    );
    s.answer("POST", "/api/v1/session/start", 202, started());
    job_of(
        &s,
        json!({"sandbox": "stream-a", "container": "c", "since": 1}),
    );
    script(
        &s,
        &format!(
            "{} after(1400, '.m-dialog [data-key=\"resolution-1920x1080\"]');",
            click(700, "session.start")
        ),
    );
    page(&s, "session", 4000);
    assert_eq!(
        s.sent("POST", "/api/v1/session/start"),
        [json!({"sandbox": "stream-a", "resolution": "1920x1080"})]
    );
}

#[test]
fn a_blocker_without_answer_ends_the_start_with_its_sentence() {
    if !present() {
        return;
    }
    covers!("F-UI-02", "F-UI-03");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, idle_state());
    s.answer(
        "POST",
        "/api/v1/session/check",
        200,
        json!({"blockers": [{"code": "image_missing", "detail": "x", "answers": []}]}),
    );
    script(&s, &click(700, "session.start"));
    let dom = page(&s, "session", 4000);
    assert!(
        dom.contains("The streaming image is missing or outdated."),
        "{dom}"
    );
    assert!(s.sent("POST", "/api/v1/session/start").is_empty());
}

#[test]
fn a_running_session_is_stopped_with_the_start_it_saw_and_its_surface_is_locked() {
    if !present() {
        return;
    }
    covers!("F-UI-02", "R-UI-06");
    let s = site();
    s.answer("POST", "/api/v1/session/stop", 202, started());
    job_of(&s, json!({"sandbox": "stream-b", "stopped": true}));
    script(
        &s,
        &format!(
            "localStorage.setItem('podstage.manage.sandbox', 'stream-b'); {}",
            click(900, "session.stop")
        ),
    );
    let dom = page(&s, "session", 4000);
    assert_eq!(
        s.sent("POST", "/api/v1/session/stop"),
        [json!({"sandbox": "stream-b", "since": 1799999000})]
    );
    assert!(
        element(&dom, "data-action=\"session.surface\"", ">").contains("disabled"),
        "{dom}"
    );
    assert!(dom.contains("Example Game"), "{dom}");
    assert!(dom.contains("60 fps"), "{dom}");
}

#[test]
fn the_session_settings_save_on_change() {
    if !present() {
        return;
    }
    covers!("R-UI-10", "F-WEB-07");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, idle_state());
    s.answer(
        "PATCH",
        "/api/v1/sandboxes/stream-a",
        200,
        fixture(THREE, "sandboxes")["sandboxes"][0].clone(),
    );
    script(
        &s,
        "setTimeout(() => {
           const set = (a, v) => { const n = document.querySelector('[data-action=\"' + a + '\"]');
             n.value = v; n.dispatchEvent(new Event('change')); };
           set('session.preview_interval', '10'); set('session.fec_percent', '30');
           set('session.disconnect_grace', '5');
         }, 900);
         setTimeout(() => document.querySelector('[data-action=\"session.fec_percent\"]')
           .dispatchEvent(new WheelEvent('wheel', { deltaY: -100, bubbles: true })), 1500);",
    );
    page(&s, "session", 4000);
    // The three go out side by side: their order of arrival is free.
    let sent = s.sent("PATCH", "/api/v1/sandboxes/stream-a");
    assert_eq!(sent.len(), 3, "{sent:?}");
    for body in [
        json!({"preview_interval_s": 10}),
        json!({"fec_percent": 30}),
        json!({"disconnect_grace_min": 5}),
    ] {
        assert!(sent.contains(&body), "{body}: {sent:?}");
    }
}

#[test]
fn each_answer_goes_out_with_the_start() {
    if !present() {
        return;
    }
    covers!("F-UI-03", "F-SES-08");
    for (answer, button, field, value) in [
        (
            "close_sandbox_steam",
            "session.answer_close_sandbox_steam",
            "close_sandbox_steam",
            json!(true),
        ),
        (
            "confirm_desktop_steam",
            "session.answer_close_desktop_steam",
            "confirm_desktop_steam",
            json!(true),
        ),
        (
            "always_close_desktop_steam",
            "session.answer_always_close_desktop_steam",
            "always_close_desktop_steam",
            json!(true),
        ),
        (
            "leave_out_taken_over",
            "session.answer_leave_out",
            "leave_out_taken_over",
            json!(true),
        ),
        (
            "resolution",
            "session.answer_resolution",
            "resolution",
            json!("1280x800"),
        ),
    ] {
        let s = site();
        s.answer("GET", "/api/v1/state", 200, idle_state());
        s.answer_queue(
            "POST",
            "/api/v1/session/check",
            vec![
                (
                    200,
                    json!({"blockers": [{"code": "host_lock", "detail": "x",
                        "answers": [answer], "choices": ["1280x800"]}]}),
                ),
                (200, json!({"blockers": []})),
            ],
        );
        s.answer("POST", "/api/v1/session/start", 202, started());
        job_of(
            &s,
            json!({"sandbox": "stream-a", "container": "c", "since": 1}),
        );
        script(
            &s,
            &format!("{} {}", click(700, "session.start"), click(1700, button)),
        );
        let dom = page(&s, "session", 4000);
        let mut body = json!({"sandbox": "stream-a"});
        body[field] = value;
        assert_eq!(
            s.sent("POST", "/api/v1/session/start"),
            [body],
            "{answer}: {dom}"
        );
    }
}

// -- logs and devices -----------------------------------------------------

#[test]
fn the_logs_follow_the_chosen_sandbox() {
    if !present() {
        return;
    }
    covers!("F-WEB-11", "F-UI-10");
    let mut two = state();
    let mut second = two["sessions"][0].clone();
    second["sandbox"] = json!("stream-c");
    two["sessions"].as_array_mut().expect("array").push(second);
    let s = site();
    s.answer("GET", "/api/v1/state", 200, two);
    script(
        &s,
        "setTimeout(() => { const n = document.querySelector('[data-action=\"logs.session\"]');
           n.value = 'stream-c'; n.dispatchEvent(new Event('change')); }, 900);",
    );
    let dom = page(&s, "logs", 6000);
    assert!(
        has_action(&dom, "logs.pause") && has_action(&dom, "logs.clear"),
        "{dom}"
    );
    assert!(
        s.requests()
            .iter()
            .any(|(_, p, _)| p.starts_with("/api/v1/logs?") && p.contains("sandbox=stream-c")),
        "{:?}",
        s.requests()
    );
}

#[test]
fn times_take_the_format_of_the_browsers_language() {
    if !present() {
        return;
    }
    covers!("F-WEB-11");
    let s = site();
    let line = json!({"sandbox": "stream-a", "t": "2027-01-15T13:05:06.007+00:00", "msg": "hello"});
    s.answer(
        "GET",
        "/api/v1/logs",
        200,
        json!({"lines": [line], "cursor": "1"}),
    );
    script(
        &s,
        "Object.defineProperty(navigator, 'language', { value: 'de-DE' });",
    );
    let dom = page(&s, "logs", 6000);
    assert!(dom.contains(":05:06,007</span>"), "{dom}");
}

#[test]
fn a_device_is_renamed_and_no_client_is_offered() {
    if !present() {
        return;
    }
    covers!("F-WEB-12", "F-UI-11");
    let s = site();
    s.answer(
        "PATCH",
        "/api/v1/auth/devices/d1",
        200,
        json!({"id": "d1", "name": "steamdeck", "created": 1, "kind": "web", "last_seen": null,
            "sandboxes": null, "right": "play"}),
    );
    script(
        &s,
        &format!(
            "{} setTimeout(() => {{ const n = document.querySelector('.m-dialog input[type=text]');
               n.value = 'steamdeck'; document.querySelector('.m-dialog button[type=submit]').click(); }}, 1600);",
            click(900, "devices.rename")
        ),
    );
    let dom = page(&s, "devices", 4000);
    assert_eq!(
        s.sent("PATCH", "/api/v1/auth/devices/d1"),
        [json!({"name": "steamdeck"})]
    );
    for gone in ["install.sh", "/client", "curl"] {
        assert!(!dom.contains(gone), "{gone}: {dom}");
    }
    assert!(has_action(&dom, "devices.invite"), "{dom}");
}

#[test]
fn a_request_is_denied() {
    if !present() {
        return;
    }
    covers!("F-UI-11", "F-AUT-04");
    let s = site();
    s.answer_queue(
        "GET",
        "/api/v1/auth/requests",
        vec![
            (
                200,
                json!({"enabled": true, "requests": [{"id": "r1", "name": "tablet",
                    "address": "192.0.2.60", "created": 1800000000, "check": 42}]}),
            ),
            (200, json!({"enabled": true, "requests": []})),
        ],
    );
    s.answer("POST", "/api/v1/auth/requests/r1/deny", 200, json!({}));
    script(&s, &click(900, "devices.deny"));
    let dom = page(&s, "devices", 4000);
    assert_eq!(
        s.sent("POST", "/api/v1/auth/requests/r1/deny"),
        [json!({})],
        "{dom}"
    );
    assert!(!has_action(&dom, "devices.deny"), "{dom}");
}

//! The preflight card of Setup in headless Chromium: problems first, the
//! passed checks folded, long details closed, reached by keys.

use podstage_testkit::browser::{self, Page};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::Site;

const LONG: &str = "the owner rule is not installed, so a controller that a client plugs in \
    stays with root and no game sees it";

fn check(id: &str, group: &str, status: &str, detail: &str) -> Value {
    json!({"id": id, "group": group, "name": id, "status": status, "detail": detail,
        "fix": null, "fix_root": false, "fix_all": false, "fix_by_hand": false})
}

fn report(checks: Vec<Value>) -> Site {
    let s = site();
    s.answer(
        "GET",
        "/api/v1/doctor",
        200,
        json!({"checks": checks, "finished": 1800000000}),
    );
    s
}

fn mixed_checks() -> Vec<Value> {
    let mut udev = check("udev", "streaming", "fail", LONG);
    udev["fix"] = json!("udev_rules");
    udev["fix_root"] = json!(true);
    // A note with a fix: its button must never be folded away.
    let mut ntsync = check("ntsync", "host", "info", "no ntsync in this kernel");
    ntsync["fix"] = json!("ntsync_load");
    vec![
        check("podman", "host", "ok", "podman 5.3 rootless"),
        check("image", "host", "warn", "image is older than its sources"),
        ntsync,
        udev,
        check("discovery", "web", "ok", "avahi-daemon is running"),
    ]
}

fn mixed() -> Site {
    report(mixed_checks())
}

/// The ids of the check rows that are shown, in page order.
const ROWS: &str = "[...document.querySelectorAll('[data-check]')]
    .filter((n) => !n.closest('[hidden]')).map((n) => n.dataset.check)";

const FOLD: &str = "[data-fold=\"passed\"]";

/// Walks down from Re-check until `selector` has the focus, then Enter.
fn open_by_keys(page: &Page<'_>, selector: &str) {
    page.eval("document.querySelector('[data-action=\"setup.recheck\"]').focus()");
    let at = format!("document.activeElement.matches('{selector}')");
    for _ in 0..12 {
        if page.eval(&at) == json!(true) {
            page.press("Enter");
            return;
        }
        page.press("ArrowDown");
    }
    panic!("no way down to {selector}");
}

#[test]
fn problems_stand_first_and_the_passed_checks_fold() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-10", "F-WEB-13", "F-UI-09");
    let s = mixed();
    let page = browser.page();
    page.goto(&s.url("/#setup"));
    page.wait_for(FOLD);
    assert_eq!(page.eval(ROWS), json!(["udev", "image", "ntsync"]));
    page.wait_for("[data-check=\"ntsync\"] [data-action=\"setup.fix\"]");
    assert_eq!(
        page.eval(
            "Boolean(document.querySelector('[data-check=\"ntsync\"] [data-action=\"setup.fix\"]')
               .closest('[hidden]'))"
        ),
        false
    );
    assert_eq!(page.text(FOLD), "2 checks passed");
    open_by_keys(&page, FOLD);
    assert_eq!(
        page.eval(ROWS),
        json!(["udev", "image", "ntsync", "podman", "discovery"])
    );
    // A new report keeps the fold open.
    s.answer("POST", "/api/v1/doctor", 202, started());
    job_of(
        &s,
        json!({"checks": [check("podman", "host", "ok", "podman 5.3 rootless")],
            "finished": 1800000001}),
    );
    page.click("setup.recheck");
    page.wait_until("document.querySelector('[data-check=\"udev\"]') === null");
    assert_eq!(page.eval(ROWS), json!(["podman"]));
}

#[test]
fn a_long_detail_opens_on_demand() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-10", "F-WEB-13", "F-UI-09");
    let s = mixed();
    let page = browser.page();
    page.goto(&s.url("/#setup"));
    page.wait_for(FOLD);
    let shown = "[...document.querySelectorAll('.m-check-detail')]
        .filter((n) => !n.closest('[hidden]')).map((n) => n.textContent)";
    // Short details stand in their row.
    assert_eq!(
        page.eval(shown),
        json!([
            "image is older than its sources",
            "no ntsync in this kernel"
        ])
    );
    let opener = "[data-check=\"udev\"] [data-fold=\"detail\"]";
    assert_eq!(
        page.eval(&format!(
            "document.querySelector('{opener}').getAttribute('aria-expanded')"
        )),
        "false"
    );
    let named = |attr: &str| {
        page.eval(&format!(
            "document.getElementById(document.querySelector('{opener}')
               .getAttribute('{attr}'))?.textContent"
        ))
    };
    assert_eq!(named("aria-describedby"), "udev");
    assert_eq!(named("aria-controls"), LONG);
    open_by_keys(&page, "[data-fold=\"detail\"]");
    assert_eq!(page.eval(shown)[0], LONG);
    page.press("Enter");
    assert_eq!(page.eval(shown)[0], "image is older than its sources");
}

#[test]
fn an_opened_detail_stays_open_over_a_new_report() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-10", "F-UI-09");
    let s = mixed();
    let page = browser.page();
    page.goto(&s.url("/#setup"));
    let opener = "[data-check=\"udev\"] [data-fold=\"detail\"]";
    let expanded = format!("document.querySelector('{opener}').getAttribute('aria-expanded')");
    page.click_on(opener);
    assert_eq!(page.eval(&expanded), "true");
    let mut checks = mixed_checks();
    checks[1]["detail"] = json!("image is up to date again");
    s.answer("POST", "/api/v1/doctor", 202, started());
    job_of(&s, json!({"checks": checks, "finished": 1800000001}));
    page.click("setup.recheck");
    page.wait_until("document.body.textContent.includes('image is up to date again')");
    assert_eq!(page.eval(&expanded), "true");
    assert_eq!(
        page.eval(
            "[...document.querySelectorAll('[data-check=\"udev\"] .m-check-detail')]
               .map((n) => n.hidden)"
        ),
        json!([false])
    );
}

#[test]
fn up_and_down_walk_the_lines_of_the_checks_card() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-13", "F-UI-09");
    let s = mixed();
    let page = browser.page();
    page.goto(&s.url("/#setup"));
    page.wait_for(FOLD);
    page.eval("document.querySelector('[data-action=\"setup.recheck\"]').focus()");
    let focused = "(() => { const n = document.activeElement;
        const row = n.closest('[data-check]');
        const name = n.dataset.action || n.dataset.fold;
        return row ? `${row.dataset.check} ${name}` : name; })()";
    // Each line's first control, none skipped.
    let lines = [
        "udev detail",
        "ntsync setup.fix",
        "passed",
        "setup.image_build",
    ];
    for line in lines {
        page.press("ArrowDown");
        assert_eq!(page.eval(focused), line);
    }
    for line in lines.iter().rev().skip(1).chain(&["setup.recheck"]) {
        page.press("ArrowUp");
        assert_eq!(page.eval(focused), *line);
    }
    // Left and Right stay with the line.
    page.press("ArrowDown");
    page.press("ArrowRight");
    assert_eq!(page.eval(focused), "udev setup.fix_show");
    page.press("ArrowDown");
    assert_eq!(page.eval(focused), "ntsync setup.fix");
}

#[test]
fn all_passed_shows_all_set_and_the_folded_line() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-10", "F-UI-09");
    let s = report(vec![check("podman", "host", "ok", "podman 5.3 rootless")]);
    let page = browser.page();
    page.goto(&s.url("/#setup"));
    page.wait_for(FOLD);
    assert_eq!(page.text(FOLD), "1 check passed");
    assert_eq!(page.eval(ROWS), json!([]));
    assert!(page.text("#manage .m-content").contains("All set"));
}

#[test]
fn a_note_without_a_fix_folds_with_the_passed_checks() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-10", "F-UI-09");
    let mut ntsync = check("ntsync", "host", "info", "no ntsync in this kernel");
    ntsync["fix"] = json!("ntsync_load");
    // No fix, yet "Mark as applied": an action is never folded away.
    let mut firewall = check("firewall", "web", "info", "ufw rules are root-only");
    firewall["fix_by_hand"] = json!(true);
    let s = report(vec![
        check("podman", "host", "ok", "podman 5.3 rootless"),
        check("capacity", "host", "info", "one session fits"),
        ntsync,
        firewall,
    ]);
    let page = browser.page();
    page.goto(&s.url("/#setup"));
    page.wait_for(FOLD);
    assert_eq!(page.eval(ROWS), json!(["ntsync", "firewall"]));
    page.wait_for("[data-check=\"firewall\"] [data-action=\"setup.mark_applied\"]");
    assert_eq!(page.text(FOLD), "1 check passed \u{b7} 1 note");
    open_by_keys(&page, FOLD);
    assert_eq!(
        page.eval(ROWS),
        json!(["ntsync", "firewall", "podman", "capacity"])
    );
    assert_eq!(page.text("[data-check=\"capacity\"] .m-glyph").trim(), "i");
    s.answer("POST", "/api/v1/doctor", 202, started());
    job_of(
        &s,
        json!({"checks": [check("capacity", "host", "info", "one session fits"),
            check("pads", "streaming", "info", "pads")], "finished": 1800000001}),
    );
    page.click("setup.recheck");
    page.wait_until("document.querySelector('[data-check=\"podman\"]') === null");
    assert_eq!(page.text(FOLD), "0 checks passed \u{b7} 2 notes");
}

/// The row of a host whose NVIDIA driver came without its graphics part.
fn nvidia(status: &str) -> Value {
    let detail = match status {
        "ok" => {
            "driver 620.85.02 without graphics libraries of its own, podstage's fetched ones \
                 are used (659 MB)"
        }
        _ => {
            "driver 620.85.02 came without its graphics libraries (OpenGL, EGL, Vulkan): no \
              session starts"
        }
    };
    let mut row = check("nvidia-graphics", "host", status, detail);
    row["name"] = json!("nvidia graphics");
    if status != "ok" {
        row["fix"] = json!("nvidia.fetch");
    }
    row
}

fn with_nvidia(status: &str) -> Vec<Value> {
    let mut checks = mixed_checks();
    checks.insert(1, nvidia(status));
    checks
}

/// The download starts with one press, and what it is, how large and under
/// whose licence stands above that press.
#[test]
fn nvidias_part_is_fetched_after_its_terms_were_shown() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-SET-14", "F-WEB-10");
    let s = report(with_nvidia("fail"));
    s.answer("POST", "/api/v1/doctor/fix", 202, started());
    let mut running = job(json!(null));
    running["state"] = json!("running");
    running["progress"] = json!({"text": "Unpacking NVIDIA's installer …", "index": 0,
        "total": 0, "fraction": null});
    let fixed = json!({"check": "nvidia-graphics", "done": true, "output": "there",
        "root_shell": null});
    s.answer_queue(
        "GET",
        "/api/v1/jobs/j1",
        vec![(200, running), (200, job(fixed))],
    );
    s.answer("POST", "/api/v1/doctor", 202, json!({"job": "j2"}));
    let after = json!({"checks": with_nvidia("ok"), "finished": 1800000001});
    s.answer("GET", "/api/v1/jobs/j2", 200, job(after));
    let page = browser.page();
    page.goto(&s.url("/#setup"));
    page.wait_for(FOLD);
    let row = "[data-check=\"nvidia-graphics\"]";
    let step = format!("{row} [aria-labelledby=\"nvidia-step\"]");
    let text = page.text(&step);
    for word in [
        "NVIDIA graphics part",
        "from NVIDIA (about 550 MB)",
        "Nothing is installed on the system",
        "After a driver update",
        "NVIDIA's driver licence applies",
    ] {
        assert!(text.contains(word), "{word}: {text}");
    }
    let licence = page.eval(&format!("document.querySelector('{step} a').href"));
    assert_eq!(licence, json!(podstage_core::setup::nvidia::LICENCE_URL));
    let buttons = page.eval(&format!(
        "[...document.querySelectorAll('{row} [data-action]')].map((n) => n.textContent)"
    ));
    assert_eq!(buttons, json!(["Agree and download"]));
    let sent = || s.sent("POST", "/api/v1/doctor/fix");
    assert!(sent().is_empty(), "nothing without the press");

    page.click_on(&format!("{row} [data-action=\"setup.fix\"]"));
    page.wait_until("document.body.textContent.includes('Unpacking NVIDIA')");
    page.wait_until("document.body.textContent.includes('libraries are in place')");
    page.wait_until("!document.querySelector('#nvidia-step')");
    // The line alone: a fix without a root command says nothing below it.
    let said = page.eval("document.querySelector('.m-card > [role=\"status\"]').innerText");
    assert_eq!(said, json!("NVIDIA's graphics libraries are in place."));
    assert_eq!(sent(), [json!({"check": "nvidia-graphics"})]);
}

/// A download that did not match: said, the page keeps its width, and the
/// step stays for another try.
#[test]
fn a_failed_fetch_of_nvidias_part_is_said_and_can_be_tried_again() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-SET-14", "F-UI-09");
    let s = report(with_nvidia("fail"));
    s.answer("POST", "/api/v1/doctor/fix", 202, started());
    let mut failed = job(json!(null));
    failed["state"] = json!("failed");
    failed["code"] = json!("fix_failed");
    failed["error"] = json!(format!(
        "no answer in time from https://{}",
        "a".repeat(120)
    ));
    s.answer("GET", "/api/v1/jobs/j1", 200, failed);
    let page = browser.page();
    page.resize(412, 915);
    page.goto(&s.url("/#setup"));
    page.wait_for(FOLD);
    page.click_on("[data-check=\"nvidia-graphics\"] [data-action=\"setup.fix\"]");
    page.wait_until("document.body.textContent.includes('were not fetched: no answer in time')");
    page.wait_until("!document.querySelector('#nvidia-step ~ div button').disabled");
    let wide = page.eval("document.documentElement.scrollWidth > window.innerWidth");
    assert_eq!(wide, json!(false));
}

/// First rule: a host with its own libraries has no such row and sees
/// nothing of the step; with the part fetched it is one passed check.
#[test]
fn a_host_with_nvidias_part_has_no_step() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-SET-14", "F-DOC-15");
    for checks in [mixed_checks(), with_nvidia("ok")] {
        let s = report(checks);
        let page = browser.page();
        page.goto(&s.url("/#setup"));
        page.wait_for(FOLD);
        assert_eq!(page.eval(ROWS), json!(["udev", "image", "ntsync"]));
        assert_eq!(
            page.eval("Boolean(document.querySelector('#nvidia-step'))"),
            json!(false)
        );
        let html = page.eval("document.body.innerHTML");
        assert!(!html.as_str().unwrap().contains("Agree and download"));
    }
}

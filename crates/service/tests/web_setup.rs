//! The Setup page and the uninstall, loaded in headless Chromium over
//! canned answers (`web_support`).

use podstage_testkit::browser::{self, present};
use podstage_testkit::covers;
use serde_json::json;

use crate::manage::*;
use crate::web_support::{Site, fixture};

// -- setup ----------------------------------------------------------------

#[test]
fn the_setup_page_offers_fixes_and_shows_root_lines() {
    if !present() {
        return;
    }
    covers!("F-WEB-10", "F-UI-09");
    let s = site();
    s.answer(
        "GET",
        "/api/v1/doctor/fix",
        200,
        json!({"check": "udev", "commands": ["cp rules /etc"], "root": true,
            "root_shell": "sudo cp rules /etc/udev"}),
    );
    s.answer("POST", "/api/v1/doctor/fix-run", 202, started());
    job_of(
        &s,
        json!({"ok": true, "output": "", "done": ["udev"], "failed": []}),
    );
    script(
        &s,
        &format!(
            "{} {}",
            click(900, "setup.fix_show"),
            click(1700, "setup.root_run")
        ),
    );
    let dom = page(&s, "setup", 4000);
    for id in [
        "setup.recheck",
        "setup.fix",
        "setup.copy_root_line",
        "setup.lan",
        "setup.menu_entry",
        "setup.appimage_place",
        "setup.login_start",
    ] {
        assert!(has_action(&dom, id), "{id}: {dom}");
    }
    assert!(dom.contains("sudo cp rules /etc/udev"), "{dom}");
    assert_eq!(
        s.sent("POST", "/api/v1/doctor/fix-run"),
        [json!({"check": "udev"})]
    );
}

#[test]
fn a_device_copies_the_root_line_and_sees_no_local_action() {
    if !present() {
        return;
    }
    covers!("F-UI-09");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, device_state());
    s.answer(
        "GET",
        "/api/v1/doctor/fix",
        200,
        json!({"check": "udev", "commands": [], "root": true, "root_shell": "sudo cp a b"}),
    );
    script(&s, &click(900, "setup.fix_show"));
    let dom = page(&s, "setup", 4000);
    assert!(dom.contains("sudo cp a b"), "{dom}");
    for id in [
        "setup.root_run",
        "setup.lan",
        "setup.ask_lan",
        "setup.login_start",
        "setup.ask_login_start",
        "setup.menu_entry",
        "setup.appimage_place",
        "setup.uninstall_root_run",
        "session.quit",
    ] {
        assert!(!has_action(&dom, id), "{id}: {dom}");
    }
}

#[test]
fn mark_as_applied_follows_fix_by_hand() {
    if !present() {
        return;
    }
    covers!("F-UI-09");
    let s = site();
    let mut doctor = fixture(THREE, "doctor");
    doctor["checks"][2]["fix_by_hand"] = json!(true);
    s.answer("GET", "/api/v1/doctor", 200, doctor);
    s.answer(
        "POST",
        "/api/v1/doctor/applied",
        200,
        json!({"done": ["udev"], "failed": []}),
    );
    script(&s, &click(900, "setup.mark_applied"));
    let dom = page(&s, "setup", 4000);
    assert_eq!(
        s.sent("POST", "/api/v1/doctor/applied"),
        [json!({"check": "udev"})],
        "{dom}"
    );

    let dom = page(&site(), "setup", 3000);
    assert!(!has_action(&dom, "setup.mark_applied"), "{dom}");
}

#[test]
fn a_build_shows_its_progress_and_locks_the_buttons() {
    if !present() {
        return;
    }
    covers!("R-UI-01", "T-UI-08", "F-UI-09");
    let s = site();
    s.answer("POST", "/api/v1/image/build", 202, started());
    let mut running = job(json!(null));
    running["state"] = json!("running");
    running["progress"] = json!({"text": "step 2", "index": 2, "total": 4, "fraction": 0.5});
    s.answer("GET", "/api/v1/jobs/j1", 200, running);
    let mut state = state();
    state["jobs"] = json!([{"id": "j1", "lane": "maintenance", "kind": "setup.image_build",
        "sandbox": null, "state": "running", "progress": {"text": "step 2", "index": 2, "total": 4,
        "fraction": 0.5}, "started": 1}]);
    s.answer("GET", "/api/v1/state", 200, state);
    let dom = page(&s, "setup", 4000);
    assert!(dom.contains("step 2"), "{dom}");
    assert!(
        element(&dom, "data-action=\"setup.image_build\"", ">").contains("disabled"),
        "{dom}"
    );
    assert!(
        element(&dom, "data-action=\"setup.appimage_place\"", ">").contains("disabled"),
        "{dom}"
    );
}

// A browser steps a focused number field on the wheel: the page takes the
// focus away first, so scrolling never saves a value.
#[test]
fn the_wheel_never_steps_a_setting() {
    if !present() {
        return;
    }
    covers!("T-UI-03");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, idle_state());
    script(
        &s,
        "setTimeout(() => {
           const n = document.querySelector('[data-action=\"session.fec_percent\"]');
           n.focus();
           const had = document.activeElement === n;
           n.dispatchEvent(new WheelEvent('wheel', { bubbles: true, deltaY: 100 }));
           document.body.dataset.wheel = had + ' ' + (document.activeElement === n);
         }, 1500);",
    );
    let dom = page(&s, "session", 4000);
    assert!(dom.contains("data-wheel=\"true false\""), "{dom}");
}

#[test]
fn the_setup_settings_save_on_change() {
    if !present() {
        return;
    }
    covers!("R-UI-10", "F-UI-09");
    let s = site();
    s.answer("PATCH", "/api/v1/settings", 200, settings());
    script(
        &s,
        "setTimeout(() => {
           const set = (a, v) => { const n = document.querySelector('[data-action=\"' + a + '\"]');
             if (n.type === 'checkbox') n.checked = v; else n.value = v;
             n.dispatchEvent(new Event('change')); };
           set('setup.language', 'de'); set('setup.max_sessions', '3');
           set('setup.same_account', true); set('setup.host_name', 'podstage');
         }, 1500);",
    );
    page(&s, "setup", 4000);
    let sent = s.sent("PATCH", "/api/v1/settings");
    assert!(
        sent.contains(&json!({"app": {"language": "de"}})),
        "{sent:?}"
    );
    assert!(
        sent.contains(&json!({"host": {"max_sessions": 3}})),
        "{sent:?}"
    );
    assert!(
        sent.contains(&json!({"host": {"same_account": true}})),
        "{sent:?}"
    );
}

#[test]
fn the_setup_page_names_its_checks_in_the_hosts_language() {
    if !present() {
        return;
    }
    covers!("F-WEB-14", "F-UI-09");
    let s = site();
    german(&s);
    let mut doctor = fixture(THREE, "doctor");
    doctor["checks"][2]["name"] = json!("udev rules");
    s.answer("GET", "/api/v1/doctor", 200, doctor);
    s.answer("POST", "/api/v1/image/build", 202, started());
    job_of(&s, json!({"message": "Image built."}));
    // The page runs the doctor again after a build.
    let mut report = fixture(THREE, "doctor");
    report["checks"][2]["name"] = json!("udev rules");
    s.answer("POST", "/api/v1/doctor", 202, json!({"job": "j3"}));
    s.answer("GET", "/api/v1/jobs/j3", 200, job(report));
    script(&s, &click(900, "setup.image_build"));
    let dom = page(&s, "setup", 5000);
    assert!(dom.contains(">udev-Regeln<"), "{dom}");
    assert!(dom.contains("Image gebaut."), "{dom}");
}

fn uninstall_site() -> Site {
    let s = site();
    s.answer("GET", "/api/v1/uninstall", 200, inventory());
    s.answer("POST", "/api/v1/uninstall/run", 202, started());
    s.answer(
        "POST",
        "/api/v1/uninstall",
        200,
        json!({"commands": [], "root_shell": null, "unit": "podstage-uninstall.service", "delay_s": 3}),
    );
    s
}

// The first box of the dialog is "Also delete sandboxes".
const TICK_SANDBOXES: &str = "setTimeout(() => { const box = document.querySelector(
    '.m-dialog input[type=checkbox]'); box.checked = true;
    box.dispatchEvent(new Event('change')); }, 2000);";

#[test]
fn the_uninstall_keeps_the_sandboxes_unless_ticked() {
    if !present() {
        return;
    }
    covers!("R-UI-09", "F-SET-07");
    let s = uninstall_site();
    job_of(
        &s,
        json!({"ok": true, "output": "", "done": [], "failed": []}),
    );
    script(
        &s,
        &format!("{} {CONFIRM_UNINSTALL}", click(1500, "setup.uninstall")),
    );
    let dom = page(&s, "setup", 6000);
    assert_eq!(
        s.sent("POST", "/api/v1/uninstall"),
        [json!({"sandboxes": false, "shared": false})],
        "{dom}"
    );
}

const CONFIRM_UNINSTALL: &str = "after(3000, '.m-dialog [data-key=\"uninstall-yes\"]');";

#[test]
fn the_uninstall_runs_the_root_part_first_and_sends_the_confirmed_sandboxes() {
    if !present() {
        return;
    }
    covers!("F-UI-09", "R-UI-09");
    let s = uninstall_site();
    job_of(
        &s,
        json!({"ok": true, "output": "", "done": [], "failed": []}),
    );
    script(
        &s,
        &format!(
            "{} {TICK_SANDBOXES} {CONFIRM_UNINSTALL}",
            click(1500, "setup.uninstall")
        ),
    );
    let dom = page(&s, "setup", 6000);
    let paths: Vec<String> = s
        .requests()
        .into_iter()
        .filter(|(m, p, _)| m == "POST" && p.starts_with("/api/v1/uninstall"))
        .map(|(_, p, _)| p)
        .collect();
    assert_eq!(
        paths,
        ["/api/v1/uninstall/run", "/api/v1/uninstall"],
        "{dom}"
    );
    assert_eq!(
        s.sent("POST", "/api/v1/uninstall"),
        [json!({"sandboxes": true, "shared": false, "sandbox_ids": "stream-a,stream-b"})]
    );
    assert!(dom.contains("podstage-uninstall.service"), "{dom}");
    assert!(dom.contains("Shared with every instance"), "{dom}");
}

#[test]
fn an_uninstall_whose_root_part_did_not_go_through_stops() {
    if !present() {
        return;
    }
    covers!("F-UI-09");
    let s = uninstall_site();
    job_of(
        &s,
        json!({"ok": false, "output": "no", "done": [], "failed": []}),
    );
    script(
        &s,
        &format!("{} {CONFIRM_UNINSTALL}", click(1500, "setup.uninstall")),
    );
    let dom = page(&s, "setup", 6000);
    assert!(s.sent("POST", "/api/v1/uninstall").is_empty(), "{dom}");
}

#[test]
fn an_uninstall_without_an_inventory_offers_no_confirmation() {
    if !present() {
        return;
    }
    covers!("F-UI-09");
    let s = uninstall_site();
    s.answer(
        "GET",
        "/api/v1/uninstall",
        503,
        json!({"error": {"code": "no_answer", "detail": "podman is silent"}}),
    );
    script(&s, &click(1500, "setup.uninstall"));
    let dom = page(&s, "setup", 4000);
    assert!(dom.contains("podman is silent"), "{dom}");
    assert!(!dom.contains("uninstall-yes"), "{dom}");
}

#[test]
fn every_setup_control_patches_its_field() {
    if !present() {
        return;
    }
    covers!("R-UI-10", "F-SET-08", "F-SES-10");
    let s = site();
    s.answer("PATCH", "/api/v1/settings", 200, settings());
    let table = [
        ("web_port", json!(47900), json!({"web": {"port": 47900}})),
        (
            "port_base",
            json!(53000),
            json!({"host": {"port_base": 53000}}),
        ),
        (
            "access_requests",
            json!(false),
            json!({"web": {"access_requests": false}}),
        ),
        (
            "tray_load",
            json!("off"),
            json!({"app": {"tray_load": "off"}}),
        ),
        (
            "notifications",
            json!(false),
            json!({"app": {"notifications": false}}),
        ),
        (
            "build_image",
            json!(false),
            json!({"app": {"build_image": false}}),
        ),
        (
            "close_desktop_steam",
            json!(false),
            json!({"host": {"close_desktop_steam": false}}),
        ),
        (
            "close_desktop_steam_remote",
            json!(true),
            json!({"host": {"close_desktop_steam_remote": true}}),
        ),
        (
            "preview_keep_last",
            json!(true),
            json!({"host": {"preview_keep_last": true}}),
        ),
        (
            "mouse_keyboard",
            json!(false),
            json!({"host": {"mouse_keyboard": false}}),
        ),
        (
            "perf_metrics",
            json!(true),
            json!({"host": {"perf_metrics": true}}),
        ),
        (
            "session_lan",
            json!(false),
            json!({"host": {"session_lan": false}}),
        ),
        (
            "guide_hold",
            json!(true),
            json!({"host": {"guide_hold_ms": 2000}}),
        ),
        (
            "experimental",
            json!(true),
            json!({"experimental": {"hdr": true}}),
        ),
    ];
    let steps: Vec<String> = table
        .iter()
        .map(|(action, value, _)| format!("set('setup.{action}', {value});"))
        .collect();
    script(
        &s,
        &format!(
            "setTimeout(() => {{ const set = (a, v) => {{
               const n = document.querySelector('[data-action=\"' + a + '\"]');
               if (!n) {{ note('no ' + a); return; }}
               if (n.type === 'checkbox') n.checked = v; else n.value = v;
               n.dispatchEvent(new Event('change')); }}; {} }}, 1500);",
            steps.join(" ")
        ),
    );
    let dom = page(&s, "setup", 4000);
    assert!(dom.contains("Counts from the second sandbox on."), "{dom}");
    let sent = s.sent("PATCH", "/api/v1/settings");
    for (action, _, body) in &table {
        assert!(sent.contains(body), "{action}: {sent:?} {dom}");
    }
}

#[test]
fn the_old_settings_note_shows_once_and_dismissing_it_removes_it() {
    if !present() {
        return;
    }
    covers!("F-CFG-13");
    let mut state = state();
    state["old_config_present"] = json!(true);
    state["hint"] = json!(true);
    let s = site();
    s.answer("GET", "/api/v1/state", 200, state);
    s.answer("POST", "/api/v1/hint/dismiss", 200, json!({}));
    let notes = |dom: &str| dom.matches("migrating-with-an-agent.md").count();

    let dom = page(&s, "setup", 3000);
    assert_eq!(notes(&dom), 1, "{dom}");

    script(&s, &click(900, "setup.hint_dismiss"));
    let dom = page(&s, "setup", 4000);
    assert_eq!(notes(&dom), 0, "{dom}");
}

/// The boxed neighbours of the content column that stand closer than a
/// card gap, by the text they start with.
const TOUCHING: &str = "(() => {
  const boxes = [...document.querySelectorAll('.m-content .card, .m-content > .m-row')]
    .map((n) => [n.textContent.slice(0, 30), n.getBoundingClientRect()])
    .filter(([, r]) => r.height > 0);
  return boxes.flatMap(([a, r]) => boxes.filter(([, s]) => {
    const across = Math.min(r.right, s.right) - Math.max(r.left, s.left);
    return across > 1 && s.top - r.bottom > -1 && s.top - r.bottom < 8;
  }).map(([b]) => `${a} | ${b}`));
})()";

#[test]
fn cards_keep_a_gap_between_them() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-WEB-10");
    let s = site();
    let mut settings = settings();
    settings["web"]["lan"] = json!(false);
    s.answer("GET", "/api/v1/settings", 200, settings);
    s.answer(
        "GET",
        "/api/v1/auth/requests",
        200,
        json!({"enabled": true, "requests": [{"id": "r1", "name": "tablet",
            "address": "192.0.2.20", "check": 12, "created": 1800000000}]}),
    );
    // The last card of each page is drawn after its reads answered.
    for (name, last) in [
        ("setup", "[data-action=\"setup.update\"]"),
        ("devices", "[data-action=\"devices.revoke\"]"),
    ] {
        let page = browser.page();
        page.goto(&s.url(&format!("/#{name}")));
        page.wait_for(last);
        page.wait_for("[data-action=\"setup.uninstall\"], [data-action=\"devices.allow\"]");
        assert_eq!(page.eval(TOUCHING), json!([]), "{name}");
    }
}

/// An emptied host name asks for the machine's, and the field shows the name
/// in use again, also while it keeps the focus.
#[test]
fn an_emptied_host_name_shows_the_name_in_use_again() {
    let Some(browser) = browser::open() else {
        return;
    };
    covers!("F-UI-09");
    let s = site();
    s.answer("PATCH", "/api/v1/settings", 200, settings());
    let page = browser.page();
    page.goto(&s.url("/#setup"));
    let field = "[data-action=\"setup.host_name\"]";
    page.wait_until(&format!(
        "document.querySelector('{field}')?.value === 'podstage'"
    ));
    page.fill(field, "");
    page.wait_until(&format!(
        "document.querySelector('{field}').value === 'podstage'"
    ));
    assert_eq!(
        s.sent("PATCH", "/api/v1/settings"),
        [json!({"host": {"name": ""}})]
    );
    let hint = "Leave the host name empty for the machine's name.";
    assert!(page.text("body").contains(hint));
}

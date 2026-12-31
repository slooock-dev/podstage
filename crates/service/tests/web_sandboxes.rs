//! The Sandboxes page and its dialogs, loaded in headless Chromium over
//! canned answers (`web_support`).

use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::json;

use crate::manage::*;
use crate::web_support::fixture;

// -- sandboxes ------------------------------------------------------------

#[test]
fn the_sandbox_rows_show_the_login_and_lock_what_runs() {
    if !present() {
        return;
    }
    covers!("F-WEB-08", "F-UI-04", "R-UI-06");
    let dom = page(&site(), "sandboxes", 3000);
    assert!(dom.contains("52000"), "{dom}");
    assert!(dom.contains("logged in"), "{dom}");
    for id in [
        "sandboxes.add",
        "sandboxes.edit",
        "sandboxes.rename",
        "sandboxes.delete",
        "sandboxes.measure",
        "sandboxes.clear_overlay",
        "sandboxes.host_login",
    ] {
        assert!(has_action(&dom, id), "{id}: {dom}");
    }
    assert!(
        element(&dom, "data-key=\"stream-b:delete\"", ">").contains("disabled"),
        "{dom}"
    );
}

#[test]
fn the_sandbox_rows_name_the_resolution_setting() {
    if !present() {
        return;
    }
    covers!("F-WEB-08");
    let s = site();
    let mut list = fixture(THREE, "sandboxes");
    list["sandboxes"][1]["dynamic_resolution"] = json!(true);
    list["sandboxes"][2]["resolution"] = json!("ask");
    s.answer("GET", "/api/v1/sandboxes", 200, list);
    let dom = page(&s, "sandboxes", 3000);
    assert!(dom.contains(">Automatic (from the device)</span>"), "{dom}");
    assert!(dom.contains(">Choose at the start</span>"), "{dom}");
}

#[test]
fn a_device_sees_no_host_login() {
    if !present() {
        return;
    }
    covers!("F-UI-04");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, device_state());
    let dom = page(&s, "sandboxes", 3000);
    assert!(!has_action(&dom, "sandboxes.host_login"), "{dom}");
}

#[test]
fn a_host_login_runs_as_a_job_and_says_to_close_steam() {
    if !present() {
        return;
    }
    covers!("F-UI-04");
    let s = site();
    s.answer(
        "POST",
        "/api/v1/sandboxes/stream-a/host-login/run",
        202,
        started(),
    );
    let mut running = job(json!(null));
    running["state"] = json!("running");
    running["progress"] =
        json!({"text": "Steam is open.", "index": null, "total": null, "fraction": null});
    s.answer("GET", "/api/v1/jobs/j1", 200, running);
    script(
        &s,
        "after(900, '[data-key=\"stream-a:host-login\"]');
         after(1600, '.m-dialog [data-key=\"host-login-yes\"]');",
    );
    let dom = page(&s, "sandboxes", 4000);
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes/stream-a/host-login/run"),
        [json!({})]
    );
    assert!(dom.contains("close Steam when you are signed in"), "{dom}");
    assert!(dom.contains("Steam is open."), "{dom}");
}

#[test]
fn a_new_sandbox_can_adopt_an_existing_folder() {
    if !present() {
        return;
    }
    covers!("F-UI-04");
    let s = site();
    s.answer(
        "GET",
        "/api/v1/sandboxes/adoptable",
        200,
        fixture(THREE, "adoptable"),
    );
    let check = fixture(THREE, "adoptable_check");
    s.answer("POST", "/api/v1/sandboxes/adopt-check", 200, check.clone());
    s.answer(
        "POST",
        "/api/v1/sandboxes",
        201,
        fixture(THREE, "sandboxes")["sandboxes"][0].clone(),
    );
    s.answer("GET", "/api/v1/steam/library", 200, json!({"apps": []}));
    script(
        &s,
        &format!(
            "{} setTimeout(() => {{ const b = document.querySelector('[data-action=\"sandboxes.adopt\"]');
               b.click(); }}, 1500);
             {} setTimeout(() => {{ const n = document.querySelector('.m-dialog input[name=name]');
               n.value = 'stream-d'; document.querySelector('.m-dialog button[type=submit]').click(); }}, 3000);",
            click(800, "sandboxes.add"),
            click(2300, "sandboxes.adopt_check")
        ),
    );
    let dom = page(&s, "sandboxes", 5000);
    let sent = s.sent("POST", "/api/v1/sandboxes");
    assert_eq!(sent.len(), 1, "{dom}");
    assert_eq!(sent[0]["home"], check["path"], "{sent:?}");
    assert_eq!(sent[0]["name"], json!("stream-d"));
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes/adopt-check"),
        [json!({"path": check["path"]})]
    );
}

#[test]
fn deleting_the_data_asks_for_the_name() {
    if !present() {
        return;
    }
    covers!("F-UI-04", "R-UI-09");
    let s = site();
    s.answer("DELETE", "/api/v1/sandboxes/stream-a", 202, started());
    job_of(
        &s,
        json!({"name": "stream-a", "home": "/h", "data_deleted": true}),
    );
    script(
        &s,
        "after(900, '[data-key=\"stream-a:delete\"]');
         setTimeout(() => { document.querySelector('.m-dialog input[value=data]').click(); }, 1400);
         setTimeout(() => { const b = document.querySelector('.m-dialog button[type=submit]');
           document.body.dataset.before = String(b.disabled);
           const i = document.querySelector('.m-dialog input[type=text]'); i.value = 'stream-a';
           i.dispatchEvent(new Event('input')); }, 1900);
         setTimeout(() => { document.body.dataset.after = String(
           document.querySelector('.m-dialog button[type=submit]').disabled);
           document.querySelector('.m-dialog button[type=submit]').click(); }, 2900);",
    );
    let dom = page(&s, "sandboxes", 5000);
    assert!(dom.contains("data-before=\"true\""), "{dom}");
    assert!(dom.contains("data-after=\"false\""), "{dom}");
    assert_eq!(
        s.sent("DELETE", "/api/v1/sandboxes/stream-a"),
        [json!({"delete_data": true})]
    );
}

#[test]
fn an_unanswered_read_keeps_the_rows() {
    if !present() {
        return;
    }
    covers!("T-UI-06");
    let s = site();
    let ok = (200, fixture(THREE, "sandboxes"));
    s.answer_queue(
        "GET",
        "/api/v1/sandboxes",
        vec![
            ok,
            (
                500,
                json!({"error": {"code": "config_invalid", "detail": "bad file"}}),
            ),
        ],
    );
    let mut moved = state();
    moved["config_rev"] = json!(2);
    s.answer_queue(
        "GET",
        "/api/v1/state",
        vec![(200, state()), (200, state()), (200, moved)],
    );
    let dom = page(&s, "sandboxes", 9000);
    assert!(dom.contains("stream-c"), "{dom}");
    assert!(dom.contains("bad file"), "{dom}");
}

#[test]
fn a_sandbox_is_renamed_and_edited() {
    if !present() {
        return;
    }
    covers!("F-UI-04", "F-SBX-01");
    let s = site();
    s.answer("POST", "/api/v1/sandboxes/stream-c/rename", 202, started());
    script(
        &s,
        "after(900, '[data-key=\"stream-c:rename\"]');
         setTimeout(() => { const d = document.querySelector('.m-dialog');
           d.querySelector('input').value = 'demo';
           d.querySelector('[data-action=\"sandboxes.rename\"]').click(); }, 1600);",
    );
    let dom = page(&s, "sandboxes", 4000);
    assert_eq!(
        s.sent("POST", "/api/v1/sandboxes/stream-c/rename"),
        [json!({"name": "demo"})],
        "{dom}"
    );

    let s = site();
    s.answer(
        "PATCH",
        "/api/v1/sandboxes/stream-c",
        200,
        fixture(THREE, "sandboxes")["sandboxes"][2].clone(),
    );
    script(
        &s,
        "after(900, '[data-key=\"stream-c:edit\"]');
         setTimeout(() => { const d = document.querySelector('.m-dialog');
           const box = [...d.querySelectorAll('label')].find((l) =>
             l.textContent.includes('host library')).querySelector('input');
           box.checked = !box.checked;
           d.querySelector('[data-action=\"sandboxes.edit\"]').click(); }, 1800);",
    );
    let dom = page(&s, "sandboxes", 5000);
    let sent = s.sent("PATCH", "/api/v1/sandboxes/stream-c");
    assert_eq!(sent.len(), 1, "{dom}");
    let fields: Vec<&String> = sent[0].as_object().expect("object").keys().collect();
    assert_eq!(fields, ["library_rw"], "{dom}");
}

//! The canned host of the Manage page tests and the helpers that drive a
//! page over it.

use serde_json::{Value, json};

use super::web_support::{Site, fixture};

pub const THREE: &str = "three-sandboxes-one-running";

/// Three sandboxes with Steam and nobody signed in there: the Games page
/// opens on the games beside Steam's.
pub fn state() -> Value {
    let mut state = fixture(THREE, "state");
    for sandbox in state["sandboxes"].as_array_mut().into_iter().flatten() {
        sandbox["steam_login"] = json!(false);
    }
    state
}

pub fn device_state() -> Value {
    let mut state = state();
    state["caller"] = json!("device");
    state
}

pub fn idle_state() -> Value {
    let mut state = state();
    state["sessions"] = json!([]);
    state["sandboxes"][1]["status"] = json!("ready");
    state
}

pub fn settings() -> Value {
    json!({
        "host": {"name": "podstage", "port_base": 52000, "max_sessions": 2, "same_account": false,
            "close_desktop_steam": true, "close_desktop_steam_remote": false,
            "mouse_keyboard": true, "perf_metrics": false, "guide_hold_ms": 0,
            "preview_keep_last": false, "session_lan": true},
        "web": {"lan": null, "port": 47800, "access_requests": true},
        "app": {"language": "auto", "game_dirs": [], "tray_load": "always", "notifications": true,
            "build_image": true, "login_start": "off",
            "login_start_offered": true, "menu_entry": true, "appimage": "outside"},
        "experimental": {},
        "sandbox_root": "/home/player/podstage/homes",
    })
}

pub fn service() -> Value {
    json!({"version": "0.10.5", "unit_installed": true, "unit_enabled": true, "unit_active": true,
        "lan": false, "port": 47800, "addresses": [], "discovery": false})
}

/// A site whose Manage pages find their data.
pub fn site() -> Site {
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/state", 200, state());
    for (name, path) in [
        ("sandboxes", "/api/v1/sandboxes"),
        ("games", "/api/v1/games"),
    ] {
        site.answer("GET", path, 200, fixture(THREE, name));
    }
    site.answer("GET", "/api/v1/settings", 200, settings());
    site.answer("GET", "/api/v1/service", 200, service());
    site.answer("GET", "/api/v1/doctor", 200, fixture(THREE, "doctor"));
    site.answer(
        "GET",
        "/api/v1/logs",
        200,
        json!({"lines": [], "cursor": "c1"}),
    );
    site.answer(
        "GET",
        "/api/v1/auth/devices",
        200,
        json!({"devices": [{"id": "d1", "name": "tablet", "created": 1800000000, "kind": "web",
            "last_seen": null, "sandboxes": null, "right": "play"}], "current": null}),
    );
    site.answer(
        "GET",
        "/api/v1/auth/requests",
        200,
        json!({"enabled": true, "requests": []}),
    );
    site.answer(
        "GET",
        "/api/v1/auth/handover/hosts",
        200,
        json!({"hosts": []}),
    );
    site.answer(
        "GET",
        "/api/v1/auth/handover",
        200,
        json!({"state": "none"}),
    );
    site.script("sessionStorage.setItem('podstage.doctor_shown', '1');");
    site
}

pub fn script(site: &Site, steps: &str) {
    site.script(&format!(
        "sessionStorage.setItem('podstage.doctor_shown', '1'); {steps}"
    ));
}

/// The document of `page` after `budget_ms`.
pub fn page(site: &Site, name: &str, budget_ms: u32) -> String {
    site.dom(&format!("/#{name}"), budget_ms)
}

pub fn has_action(dom: &str, id: &str) -> bool {
    dom.contains(&format!("data-action=\"{id}\""))
}

pub fn element<'a>(dom: &'a str, marker: &str, close: &str) -> &'a str {
    let at = dom
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker}: {dom}"));
    let start = dom[..at].rfind('<').expect("tag");
    let end = dom[at..].find(close).map_or(dom.len(), |e| at + e);
    &dom[start..end]
}

pub fn click(ms: u32, action: &str) -> String {
    format!("after({ms}, '[data-action=\"{action}\"]');")
}

pub fn job(result: Value) -> Value {
    json!({"id": "j1", "lane": "maintenance", "kind": "setup.fix_run", "sandbox": null,
        "state": "done", "progress": null, "log": [], "result": result, "blockers": [],
        "error": null, "code": null, "extra": {}, "started": 1, "finished": 2})
}

pub fn started() -> Value {
    json!({"job": "j1"})
}

pub fn job_of(site: &Site, result: Value) {
    site.answer("GET", "/api/v1/jobs/j1", 200, job(result));
}

/// What an uninstall with the sandboxes finds.
pub fn inventory() -> Value {
    json!({"items": [
        {"key": "udev", "label": "udev rules", "present": true, "state": "removed", "why": null,
            "detail": "/etc/udev/rules.d/x", "sandboxes": [], "root": true},
        {"key": "sandboxes", "label": "sandboxes", "present": true, "state": "removed",
            "why": null, "detail": "stream-a, stream-b", "sandboxes": ["stream-a", "stream-b"],
            "root": false},
        {"key": "data", "label": "runtime data", "present": true, "state": "kept",
            "why": "shared_folder", "detail": "/data", "sandboxes": [], "root": false},
    ]})
}

/// The host of `site` speaks German.
pub fn german(site: &Site) {
    let mut hello = fixture("one-sandbox", "hello");
    hello["lang"] = json!("de");
    site.answer("GET", "/api/v1/hello", 200, hello);
}

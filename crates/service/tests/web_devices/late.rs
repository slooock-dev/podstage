//! The Devices page when answers come late: warnings never move a card or
//! the Allow button under the pointer, and the cards draw without settings
//! or host state.

use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::json;

use super::devices_site;
use super::manage::{element, has_action, page, script, settings, site, state};
use super::web_support::Site;

/// Every place the first `window.watched` (else the first Allow button) takes
/// is noted in `data-tops`.
const WATCH_ALLOW_TOPS: &str = r#"
const watched = window.watched || '[data-action="devices.allow"]';
const tops = new Set();
new MutationObserver(() => {
  const node = document.querySelector(watched);
  if (!node) return;
  const top = Math.round(node.getBoundingClientRect().top);
  if (tops.has(top)) return;
  tops.add(top);
  document.documentElement.dataset.tops = [...tops].join();
}).observe(document, { subtree: true, childList: true, attributes: true });
"#;

fn noted_tops(dom: &str) -> &str {
    let tops = element(dom, "data-tops=", ">");
    let noted = tops.split("data-tops=\"").nth(1).unwrap_or_default();
    noted.split('"').next().unwrap_or_default()
}

/// Runs before the page: answers of a path in `late` wait that many holds.
const WATCH_ALLOW: &str = r#"
const answered = window.fetch;
window.fetch = async (...args) => {
  const answer = await answered(...args);
  for (let i = 0; i < (late[String(args[0]).split("?")[0]] || 0); i++) await appFetch("/__hold");
  return answer;
};
"#;

/// A device asks, LAN access is off and the stream host is down: both
/// warnings stand above the request's card, and the answers behind them
/// come late in either order.
#[test]
fn devices_page_draws_its_warnings_before_a_request_card_so_allow_never_moves() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    for late in [
        "{ '/api/v1/settings': 20 }",
        "{ '/api/v1/settings': 5, '/api/v1/state': 30 }",
    ] {
        let s = site();
        let mut lan_off = settings();
        lan_off["web"]["lan"] = json!(false);
        s.answer("GET", "/api/v1/settings", 200, lan_off);
        let mut down = state();
        down["host"]["up"] = json!(false);
        s.answer("GET", "/api/v1/state", 200, down);
        s.answer(
            "GET",
            "/api/v1/auth/requests",
            200,
            json!({"enabled": true, "requests": [{"id": "r1", "name": "tablet",
                "address": "192.0.2.60", "created": 1800000000, "check": 42}]}),
        );
        script(
            &s,
            &format!("const late = {late};{WATCH_ALLOW}{WATCH_ALLOW_TOPS}"),
        );
        let dom = page(&s, "devices", 5000);
        for warning in ["card m-row m-banner", "warn m-host-down"] {
            let tag = element(&dom, warning, ">");
            assert!(!tag.contains("hidden"), "{late}: {tag}");
        }
        let noted = noted_tops(&dom);
        assert!(
            !noted.is_empty() && !noted.contains(','),
            "{late}: Allow stood at {noted}"
        );
    }
}

/// Runs before the page: a path in `late` answers after that many virtual
/// milliseconds, never where it is null, and "once" never for the first ask
/// only. An unanswered ask ends when its signal aborts it. The first `state`
/// is the boot's and answers at once. No fetch is pending meanwhile, so
/// virtual time runs on.
const LATE: &str = r#"
const prompt = window.fetch;
let booted = false;
window.fetch = async (...args) => {
  const path = String(args[0]).split("?")[0];
  const boot = path === "/api/v1/state" && !booted;
  if (boot) booted = true;
  const wait = path in late && !boot ? late[path] : 0;
  if (wait === "once") delete late[path];
  if (wait !== 0) await new Promise((resolve, reject) => {
    const signal = args[1] && args[1].signal;
    if (signal) signal.addEventListener("abort", () => reject(signal.reason));
    if (typeof wait === "number") setTimeout(resolve, wait);
  });
  return prompt(...args);
};
"#;

/// A device asks, LAN access is off and the stream host is down.
fn asking_site() -> Site {
    let s = site();
    let mut lan_off = settings();
    lan_off["web"]["lan"] = json!(false);
    s.answer("GET", "/api/v1/settings", 200, lan_off);
    let mut down = state();
    down["host"]["up"] = json!(false);
    s.answer("GET", "/api/v1/state", 200, down);
    s.answer(
        "GET",
        "/api/v1/auth/requests",
        200,
        json!({"enabled": true, "requests": [{"id": "r1", "name": "tablet",
            "address": "192.0.2.60", "created": 1800000000, "check": 42}]}),
    );
    s
}

#[test]
fn devices_page_shows_its_cards_without_a_settings_or_host_answer() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    for late in ["{ '/api/v1/settings': null }", "{ '/api/v1/state': null }"] {
        let s = asking_site();
        script(&s, &format!("const late = {late};{LATE}"));
        let dom = page(&s, "devices", 5000);
        assert!(has_action(&dom, "devices.allow"), "{late}: {dom}");
        assert!(dom.contains("data-key=\"d1\""), "{late}: {dom}");
    }

    let s = asking_site();
    s.answer(
        "GET",
        "/api/v1/settings",
        500,
        json!({"error": {"code": "internal", "detail": ""}}),
    );
    let dom = page(&s, "devices", 3000);
    assert!(has_action(&dom, "devices.allow"), "{dom}");
    assert!(dom.contains("data-key=\"d1\""), "{dom}");
    assert!(
        element(&dom, "card m-row m-banner", ">").contains("hidden"),
        "{dom}"
    );
}

/// Every place each Remove button takes is noted in `data-places`.
const WATCH_REMOVE: &str = r#"
const places = new Map();
new MutationObserver(() => {
  for (const node of document.querySelectorAll('[data-action="devices.revoke"]')) {
    const r = node.getBoundingClientRect();
    const seen = places.get(node.dataset.key) || new Set();
    places.set(node.dataset.key, seen.add(`${Math.round(r.left)}/${Math.round(r.top)}`));
  }
  // Written only when new: the write is a mutation the observer sees itself.
  const noted = [...places.values()].map((s) => [...s].join(" ")).join(";");
  if (document.documentElement.dataset.places !== noted) document.documentElement.dataset.places = noted;
}).observe(document, { subtree: true, childList: true, attributes: true });
"#;

/// The sandboxes, and the Moonlights waiting for a PIN, answer after the
/// cards are drawn: Remove stays where it is, with and without rights to
/// show.
#[test]
fn a_warning_after_late_waiting_pairings_stands_below_them() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    let s = devices_site();
    let mut lan_off = settings();
    lan_off["web"]["lan"] = json!(false);
    s.answer("GET", "/api/v1/settings", 200, lan_off);
    let late = "{ '/api/v1/state': 2000, '/api/v1/settings': 5000 }";
    script(&s, &format!("const late = {late};{LATE}"));
    let dom = page(&s, "devices", 9000);
    let tag = element(&dom, "card m-row m-banner", ">");
    assert!(!tag.contains("hidden"), "{tag}");
    let pairing = dom.find("data-key=\"pair-r1\"").expect("a waiting pairing");
    assert!(dom.find("card m-row m-banner") > Some(pairing), "{dom}");
}

#[test]
fn a_late_host_answer_never_moves_remove() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    let one = json!([{"name": "stream-a"}]);
    for (path, sandboxes) in [
        ("/api/v1/state", None),
        ("/api/v1/auth/devices/pending", None),
        ("/api/v1/state", Some(one)),
    ] {
        let rights = sandboxes.is_none();
        let s = devices_site();
        if let Some(only) = sandboxes {
            let mut up = state();
            up["host"]["up"] = json!(true);
            let first = up["sandboxes"][0].clone();
            assert_eq!(first["name"], only[0]["name"]);
            up["sandboxes"] = json!([first]);
            s.answer("GET", "/api/v1/state", 200, up);
            s.answer(
                "GET",
                "/api/v1/auth/devices",
                200,
                json!({"devices": [{"id": "d1", "name": "tablet", "created": 1800000000,
                    "kind": "web", "last_seen": null, "sandboxes": null,
                    "right": "manage"}], "current": null}),
            );
        }
        let late = format!("{{ '{path}': 3000 }}");
        script(&s, &format!("const late = {late};{LATE}{WATCH_REMOVE}"));
        let dom = page(&s, "devices", 8000);
        assert!(dom.contains("data-key=\"pair-r1\""), "{path}: {dom}");
        let tag = element(&dom, "data-places=", ">");
        let places = tag.split("data-places=\"").nth(1).expect("places");
        let places = places.split('"').next().expect("places");
        assert!(
            !places.is_empty() && places.split(';').all(|p| !p.contains(' ')),
            "{path}: Remove stood at {places}"
        );
        let button = element(&dom, "data-key=\"sandboxes-d1\"", ">");
        assert_eq!(button.contains("m-unshown"), !rights, "{path}: {button}");
    }
}

#[test]
fn a_warning_later_than_the_request_card_stands_below_it() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    let s = asking_site();
    let late = "{ '/api/v1/settings': 3000, '/api/v1/state': 3000 }";
    script(&s, &format!("const late = {late};{LATE}{WATCH_ALLOW_TOPS}"));
    let dom = page(&s, "devices", 6000);
    let allow = dom.find("data-action=\"devices.allow\"").expect("Allow");
    for warning in ["card m-row m-banner", "warn m-host-down"] {
        let tag = element(&dom, warning, ">");
        assert!(!tag.contains("hidden"), "{tag}");
        assert!(dom.find(warning) > Some(allow), "{warning}: {dom}");
    }
    let noted = noted_tops(&dom);
    assert!(
        !noted.is_empty() && !noted.contains(','),
        "Allow stood at {noted}"
    );
}

#[test]
fn a_warning_later_than_the_device_cards_stands_below_them() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    let s = asking_site();
    s.answer(
        "GET",
        "/api/v1/auth/requests",
        200,
        json!({"enabled": true, "requests": []}),
    );
    let late = "{ '/api/v1/settings': 3000, '/api/v1/state': 3000 }";
    script(
        &s,
        &format!(
            "window.watched = '.m-cards > .card'; const late = {late};{LATE}{WATCH_ALLOW_TOPS}"
        ),
    );
    let dom = page(&s, "devices", 8000);
    let card = dom.find("data-key=\"d1\"").expect("the device card");
    for warning in ["card m-row m-banner", "warn m-host-down"] {
        let tag = element(&dom, warning, ">");
        assert!(!tag.contains("hidden"), "{tag}");
        assert!(dom.find(warning) > Some(card), "{warning}: {dom}");
    }
    let noted = noted_tops(&dom);
    assert!(
        !noted.is_empty() && !noted.contains(','),
        "the card stood at {noted}"
    );
}

#[test]
fn a_devices_page_mounted_hidden_draws_its_cards() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    let s = asking_site();
    script(
        &s,
        "Object.defineProperty(Document.prototype, 'visibilityState', { get: () => 'hidden' });",
    );
    let dom = page(&s, "devices", 3000);
    assert!(has_action(&dom, "devices.allow"), "{dom}");
    assert!(dom.contains("data-key=\"d1\""), "{dom}");
}

#[test]
fn an_unanswered_settings_or_state_ask_is_given_up_and_asked_again() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    for (path, warning) in [
        ("/api/v1/settings", "card m-row m-banner"),
        ("/api/v1/state", "warn m-host-down"),
    ] {
        let s = asking_site();
        script(&s, &format!("const late = {{ '{path}': 'once' }};{LATE}"));
        let dom = page(&s, "devices", 25000);
        let tag = element(&dom, warning, ">");
        assert!(!tag.contains("hidden"), "{path}: {tag}");
    }
}

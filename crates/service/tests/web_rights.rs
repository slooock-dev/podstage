//! The web UI of a device that only plays, the way it follows a right the
//! host changes, and where a right is given: the Devices page on the host
//! and on a managing device. Loaded in headless Chromium over canned
//! answers (`web_support`); the refusals behind it are `device_right`'s.

use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::{Site, fixture};

const STATE: &str = "/api/v1/state";
const DEVICES: &str = "/api/v1/auth/devices";
const REQUESTS: &str = "/api/v1/auth/requests";
const ALLOW: &str = "/api/v1/auth/requests/r1/allow";
const SANDBOXES: &str = "/api/v1/sandboxes";
const INVITE: &str = "/api/v1/auth/invite";
const ONLY_PLAYS: &str = "This device may only play. Only the host can let it manage.";

/// The state as the host answers it to a device with `right`.
fn read_by(right: &str) -> Value {
    let mut state = device_state();
    state["right"] = json!(right);
    state
}

fn playing_site() -> Site {
    let s = site();
    s.script("");
    s.answer("GET", STATE, 200, read_by("play"));
    s
}

fn device(id: &str, name: &str, kind: &str, right: &str) -> Value {
    json!({"id": id, "name": name, "created": 1800000000, "kind": kind,
        "last_seen": null, "sandboxes": null, "right": right})
}

/// The Devices page read by the host (`local`) or a managing device, with a
/// playing and a managing browser, a Moonlight and a waiting request.
fn devices_site(local: bool) -> Site {
    let s = site();
    if !local {
        s.answer("GET", STATE, 200, read_by("manage"));
    }
    let mut moonlight = device("d3", "steamdeck", "moonlight", "play");
    moonlight["sandboxes"] = json!(["stream-a"]);
    s.answer(
        "GET",
        DEVICES,
        200,
        json!({"devices": [device("d1", "tablet", "web", "play"),
            device("d2", "laptop", "web", "manage"),
            moonlight],
            "current": if local { json!(null) } else { json!("d2") }}),
    );
    s.answer(
        "GET",
        REQUESTS,
        200,
        json!({"enabled": true, "requests": [{"id": "r1", "name": "phone",
            "address": "192.0.2.60", "created": 1800000000, "check": 42}]}),
    );
    s.answer("POST", "/api/v1/auth/requests/r1/allow", 200, json!({}));
    s
}

#[test]
fn a_device_of_play_has_no_manage() {
    if !present() {
        return;
    }
    covers!("F-WEB-01", "F-DEV-13");
    let s = playing_site();
    // A stored choice of Manage from before it was lowered counts nothing.
    s.script("localStorage.setItem('podstage.mode', 'manage');");
    let dom = s.dom("/", 3000);
    assert!(dom.contains("data-mode=\"play\""), "{dom}");
    assert!(dom.contains("stream-a"), "{dom}");
    for gone in ["mode-switch", "tile-new", "New sandbox", ONLY_PLAYS] {
        assert!(!dom.contains(gone), "{gone}: {dom}");
    }
    assert!(!element(&dom, "class=\"legend\"", "</footer>").contains("Manage"));
    // Nothing the host would refuse is asked for.
    for (method, path, _) in s.requests() {
        let plays = ["/api/v1/hello", STATE, "/api/v1/session/"];
        let page = !path.starts_with("/api/");
        assert!(
            page || plays.iter().any(|p| path.starts_with(p)),
            "{method} {path}"
        );
    }
}

#[test]
fn an_address_into_manage_shows_play_and_one_line() {
    if !present() {
        return;
    }
    covers!("F-WEB-01", "F-DEV-13");
    for asked in ["/#setup", "/#devices", "/#quit"] {
        let s = playing_site();
        let dom = s.dom(asked, 3000);
        assert!(dom.contains("data-mode=\"play\""), "{asked}: {dom}");
        assert_eq!(dom.matches(ONLY_PLAYS).count(), 1, "{asked}: {dom}");
        assert!(dom.contains("stream-a"), "{asked}: {dom}");
    }
    let s = playing_site();
    s.script("after(700, '#hint button');");
    let dom = s.dom("/#setup", 3000);
    assert!(!dom.contains(ONLY_PLAYS), "{dom}");
}

#[test]
fn a_device_of_play_without_a_sandbox_reads_where_to_get_one() {
    if !present() {
        return;
    }
    covers!("F-WEB-01", "F-DEV-13");
    let line = "No sandbox for this device yet.";
    for (right, told) in [("play", true), ("manage", false)] {
        let s = playing_site();
        let mut state = read_by(right);
        state["sandboxes"] = json!([]);
        state["sessions"] = json!([]);
        s.answer("GET", STATE, 200, state);
        s.script("localStorage.setItem('podstage.mode', 'play');");
        let dom = s.dom("/", 3000);
        assert_eq!(dom.contains(line), told, "{right}: {dom}");
        assert_eq!(dom.contains("tile-new"), !told, "{right}: {dom}");
    }
}

#[test]
fn a_right_changed_while_the_page_is_open_counts_at_once() {
    if !present() {
        return;
    }
    covers!("F-WEB-01", "F-DEV-13");
    // Lowered with a Manage page and a dialog open.
    let s = devices_site(false);
    s.answer_queue(
        "GET",
        STATE,
        vec![(200, read_by("manage")), (200, read_by("play"))],
    );
    s.answer(
        "PATCH",
        "/api/v1/auth/devices/d2",
        403,
        json!({"error": {"code": "manage_only", "detail": "english detail"}}),
    );
    script(
        &s,
        "after(900, '[data-key=\"right-d2\"]');
         after(1300, '.m-dialog [data-action=\"devices.right\"]');",
    );
    let dom = page(&s, "devices", 6000);
    assert!(dom.contains("data-mode=\"play\""), "{dom}");
    assert!(dom.contains(ONLY_PLAYS), "{dom}");
    for gone in ["m-dialog", "mode-switch", "english detail"] {
        assert!(!dom.contains(gone), "{gone}: {dom}");
    }
    // Raised with Play open: the switch comes with the next state.
    let s = playing_site();
    s.answer_queue(
        "GET",
        STATE,
        vec![
            (200, read_by("play")),
            (200, read_by("play")),
            (200, read_by("manage")),
        ],
    );
    let dom = s.dom("/#setup", 9000);
    assert!(dom.contains("mode-switch"), "{dom}");
    assert!(dom.contains("tile-new"), "{dom}");
    assert!(!dom.contains(ONLY_PLAYS), "{dom}");
}

/// Opens the dialog of the waiting request, runs `steps`, then allows.
fn allow_with(s: &Site, steps: &str) -> String {
    script(
        s,
        &format!(
            "after(900, '[data-key=\"allow-r1\"]'); {steps}
             after(2500, '.m-dialog [data-action=\"devices.allow\"]');"
        ),
    );
    page(s, "devices", 5000)
}

#[test]
fn the_host_picks_the_right_before_it_allows() {
    if !present() {
        return;
    }
    covers!("F-DEV-15", "F-DEV-18", "F-AUT-04");
    // Manage opens every sandbox: its list is gone, and none is sent.
    let s = devices_site(true);
    allow_with(&s, "after(1300, '[data-key=\"allow-manage\"]');");
    assert_eq!(s.sent("POST", ALLOW), [json!({"right": "manage"})]);
    // Play waits for a choice: a click on the button before does nothing.
    let s = devices_site(true);
    let dom = allow_with(&s, "");
    assert!(s.sent("POST", ALLOW).is_empty(), "{dom}");
    assert!(dom.contains("Choose what this device may open."), "{dom}");
    // Read before the click: what each means, the number, who has it.
    for line in [
        "Play and manage",
        "Starts and streams the sandboxes it may open.",
        "Also changes settings, games, sandboxes and devices.",
        "Allow only if the device shows 42.",
        "also: steamdeck",
    ] {
        assert!(dom.contains(line), "{line}: {dom}");
    }
    for (steps, sandboxes) in [
        (
            "after(1300, '.m-dialog input[value=\"stream-a\"]');
             after(1400, '.m-dialog input[value=\"stream-c\"]');",
            json!(["stream-a", "stream-c"]),
        ),
        // All is an entry of its own; what was ticked before counts nothing.
        (
            "after(1300, '.m-dialog input[value=\"stream-a\"]');
             after(1400, '.m-dialog input[name=all]');",
            json!(null),
        ),
    ] {
        let s = devices_site(true);
        let dom = allow_with(&s, steps);
        assert_eq!(
            s.sent("POST", ALLOW),
            [json!({"right": "play", "sandboxes": sandboxes})],
            "{dom}"
        );
        assert!(dom.contains("'phone' allowed."), "{dom}");
    }
}

/// The new sandbox is named after the device and made before it is let in;
/// a failure lets nobody in, and a second try does not make it twice.
#[test]
fn a_new_sandbox_is_made_for_the_device() {
    if !present() {
        return;
    }
    covers!("F-DEV-18", "F-WEB-12");
    let fresh = "after(1300, '.m-dialog input[name=new]');";
    let s = devices_site(false);
    s.answer("POST", SANDBOXES, 200, json!({}));
    allow_with(&s, fresh);
    assert_eq!(s.sent("POST", SANDBOXES), [json!({"name": "phone"})]);
    assert_eq!(
        s.sent("POST", ALLOW),
        [json!({"right": "play", "sandboxes": ["phone"]})]
    );

    let s = devices_site(true);
    let taken = json!({"error": {"code": "invalid", "detail": "english detail",
        "fields": {"name": "a sandbox of this name exists"}}});
    s.answer("POST", SANDBOXES, 400, taken);
    let dom = allow_with(&s, fresh);
    assert!(s.sent("POST", ALLOW).is_empty(), "{dom}");
    assert!(dom.contains("a sandbox of this name exists"), "{dom}");

    let s = devices_site(true);
    s.answer("POST", SANDBOXES, 200, json!({}));
    let busy = json!({"error": {"code": "busy", "detail": ""}});
    s.answer_queue("POST", ALLOW, vec![(409, busy), (200, json!({}))]);
    let again = "after(3500, '.m-dialog [data-action=\"devices.allow\"]');";
    let dom = allow_with(&s, &format!("{fresh} {again}"));
    assert_eq!(s.sent("POST", SANDBOXES).len(), 1, "{dom}");
    let grant = json!({"right": "play", "sandboxes": ["phone"]});
    assert_eq!(s.sent("POST", ALLOW), [grant.clone(), grant], "{dom}");
}

/// With one sandbox it is ticked, and the click is the only one needed.
#[test]
fn the_only_sandbox_is_ticked() {
    if !present() {
        return;
    }
    covers!("F-DEV-18");
    let s = devices_site(true);
    s.answer("GET", STATE, 200, fixture("one-sandbox", "state"));
    allow_with(&s, "");
    let only = fixture("one-sandbox", "state")["sandboxes"][0]["name"].clone();
    assert_eq!(
        s.sent("POST", ALLOW),
        [json!({"right": "play", "sandboxes": [only]})]
    );
}

#[test]
fn a_managing_device_allows_for_play_and_only_lowers() {
    if !present() {
        return;
    }
    covers!("F-DEV-13", "F-DEV-15");
    let s = devices_site(false);
    s.answer(
        "PATCH",
        "/api/v1/auth/devices/d2",
        200,
        device("d2", "laptop", "web", "play"),
    );
    script(
        &s,
        "after(900, '[data-key=\"allow-r1\"]');
         after(1200, '.m-dialog input[value=\"stream-a\"]');
         after(1400, '.m-dialog [data-action=\"devices.allow\"]');
         after(2500, '[data-key=\"right-d2\"]');
         after(2900, '.m-dialog [data-action=\"devices.right\"]');",
    );
    let dom = page(&s, "devices", 5000);
    assert_eq!(
        s.sent("POST", "/api/v1/auth/requests/r1/allow"),
        [json!({"right": "play", "sandboxes": ["stream-a"]})]
    );
    assert_eq!(
        s.sent("PATCH", "/api/v1/auth/devices/d2"),
        [json!({"right": "play"})]
    );
    assert!(dom.contains("Only the host lets one manage."), "{dom}");
    assert!(!dom.contains("Play and manage"), "{dom}");
    // Not offered: a raise, and a right of a Moonlight.
    for gone in ["right-d1", "right-d3"] {
        assert!(!dom.contains(gone), "{gone}: {dom}");
    }
}

#[test]
fn the_host_changes_the_right_of_a_browser() {
    if !present() {
        return;
    }
    covers!("F-DEV-13", "F-DEV-15");
    let s = devices_site(true);
    s.answer(
        "PATCH",
        "/api/v1/auth/devices/d1",
        200,
        device("d1", "tablet", "web", "manage"),
    );
    script(
        &s,
        "after(900, '[data-key=\"right-d1\"]');
         after(1300, '.m-dialog [data-key=\"right-manage\"]');
         after(1600, '.m-dialog [data-action=\"devices.right\"]');",
    );
    let dom = page(&s, "devices", 5000);
    assert_eq!(
        s.sent("PATCH", "/api/v1/auth/devices/d1"),
        [json!({"right": "manage"})]
    );
    assert_eq!(dom.matches("May play and manage").count(), 1, "{dom}");
    assert_eq!(dom.matches(">May play<").count(), 1, "{dom}");
    assert!(!dom.contains("right-d3"), "{dom}");
    assert!(
        element(&dom, "muted m-remote", ">").contains("hidden"),
        "{dom}"
    );
    // One that manages: lowered, its list is a limit, so it is named here.
    for (key, told) in [("right-d2", true), ("right-d1", false)] {
        let s = devices_site(true);
        script(&s, &format!("after(900, '[data-key=\"{key}\"]');"));
        let dom = page(&s, "devices", 3000);
        let line = "Its sandboxes stay as they are: All.";
        assert_eq!(dom.contains(line), told, "{key}: {dom}");
    }
}

#[test]
fn a_new_code_carries_what_was_picked_before_it() {
    if !present() {
        return;
    }
    covers!("F-AUT-01", "F-DEV-15", "F-DEV-18");
    let url = "http://192.168.1.50:47800/i/ABCD2345";
    let invite = json!({"code": "ABCD2345", "url": url, "urls": [url],
        "expires": 1800000900, "device": null});
    let make = "after(1700, '.m-dialog [data-action=\"devices.invite\"]');";
    for (local, pick, grant, line) in [
        (
            true,
            "[data-key=\"invite-manage\"]",
            json!({"right": "manage"}),
            "May play and manage",
        ),
        (
            true,
            "input[value=\"stream-b\"]",
            json!({"right": "play", "sandboxes": ["stream-b"]}),
            "May play | Sandboxes: stream-b",
        ),
        // A device offers no right: its code plays.
        (
            false,
            "input[value=\"stream-b\"]",
            json!({"right": "play", "sandboxes": ["stream-b"]}),
            "May play | Sandboxes: stream-b",
        ),
    ] {
        let s = devices_site(local);
        s.answer("POST", INVITE, 200, invite.clone());
        script(
            &s,
            &format!(
                "{} after(1300, '.m-dialog {pick}'); {make}",
                click(900, "devices.invite")
            ),
        );
        let dom = page(&s, "devices", 5000);
        assert_eq!(s.sent("POST", INVITE), [grant], "{dom}");
        assert!(dom.contains("ABCD2345") && dom.contains(line), "{dom}");
    }
    // No code before the choice.
    let s = devices_site(false);
    s.answer("POST", INVITE, 200, invite);
    script(&s, &click(900, "devices.invite"));
    let dom = page(&s, "devices", 4000);
    assert!(s.sent("POST", INVITE).is_empty(), "{dom}");
    assert!(!dom.contains("invite-manage"), "{dom}");
}

#[test]
fn the_rights_read_in_german() {
    if !present() {
        return;
    }
    covers!("F-WEB-01", "F-DEV-13", "F-DEV-18");
    let s = devices_site(true);
    german(&s);
    let dom = allow_with(&s, "");
    for line in [
        "Darf spielen und verwalten",
        "Spielen und verwalten",
        "Neue Sandbox für dieses Gerät",
        "Alle, auch neue",
        "auch: steamdeck",
        "Auswählen, was dieses Gerät öffnen darf.",
    ] {
        assert!(dom.contains(line), "{line}: {dom}");
    }
    let s = playing_site();
    german(&s);
    let dom = s.dom("/#setup", 3000);
    assert!(dom.contains("Dieses Gerät darf nur spielen."), "{dom}");
}

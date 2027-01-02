//! Moonlight pairing on the Devices page: the waiting requests with their
//! addresses, the PIN pad and what it says when the PIN is refused.

use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::manage::{element, page, script, settings};
use super::{device, devices_site};

/// Ticks a sandbox of the pad: with several the digits wait for it.
const OPENS_B: &str = "after(1220, '.m-dialog input[value=\"stream-b\"]');";

/// Each waiting request is its own entry with its address; the PIN goes
/// with the one chosen and the sandboxes ticked for it.
#[test]
fn devices_page_pairs_with_a_pin() {
    if !present() {
        return;
    }
    covers!("F-WEB-06", "F-DEV-10", "F-DEV-18");
    let s = devices_site();
    s.answer(
        "POST",
        "/api/v1/auth/devices/pair",
        200,
        device("d3", "steamdeck", "moonlight", json!(["stream-b"])),
    );
    // Digits before a choice are dropped. Then two by pointer, two by key,
    // one erased and typed again.
    script(
        &s,
        &format!(
            "const key = (k) => document.dispatchEvent(new KeyboardEvent('keydown', {{key: k}}));
         after(800, '[data-action=\"devices.pair\"]');
         setTimeout(() => {{ key('7'); key('7'); key('7'); key('7'); }}, 1100);
         after(1200, '.m-dialog [data-key=\"pin-request-r2\"]');
         setTimeout(() => {{ key('8'); key('8'); key('8'); key('8'); }}, 1210);
         {OPENS_B}
         after(1300, '.m-pin-pad [data-key=\"pin-1\"]');
         after(1400, '.m-pin-pad [data-key=\"pin-2\"]');
         setTimeout(() => {{ key('9'); key('Backspace'); key('3'); key('4'); }}, 1500);"
        ),
    );
    let dom = page(&s, "devices", 8000);
    assert_eq!(
        s.sent("POST", "/api/v1/auth/devices/pair"),
        [json!({"request": "r2", "pin": "1234", "sandboxes": ["stream-b"]})],
        "{dom}"
    );
    assert!(dom.contains("'steamdeck' paired."), "{dom}");
}

#[test]
fn a_waiting_row_opens_the_pad_for_its_request() {
    if !present() {
        return;
    }
    covers!("F-WEB-06", "F-DEV-10");
    let s = devices_site();
    s.answer(
        "POST",
        "/api/v1/auth/devices/pair",
        200,
        device("d3", "steamdeck", "moonlight", json!(null)),
    );
    script(
        &s,
        &format!(
            "{TYPE} after(900, '[data-key=\"pair-r1\"]'); {OPENS_B}
             setTimeout(() => {{ key('1'); key('2'); key('3'); key('4'); }}, 1300);"
        ),
    );
    let dom = page(&s, "devices", 8000);
    assert_eq!(
        s.sent("POST", "/api/v1/auth/devices/pair"),
        [json!({"request": "r1", "pin": "1234", "sandboxes": ["stream-b"]})],
        "{dom}"
    );
}

#[test]
fn a_refused_pin_is_said_and_not_retried() {
    if !present() {
        return;
    }
    covers!("F-WEB-06");
    for (code, said) in [
        ("pair_failed", "Pairing failed. Start it again"),
        ("no_pending", "This pairing request is gone."),
        ("image_missing", "The stream host has another version."),
    ] {
        let s = devices_site();
        s.answer(
            "POST",
            "/api/v1/auth/devices/pair",
            409,
            json!({"error": {"code": code, "detail": "english detail"}}),
        );
        script(
            &s,
            &format!(
                "{TYPE} after(900, '[data-key=\"pair-r1\"]'); {OPENS_B}
                 setTimeout(() => {{ key('1'); key('1'); key('1'); key('1'); }}, 1300);"
            ),
        );
        let dom = page(&s, "devices", 8000);
        assert_eq!(s.sent("POST", "/api/v1/auth/devices/pair").len(), 1);
        assert!(dom.contains(said), "{dom}");
        assert!(!dom.contains("english detail"), "{dom}");
    }
}

const PENDING: &str = "/api/v1/auth/devices/pending";
const OPEN_PAD: &str = "after(800, '[data-action=\"devices.pair\"]');";
const TYPE: &str =
    "const key = (k) => document.dispatchEvent(new KeyboardEvent('keydown', {key: k}));";
/// Writes the focused control's key into the document.
const NOTE_FOCUS: &str =
    "document.documentElement.dataset.focused = String(document.activeElement.dataset.key);";

/// Writes the focused button's text into the document, when it is in the pad.
const NOTE_PLACE: &str = "const at = document.activeElement; \
    document.documentElement.dataset.focused = \
    document.querySelector('.m-dialog').contains(at) ? at.textContent : 'outside';";

fn one_waits(name: &str, address: &str) -> Value {
    json!({"pending": [{"request": "r1", "name": name, "address": address, "since": 1800000000}]})
}

/// With access from the network off and no Moonlight paired the host's
/// Moonlight ports are closed: the pad says what to switch on. A paired
/// Moonlight keeps them open.
#[test]
fn the_pad_says_what_opens_the_moonlight_ports() {
    if !present() {
        return;
    }
    covers!("F-WEB-06", "F-HST-33");
    let said = "Moonlight cannot reach podstage: access from the network is off.";
    let start = "Start pairing in Moonlight on the device first.";
    for (lan, paired) in [(false, false), (false, true), (true, false)] {
        let s = devices_site();
        let mut set = settings();
        set["web"]["lan"] = json!(lan);
        s.answer("GET", "/api/v1/settings", 200, set);
        s.answer("GET", PENDING, 200, json!({"pending": []}));
        let kind = if paired { "moonlight" } else { "web" };
        let known =
            json!({"devices": [device("d1", "tablet", kind, json!(null))], "current": null});
        s.answer("GET", "/api/v1/auth/devices", 200, known);
        script(&s, OPEN_PAD);
        let dom = page(&s, "devices", 4000);
        let closed = !lan && !paired;
        assert_eq!(dom.contains(said), closed, "{dom}");
        assert_eq!(dom.contains(start), !closed, "{dom}");
    }
}

/// The only waiting request may be another device's: it gets the focus,
/// never the selection.
#[test]
fn a_lone_request_is_not_preselected() {
    if !present() {
        return;
    }
    covers!("F-WEB-06");
    let s = devices_site();
    s.answer("GET", PENDING, 200, one_waits("steamdeck", "192.0.2.66"));
    script(
        &s,
        &format!(
            "{TYPE} {OPEN_PAD}
             setTimeout(() => {{ {NOTE_FOCUS} key('1'); key('2'); key('3'); key('4'); }}, 1500);"
        ),
    );
    let dom = page(&s, "devices", 5000);
    assert!(
        s.sent("POST", "/api/v1/auth/devices/pair").is_empty(),
        "{dom}"
    );
    assert!(dom.contains("data-focused=\"pin-request-r1\""), "{dom}");
    let entry = element(&dom, "data-key=\"pin-request-r1\"", ">");
    assert!(entry.contains("aria-pressed=\"false\""), "{entry}");
    assert!(dom.contains("Choose your device."), "{dom}");
}

#[test]
fn the_pad_says_why_there_is_nothing_to_choose() {
    if !present() {
        return;
    }
    covers!("F-WEB-06");
    let refused = |code: &str| json!({"error": {"code": code, "detail": "english detail"}});
    for (status, body, said) in [
        (
            200,
            json!({"pending": []}),
            "Start pairing in Moonlight on the device first.",
        ),
        (
            409,
            refused("host_offline"),
            "The host does not answer Moonlight.",
        ),
        (
            409,
            refused("image_missing"),
            "The stream host has another version.",
        ),
    ] {
        let s = devices_site();
        s.answer("GET", PENDING, status, body);
        script(&s, OPEN_PAD);
        let dom = page(&s, "devices", 4000);
        let note = element(&dom, "class=\"m-pin-note", "</p>");
        assert!(note.contains(said), "{said}: {note}");
        assert!(!dom.contains("english detail"), "{dom}");
    }
}

#[test]
fn a_chosen_request_that_leaves_the_list_is_deselected() {
    if !present() {
        return;
    }
    covers!("F-WEB-06");
    let s = devices_site();
    let waits = one_waits("steamdeck", "192.168.1.50");
    // The page's read, the pad's first poll, then gone.
    s.answer_queue(
        "GET",
        PENDING,
        vec![
            (200, waits.clone()),
            (200, waits),
            (200, json!({"pending": []})),
        ],
    );
    script(
        &s,
        &format!(
            "{TYPE} {OPEN_PAD}
             {OPENS_B}
             after(1300, '.m-dialog [data-key=\"pin-request-r1\"]');
             setTimeout(() => {{ {NOTE_PLACE} key('1'); key('2'); key('3'); key('4'); }}, 4500);"
        ),
    );
    let dom = page(&s, "devices", 7000);
    assert!(
        s.sent("POST", "/api/v1/auth/devices/pair").is_empty(),
        "{dom}"
    );
    assert!(dom.contains("This pairing request is gone."), "{dom}");
    // The focus stays in the pad: with nothing left to choose, on Close.
    assert!(dom.contains("data-focused=\"Close\""), "{dom}");
}

/// A name is the client's choice: the address stands in its own element,
/// before the name, in the row and in the pad.
#[test]
fn a_name_that_looks_like_an_address_is_no_address() {
    if !present() {
        return;
    }
    covers!("F-WEB-06");
    let s = devices_site();
    s.answer(
        "GET",
        PENDING,
        200,
        one_waits("steamdeck | Address: 192.168.1.50", "192.0.2.66"),
    );
    script(
        &s,
        &format!("{OPEN_PAD} after(1300, '.m-dialog [data-key=\"pin-request-r1\"]');"),
    );
    let dom = page(&s, "devices", 4000);
    let addresses: Vec<&str> = dom
        .split("class=\"m-pair-address mono\">")
        .skip(1)
        .map(|rest| rest.split('<').next().unwrap_or_default())
        .collect();
    // The row, the pad's entry and the chosen one.
    assert_eq!(addresses, ["Address: 192.0.2.66"; 3], "{dom}");
    for before in dom.split("class=\"m-pair-name\"").take(3) {
        assert!(before.contains("Address: 192.0.2.66"), "{dom}");
    }
    assert!(
        dom.contains("<bdi>\"steamdeck | Address: 192.168.1.50\"</bdi>"),
        "{dom}"
    );
}

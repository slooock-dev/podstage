//! Taking over the devices of another podstage on the Devices page: the
//! button per podstage found, the wait, the list and its picks, the line with
//! those yet to sign in, and the question at the other end.

use podstage_testkit::browser::{self, present};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::Site;

const HOSTS: &str = "/api/v1/auth/handover/hosts";
const HANDOVER: &str = "/api/v1/auth/handover";
const TAKE: &str = "/api/v1/auth/handover/take";
const PRESS: &str = "[data-action=\"devices.handover_start\"]";

fn found(s: &Site) {
    let hosts = json!({"hosts": [{"name": "den", "address": "192.0.2.7:47800"}]});
    s.answer("GET", HOSTS, 200, hosts);
}

fn waiting() -> Value {
    json!({"state": "waiting", "host": "den", "address": "192.0.2.7:47800", "check": 42})
}

fn listed() -> Value {
    json!({"state": "listed", "host": "den", "address": "192.0.2.7:47800", "devices": [
        {"id": "0a1b2c3d", "name": "laptop", "right": "manage"},
        {"id": "1a1b2c3d", "name": "tablet", "right": "play"},
        {"id": "2a1b2c3d", "name": "phone", "right": "play"}]})
}

fn none() -> Value {
    json!({"state": "none"})
}

/// Without another podstage the page says nothing of it, and searches once
/// however often it reads its devices.
#[test]
fn devices_page_shows_nothing_without_another_podstage() {
    if !present() {
        return;
    }
    covers!("F-HND-01", "F-HND-08");
    let s = site();
    s.answer("GET", HOSTS, 200, json!({"hosts": []}));
    s.answer("GET", HANDOVER, 200, none());
    let dom = page(&s, "devices", 12000);
    let part = element(&dom, "data-part=\"handover\"", "</div>");
    assert!(part.contains("hidden"), "{part}");
    assert!(part.ends_with('>'), "nothing in it: {part}");
    let asked = |path: &str| {
        let log = s.requests();
        log.iter().filter(|(_, p, _)| p == path).count()
    };
    assert!(asked("/api/v1/auth/devices") >= 2, "it polls");
    assert_eq!((asked(HOSTS), asked(HANDOVER)), (1, 1));
}

/// Names are the other side's choice: the address tells two of one name
/// apart, before the press and in the dialog, and the list says when to go on.
#[test]
fn devices_page_names_the_address_and_asks_whether_it_was_allowed() {
    if !present() {
        return;
    }
    covers!("F-HND-01", "F-HND-02");
    let s = site();
    let two = json!({"hosts": [{"name": "den", "address": "192.0.2.66:47800"},
        {"name": "den", "address": "192.0.2.7:47800"}]});
    s.answer("GET", HOSTS, 200, two);
    s.answer("GET", HANDOVER, 200, none());
    let dom = page(&s, "devices", 3000);
    for address in ["192.0.2.66:47800", "192.0.2.7:47800"] {
        let row = element(&dom, &format!("data-key=\"handover-{address}\""), "</div>");
        assert!(row.contains(&format!(">{address}<")), "{row}");
    }

    s.answer_queue(
        "GET",
        HANDOVER,
        vec![(200, none()), (200, none()), (200, waiting())],
    );
    s.answer("POST", HANDOVER, 200, waiting());
    let second = "[data-key=\"handover-192.0.2.7:47800\"]";
    script(&s, &format!("after(500, '{second}');"));
    let dom = page(&s, "devices", 3000);
    let dialog = element(&dom, "m-dialog-box", "m-actions");
    assert!(dialog.contains(">192.0.2.7:47800<"), "{dialog}");

    s.answer_queue("GET", HANDOVER, vec![(200, listed())]);
    let dom = page(&s, "devices", 3000);
    let dialog = element(&dom, "m-dialog-box", "laptop");
    assert!(dialog.contains(">192.0.2.7:47800<"), "{dialog}");
    let line = "Go on only if you have just allowed this on den (192.0.2.7:47800).";
    assert!(dialog.contains(line), "above the list: {dialog}");
}

/// The list takes no second try: the dialog closes, and the page says what to
/// do and shows who is there.
#[test]
fn devices_page_ends_a_takeover_whose_list_is_gone() {
    if !present() {
        return;
    }
    covers!("F-HND-04");
    for (status, code, says) in [
        (404, "not_found", "The list of den is gone. Ask again."),
        (
            409,
            "invites_used",
            "an invite of this takeover is used already",
        ),
    ] {
        let s = site();
        found(&s);
        s.answer("GET", HANDOVER, 200, listed());
        let refusal = json!({"error": {"code": code, "detail": "in English"}});
        s.answer("POST", TAKE, status, refusal);
        script(
            &s,
            &format!(
                "after(500, '{PRESS}');
                 after(1200, '[data-action=\"devices.handover_take\"]');"
            ),
        );
        let dom = page(&s, "devices", 4000);
        assert_eq!(s.sent("POST", TAKE).len(), 1, "{code}");
        assert!(dom.contains(says), "{code}: {dom}");
        assert!(!dom.contains("m-dialog-box"), "{code}: {dom}");
    }
}

#[test]
fn devices_page_takes_devices_over() {
    covers!("F-HND-01", "F-HND-02", "F-HND-04");
    let Some(browser) = browser::open() else {
        return;
    };
    let s = site();
    found(&s);
    s.answer_queue(
        "GET",
        HANDOVER,
        vec![
            (200, none()),
            (200, none()),
            (200, waiting()),
            (200, listed()),
        ],
    );
    s.answer("POST", HANDOVER, 200, waiting());
    s.answer("POST", TAKE, 200, json!({}));
    let page = browser.page();
    page.goto(&s.url("/#devices"));
    page.click_on(PRESS);
    assert_eq!(page.text(".m-dialog .m-code"), "42");
    // Allowed at the other end meanwhile.
    page.click_on(".m-dialog input[value=\"2a1b2c3d\"]");
    page.click_on(".m-dialog .m-take:nth-of-type(2) input[value=\"stream-b\"]");
    // Only the one that manages there is offered to manage here, and then it
    // has no list.
    let count = "document.querySelectorAll('.m-dialog input[name=manage]').length";
    assert_eq!(page.eval(count), json!(1));
    let list = "document.querySelector('.m-dialog .m-take .m-opens').hidden";
    assert_eq!(page.eval(list), json!(false));
    page.click_on(".m-dialog input[name=\"manage\"][value=\"0a1b2c3d\"]");
    assert_eq!(page.eval(list), json!(true));
    page.click_on("[data-action=\"devices.handover_take\"]");
    page.wait_until("!document.querySelector('.m-dialog')");
    page.wait_until("document.body.textContent.includes('Taken over.')");
    assert_eq!(page.console_errors(), Vec::<String>::new());
    assert_eq!(
        s.sent("POST", HANDOVER),
        [json!({"address": "192.0.2.7:47800"})]
    );
    // All were ticked; the phone was taken out. The laptop manages, the tablet
    // opens what was ticked for it.
    assert_eq!(
        s.sent("POST", TAKE),
        [json!({"devices": [
            {"id": "0a1b2c3d", "right": "manage"},
            {"id": "1a1b2c3d", "sandboxes": ["stream-b"]}]})]
    );
}

/// None chosen opens none and lets nobody manage, and the list says so before.
#[test]
fn devices_page_takes_a_device_without_a_sandbox() {
    if !present() {
        return;
    }
    covers!("F-HND-04");
    let s = site();
    found(&s);
    s.answer("GET", HANDOVER, 200, listed());
    s.answer(
        "POST",
        TAKE,
        409,
        json!({"error": {"code": "no_answer", "detail": "x"}}),
    );
    script(
        &s,
        &format!(
            "after(500, '{PRESS}');
             after(1200, '[data-action=\"devices.handover_take\"]');"
        ),
    );
    let dom = page(&s, "devices", 6000);
    // A flow that runs goes on: nothing was asked again.
    assert!(s.sent("POST", HANDOVER).is_empty());
    let sent = &s.sent("POST", TAKE)[0]["devices"];
    assert_eq!(sent[0], json!({"id": "0a1b2c3d", "sandboxes": []}));
    assert_eq!(sent[1], json!({"id": "1a1b2c3d", "sandboxes": []}));
    for line in [
        "With no sandbox ticked a device opens none.",
        "Browsers and Moonlight sign in here anew, with a code or a PIN.",
        "Manages den",
        "May manage this PC too",
        "den does not answer.",
    ] {
        assert!(dom.contains(line), "{line}: {dom}");
    }
}

#[test]
fn devices_page_shows_the_number_and_withdraws_on_cancel() {
    if !present() {
        return;
    }
    covers!("F-HND-02");
    let s = site();
    found(&s);
    s.answer_queue(
        "GET",
        HANDOVER,
        vec![(200, none()), (200, none()), (200, waiting())],
    );
    s.answer("POST", HANDOVER, 200, waiting());
    s.answer("DELETE", HANDOVER, 200, json!({}));
    script(&s, &format!("after(500, '{PRESS}');"));
    let dom = page(&s, "devices", 4000);
    assert!(dom.contains(">42<"), "{dom}");
    assert!(dom.contains("Both ends show this number."), "{dom}");
    assert!(dom.contains("Allow it on den"), "{dom}");

    script(
        &s,
        &format!("after(500, '{PRESS}'); after(900, '[data-action=\"devices.handover_cancel\"]');"),
    );
    let dom = page(&s, "devices", 4000);
    assert_eq!(s.sent("DELETE", HANDOVER).len(), 1);
    assert!(!dom.contains("m-dialog-box"), "{dom}");
}

#[test]
fn devices_page_says_why_a_takeover_does_not_start_or_ends() {
    if !present() {
        return;
    }
    covers!("F-HND-02");
    for (code, says) in [
        ("host_too_old", "podstage on den is too old for this."),
        ("no_answer", "den does not answer."),
        ("requests_off", "den takes no access requests."),
        ("too_many", "Wait a few minutes, then ask again."),
        ("busy", "Another takeover of devices is running."),
    ] {
        let s = site();
        found(&s);
        s.answer("GET", HANDOVER, 200, none());
        let refusal = json!({"error": {"code": code, "detail": "in English"}});
        s.answer("POST", HANDOVER, 409, refusal);
        script(&s, &format!("after(500, '{PRESS}');"));
        let dom = page(&s, "devices", 3000);
        assert!(dom.contains(says), "{code}: {dom}");
    }
    for (state, says) in [("denied", "den denied it."), ("expired", "on den expired")] {
        let s = site();
        found(&s);
        let ended = json!({"state": state, "host": "den", "address": "192.0.2.7:47800"});
        s.answer_queue(
            "GET",
            HANDOVER,
            vec![(200, none()), (200, none()), (200, ended)],
        );
        s.answer("POST", HANDOVER, 200, waiting());
        script(&s, &format!("after(500, '{PRESS}');"));
        let dom = page(&s, "devices", 6000);
        assert!(dom.contains(says), "{state}: {dom}");
    }
}

/// The page of a device that manages says before the press what comes of it.
#[test]
fn devices_page_of_a_device_says_that_the_devices_only_play() {
    if !present() {
        return;
    }
    covers!("F-HND-04");
    let line = "Taken over from here, every device only plays.";
    for (caller, says) in [("local", false), ("device", true)] {
        let s = site();
        let mut state = state();
        state["caller"] = json!(caller);
        s.answer("GET", "/api/v1/state", 200, state);
        found(&s);
        s.answer("GET", HANDOVER, 200, none());
        let dom = page(&s, "devices", 3000);
        assert!(has_action(&dom, "devices.handover_start"), "{dom}");
        assert_eq!(dom.contains(line), says, "{caller}: {dom}");
    }
}

#[test]
fn devices_page_counts_and_withdraws_what_has_yet_to_sign_in() {
    if !present() {
        return;
    }
    covers!("F-HND-10");
    let s = site();
    let devices = |open: Value| {
        let mut list = json!({"devices": [], "current": null});
        if !open.is_null() {
            list["handover_open"] = open;
        }
        list
    };
    s.answer("GET", HOSTS, 200, json!({"hosts": []}));
    s.answer("GET", HANDOVER, 200, none());
    s.answer("GET", "/api/v1/auth/devices", 200, devices(json!(3)));
    let dom = page(&s, "devices", 3000);
    assert!(dom.contains("3 devices have yet to sign in"), "{dom}");
    assert!(!has_action(&dom, "devices.handover_start"), "{dom}");

    let invites = "/api/v1/auth/handover/invites";
    s.answer("DELETE", invites, 200, json!({}));
    s.answer_queue(
        "GET",
        "/api/v1/auth/devices",
        vec![(200, devices(json!(1))), (200, devices(Value::Null))],
    );
    script(
        &s,
        "after(500, '[data-action=\"devices.handover_withdraw\"]');",
    );
    let dom = page(&s, "devices", 3000);
    assert_eq!(s.sent("DELETE", invites).len(), 1);
    assert!(!dom.contains("yet to sign in"), "{dom}");
}

fn asked(s: &Site) {
    s.answer(
        "GET",
        "/api/v1/auth/requests",
        200,
        json!({"enabled": true, "requests": [{"id": "r1", "name": "desk", "address": "192.0.2.60",
            "created": 1800000000, "check": 42, "handover": true}]}),
    );
}

/// Deny answers at once and hands nothing over.
#[test]
fn devices_page_denies_the_question_of_another_podstage() {
    covers!("F-HND-02");
    if !present() {
        return;
    }
    let s = site();
    asked(&s);
    let answers = "/api/v1/auth/requests/r1";
    s.answer("POST", &format!("{answers}/deny"), 200, json!({}));
    script(&s, "after(500, '[data-key=\"deny-r1\"]');");
    let dom = page(&s, "devices", 3000);
    assert_eq!(s.sent("POST", &format!("{answers}/deny")).len(), 1);
    assert!(s.sent("POST", &format!("{answers}/allow")).is_empty());
    assert!(dom.contains("'desk' denied."), "{dom}");
}

#[test]
fn devices_page_asks_the_host_alone_to_hand_the_devices_over() {
    covers!("F-HND-02");
    let Some(browser) = browser::open() else {
        return;
    };
    let allow = "/api/v1/auth/requests/r1/allow";
    let s = site();
    asked(&s);
    s.answer("POST", allow, 200, json!({}));
    let live = browser.page();
    live.goto(&s.url("/#devices"));
    live.click_on("[data-key=\"allow-r1\"]");
    live.wait_for("[data-key=\"hand-over-yes\"]");
    let text = live.eval("document.body.textContent");
    for line in [
        "podstage on 'desk' at 192.0.2.60 asks for the devices of this PC.",
        "It gets their names and what each may do.",
        "Allow only if 'desk' shows 42.",
    ] {
        assert!(text.as_str().unwrap().contains(line), "{line}: {text}");
    }
    assert!(s.sent("POST", allow).is_empty());
    // A press left over from the one before answers nothing.
    std::thread::sleep(std::time::Duration::from_secs(1));
    live.click_on("[data-key=\"hand-over-yes\"]");
    live.wait_until("document.body.textContent.includes(\"Devices handed over to 'desk'.\")");
    assert_eq!(s.sent("POST", allow), [json!({"handover": true})]);

    // `page` starts a browser of its own, one at a time.
    drop(live);
    drop(browser);

    // A device that manages reads the question and can deny it alone.
    let s = site();
    s.answer("GET", "/api/v1/state", 200, device_state());
    asked(&s);
    let dom = page(&s, "devices", 3000);
    assert!(dom.contains("Only the PC itself can allow this"), "{dom}");
    assert!(dom.contains("Allow only if 'desk' shows 42."), "{dom}");
    assert!(!has_action(&dom, "devices.allow"), "{dom}");
    assert!(has_action(&dom, "devices.deny"), "{dom}");
}

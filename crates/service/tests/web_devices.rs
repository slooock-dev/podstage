//! The Devices page (list, rights, the client for a new device; Moonlight
//! pairing in [`pairing`], late answers in [`late`]), the invite page and
//! what a device sees of the host-path settings, loaded in headless Chromium
//! over canned answers (`web_support`).

#[path = "web_devices/late.rs"]
mod late;
#[path = "web_devices/pairing.rs"]
mod pairing;

use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage;
use crate::manage::*;
use crate::web_support;
use crate::web_support::{Site, fixture};

fn device(id: &str, name: &str, kind: &str, sandboxes: Value) -> Value {
    json!({"id": id, "name": name, "created": 1800000000, "kind": kind,
        "last_seen": null, "sandboxes": sandboxes, "right": "play"})
}

fn devices_site() -> Site {
    let s = site();
    let mut up = state();
    up["host"]["up"] = json!(true);
    s.answer("GET", "/api/v1/state", 200, up);
    s.answer(
        "GET",
        "/api/v1/auth/devices",
        200,
        json!({"devices": [device("d1", "tablet", "web", json!(null)),
            device("d2", "steamdeck", "moonlight", json!(["stream-a"]))], "current": null}),
    );
    s.answer(
        "GET",
        "/api/v1/auth/devices/pending",
        200,
        json!({"pending": [
            {"request": "r1", "name": "steamdeck", "address": "192.0.2.66", "since": 1800000000},
            {"request": "r2", "name": "steamdeck", "address": "192.168.1.50", "since": 1800000000}]}),
    );
    s
}

#[test]
fn devices_page_lists_kind_last_seen_sandboxes_and_waiting_pairings() {
    if !present() {
        return;
    }
    covers!("F-UI-11", "F-WEB-12", "F-DEV-01");
    let dom = page(&devices_site(), "devices", 3000);
    for line in [
        "Browser",
        "Moonlight",
        "Last seen: never",
        "Sandboxes: All",
        "Sandboxes: stream-a",
        "Waiting for a PIN",
        "192.0.2.66",
        "192.168.1.50",
        "data-key=\"pair-r1\"",
        "data-key=\"pair-r2\"",
    ] {
        assert!(dom.contains(line), "{line}: {dom}");
    }
    assert!(has_action(&dom, "devices.pair"), "{dom}");
}

/// Notes in `data-pitch` the distances between the tops of each card's lines.
const WATCH_PITCH: &str = r#"
new MutationObserver(() => {
  const pitches = [...document.querySelectorAll(".m-cards .card")].flatMap((card) => {
    const tops = [...card.querySelectorAll("p")].map((p) => p.getBoundingClientRect().top);
    return tops.slice(1).map((top, i) => Math.round(top - tops[i]));
  }).join();
  if (document.documentElement.dataset.pitch !== pitches) document.documentElement.dataset.pitch = pitches;
}).observe(document, { subtree: true, childList: true, attributes: true });
"#;

/// The lines of a card stand as tight as the facts of a sandbox card: a line
/// that keeps its default margins in the card's grid stands about 60 px apart.
#[test]
fn devices_page_sets_the_lines_of_a_card_tight() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    let s = devices_site();
    s.answer(
        "GET",
        "/api/v1/auth/requests",
        200,
        json!({"enabled": true, "requests": [{"id": "r1", "name": "tablet",
            "address": "192.0.2.60", "created": 1800000000, "check": 42}]}),
    );
    script(&s, WATCH_PITCH);
    let dom = page(&s, "devices", 3000);
    let tag = element(&dom, "data-pitch=", ">");
    let noted = tag.split("data-pitch=\"").nth(1).expect("pitches");
    let noted = noted.split('"').next().expect("pitches");
    let pitches: Vec<u32> = noted.split(',').map(|p| p.parse().expect("px")).collect();
    // One between the request's two lines, two in the Moonlight's card and
    // three in the browser's, which has its right as well.
    assert_eq!(pitches.len(), 6, "{noted}");
    assert!(pitches.iter().all(|p| (15..=30).contains(p)), "{noted}");
}

/// Notes in `data-gap` the distance from the header buttons to the first card
/// that shows.
const WATCH_GAP: &str = r#"
new MutationObserver(() => {
  const add = document.querySelector('[data-action="devices.invite"]');
  const card = [...document.querySelectorAll(".m-content .card")].find((c) => !c.hidden);
  if (!add || !card) return;
  const gap = String(Math.round(card.getBoundingClientRect().top - add.getBoundingClientRect().bottom));
  if (document.documentElement.dataset.gap !== gap) document.documentElement.dataset.gap = gap;
}).observe(document, { subtree: true, childList: true, attributes: true });
"#;

/// The warning of switched-off network access keeps the distance to the header
/// buttons that the cards keep without it.
#[test]
fn devices_page_sets_its_network_warning_as_far_from_the_header_as_a_card() {
    if !present() {
        return;
    }
    covers!("F-WEB-12");
    let gap = |lan: bool| {
        let s = devices_site();
        let mut set = settings();
        set["web"]["lan"] = json!(lan);
        s.answer("GET", "/api/v1/settings", 200, set);
        let none = json!({"pending": []});
        s.answer("GET", "/api/v1/auth/devices/pending", 200, none);
        script(&s, WATCH_GAP);
        let dom = page(&s, "devices", 3000);
        assert_eq!(
            element(&dom, "card m-row m-banner", ">").contains("hidden"),
            lan,
            "{dom}"
        );
        let tag = element(&dom, "data-gap=", ">");
        let noted = tag.split("data-gap=\"").nth(1).expect("gap");
        let noted = noted.split('"').next().expect("gap");
        noted.parse::<i32>().expect("px")
    };
    let cards = gap(true);
    assert!(cards >= 12, "{cards}");
    assert_eq!(gap(false), cards);
}

#[test]
fn devices_page_edits_sandboxes() {
    if !present() {
        return;
    }
    covers!("F-DEV-03", "F-WEB-12");
    let s = devices_site();
    s.answer(
        "PATCH",
        "/api/v1/auth/devices/d1",
        200,
        device("d1", "tablet", "web", json!(["stream-b"])),
    );
    script(
        &s,
        "after(900, '[data-key=\"sandboxes-d1\"]');
         after(1200, '.m-dialog input[name=all]');
         after(1300, '.m-dialog input[value=\"stream-b\"]');
         after(1600, '.m-dialog [data-action=\"devices.sandboxes\"]');",
    );
    page(&s, "devices", 4000);
    assert_eq!(
        s.sent("PATCH", "/api/v1/auth/devices/d1"),
        [json!({"sandboxes": ["stream-b"]})]
    );

    let s = devices_site();
    s.answer(
        "PATCH",
        "/api/v1/auth/devices/d2",
        200,
        device("d2", "steamdeck", "moonlight", json!(null)),
    );
    script(
        &s,
        "after(900, '[data-key=\"sandboxes-d2\"]');
         after(1200, '.m-dialog input[name=all]');
         after(1600, '.m-dialog [data-action=\"devices.sandboxes\"]');",
    );
    page(&s, "devices", 4000);
    assert_eq!(
        s.sent("PATCH", "/api/v1/auth/devices/d2"),
        [json!({"sandboxes": null})]
    );
}

#[test]
fn one_sandbox_is_a_choice_only_for_a_device_that_plays() {
    if !present() {
        return;
    }
    covers!("F-DEV-03", "F-DEV-18", "F-WEB-12");
    let s = devices_site();
    let mut state = fixture("one-sandbox", "state");
    state["host"]["up"] = json!(true);
    s.answer("GET", "/api/v1/state", 200, state);
    let mut manages = device("d2", "laptop", "web", json!(null));
    manages["right"] = json!("manage");
    s.answer(
        "GET",
        "/api/v1/auth/devices",
        200,
        json!({"devices": [device("d1", "tablet", "web", json!(null)), manages], "current": null}),
    );
    let dom = page(&s, "devices", 3000);
    assert_eq!(dom.matches("Sandboxes:").count(), 1, "{dom}");
    assert!(dom.contains("data-key=\"sandboxes-d1\""), "{dom}");
    assert!(!dom.contains("sandboxes-d2"), "{dom}");
}

fn device_settings() -> Value {
    let mut settings = settings();
    settings["app"]["game_dirs"] = json!(["/srv/games"]);
    settings
}

#[test]
fn host_path_settings_are_read_only_for_a_device() {
    if !present() {
        return;
    }
    covers!("F-DEV-07", "F-API-07");
    let note = "This can only be changed on the host.";
    let as_device = || {
        let s = site();
        s.answer("GET", "/api/v1/state", 200, device_state());
        s.answer("GET", "/api/v1/settings", 200, device_settings());
        s
    };

    // The sandbox folder.
    let dom = page(&as_device(), "setup", 3000);
    assert!(!has_action(&dom, "setup.move_root"), "{dom}");
    assert!(dom.contains(note), "{dom}");

    // The extra mounts of a sandbox.
    let s = as_device();
    script(&s, "after(900, '[data-key=\"stream-a:edit\"]');");
    let dom = page(&s, "sandboxes", 3000);
    let area = element(&dom, "aria-label=\"Extra mounts\"", ">");
    assert!(area.contains("readonly"), "{area}");
    assert!(dom.contains(note), "{dom}");
    // And its host library switch (library_rw).
    let rw = element(
        &dom,
        "aria-label=\"Write game updates to the host library\"",
        ">",
    );
    assert!(rw.contains("disabled"), "{rw}");
    assert_eq!(dom.matches(note).count(), 2, "{dom}");

    // The game folders of the scan.
    let s = as_device();
    script(
        &s,
        "after(900, '[data-action=\"games.add_batch\"]');
         after(1400, '.m-add-sources [data-key=\"source:scan\"]');",
    );
    let dom = page(&s, "games", 4000);
    assert!(dom.contains("/srv/games"), "{dom}");
    assert!(!has_action(&dom, "games.scan_dir_add"), "{dom}");
    assert!(!has_action(&dom, "games.scan_dir_remove"), "{dom}");
    assert!(dom.contains(note), "{dom}");

    // Without any folder a device is told where to set them.
    let s = as_device();
    s.answer("GET", "/api/v1/settings", 200, settings());
    script(
        &s,
        "after(900, '[data-action=\"games.add_batch\"]');
         after(1400, '.m-add-sources [data-key=\"source:scan\"]');",
    );
    let dom = page(&s, "games", 4000);
    assert!(dom.contains("No game folders are set."), "{dom}");
}

#[test]
fn close_desktop_steam_says_nothing_of_controllers() {
    if !present() {
        return;
    }
    covers!("F-WEB-10");
    for closes in [true, false] {
        let s = site();
        let mut set = settings();
        set["host"]["close_desktop_steam"] = json!(closes);
        s.answer("GET", "/api/v1/settings", 200, set);
        let dom = page(&s, "setup", 3000);
        assert!(dom.contains("Close the desktop Steam when a session starts"));
        // A session's controllers are closed to the desktop, whatever this says.
        assert!(!dom.contains("session's controllers"), "{dom}");
    }
}

#[test]
fn a_refused_folder_names_its_reason_not_the_sandbox_rights() {
    if !present() {
        return;
    }
    covers!("F-DEV-07");
    let reason = "/srv/games cannot be read";
    for caller in [state(), device_state()] {
        let s = site();
        s.answer("GET", "/api/v1/state", 200, caller);
        s.answer(
            "GET",
            "/api/v1/fs",
            403,
            json!({"error": {"code": "forbidden", "detail": reason}}),
        );
        script(
            &s,
            "after(900, '[data-action=\"games.open\"]');
             after(1600, '[data-action=\"games.folder_add\"]');",
        );
        let dom = page(&s, "games", 4000);
        assert!(dom.contains(&format!("Not allowed: {reason}")), "{dom}");
        assert!(!dom.contains("may not open this sandbox"), "{dom}");
    }
}

/// `hello` with a client package, as the service answers it once the
/// AppImage is in place.
fn hello_with_client() -> Value {
    let mut hello = fixture("one-sandbox", "hello");
    hello["client"] = json!({"version": "0.10.5", "sha256": "ab".repeat(32), "size": 24117248});
    hello
}

#[test]
fn the_invite_page_offers_the_client_first_and_the_browser_sign_in() {
    if !present() {
        return;
    }
    covers!("F-WEB-03", "T-AUT-09");
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/hello", 200, hello_with_client());
    site.answer(
        "POST",
        "/api/v1/auth/pair",
        401,
        json!({"error": {"code": "no_invite", "detail": ""}}),
    );
    site.script(
        "setTimeout(() => { const f = document.getElementById('invite-form');
           f.elements.device.value = 'tablet';
           f.querySelector('button[type=submit]').click(); }, 800);",
    );
    let dom = site.dom("/i/ABCD2345", 3000);
    assert!(dom.contains("podstage at 192.168.1.50:47800"), "{dom}");
    assert!(element(&dom, "name=\"code\"", ">").contains("value=\"ABCD2345\""));
    // Headless Chromium on Linux: the client first, the sign-in folded.
    let section = element(&dom, "id=\"client-install\"", ">");
    assert!(!section.contains("hidden"), "{section}");
    assert!(dom.contains("href=\"/i/ABCD2345/client\""), "{dom}");
    assert!(
        dom.contains("curl -fsSL http://192.168.1.50:47800/i/ABCD2345/install.sh | sh"),
        "{dom}"
    );
    assert!(dom.contains("Install client"), "{dom}");
    assert!(
        dom.contains("Use the client or this browser: the code works once."),
        "{dom}"
    );
    let folded = element(&dom, "id=\"browser-details\"", ">");
    assert!(!folded.contains("hidden"), "{folded}");
    assert_eq!(dom.matches("type=\"submit\"").count(), 1);
    assert_eq!(
        site.sent("POST", "/api/v1/auth/pair"),
        [json!({"code": "ABCD2345", "device": "tablet"})]
    );
    assert!(dom.contains("Code expired or used."), "{dom}");
}

#[test]
fn the_invite_page_without_a_package_is_the_sign_in_form_only() {
    if !present() {
        return;
    }
    covers!("F-WEB-03");
    let site = Site::new(THREE);
    let dom = site.dom("/i/ABCD2345", 3000);
    let section = element(&dom, "id=\"client-install\"", ">");
    assert!(section.contains("hidden"), "{section}");
    for folded in ["id=\"browser-details\"", "id=\"client-details\""] {
        let node = element(&dom, folded, ">");
        assert!(node.contains("hidden"), "{node}");
    }
    assert_eq!(dom.matches("type=\"submit\"").count(), 1);
    // No client offered: no sentence names one.
    assert!(dom.contains("The code works once."), "{dom}");
    assert!(!dom.contains("Use the client"), "{dom}");
}

#[test]
fn the_invite_page_folds_the_client_for_a_browser_that_is_not_linux() {
    if !present() {
        return;
    }
    covers!("F-WEB-03");
    // Android names Linux in its user agent too; neither gets the client
    // first. The page reads the user agent before anything else runs.
    for ua in [
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
        "Mozilla/5.0 (Linux; Android 14; K) AppleWebKit/537.36",
    ] {
        let site = Site::new(THREE);
        site.answer("GET", "/api/v1/hello", 200, hello_with_client());
        site.script(&format!(
            "Object.defineProperty(Navigator.prototype, 'userAgent', {{ get: () => {ua:?} }});"
        ));
        let dom = site.dom("/i/ABCD2345", 3000);
        let open = element(&dom, "id=\"client-details\"", ">");
        assert!(!open.contains("hidden"), "{ua}: {open}");
        let folded = element(&dom, "id=\"client-details\"", "</details>");
        assert!(folded.contains("id=\"client-install\""), "{ua}: {folded}");
        assert!(folded.contains("install.sh | sh"), "{ua}: {folded}");
        let browser = element(&dom, "id=\"browser-details\"", "</details>");
        assert!(browser.contains("hidden"), "{ua}: {browser}");
        assert!(!browser.contains("invite-form"), "{ua}: {browser}");
        assert_eq!(dom.matches("type=\"submit\"").count(), 1, "{ua}");
    }
}

/// Add device, stream-a ticked, Create code.
const NEW_CODE: &str = "after(800, '[data-action=\"devices.invite\"]');
    after(1100, '.m-dialog input[value=\"stream-a\"]');
    after(1300, '.m-dialog [data-action=\"devices.invite\"]');";

#[test]
fn devices_page_offers_the_client_for_a_new_device_with_a_package() {
    if !present() {
        return;
    }
    covers!("F-AUT-01", "F-PKG-04");
    let url = "http://192.168.1.50:47800/i/ABCD2345";
    let invite = json!({"code": "ABCD2345", "url": url, "urls": [url],
        "expires": 1800000900, "device": null});
    let s = devices_site();
    s.answer("GET", "/api/v1/hello", 200, hello_with_client());
    s.answer("POST", "/api/v1/auth/invite", 200, invite.clone());
    script(&s, NEW_CODE);
    let dom = page(&s, "devices", 3000);
    assert!(dom.contains("href=\"/client/podstage.AppImage\""), "{dom}");
    assert!(
        dom.contains("Download client (Linux / Steam Deck)"),
        "{dom}"
    );
    assert!(dom.contains(&format!("href=\"{url}/client\"")), "{dom}");
    let line = element(&dom, "aria-label=\"Or in a console:\"", ">");
    assert!(
        line.contains(&format!("value=\"curl -fsSL {url}/install.sh | sh\"")),
        "{line}"
    );

    // Without a package neither shows: the download would answer
    // no_client_package.
    let s = devices_site();
    s.answer("POST", "/api/v1/auth/invite", 200, invite);
    script(&s, NEW_CODE);
    let dom = page(&s, "devices", 3000);
    assert!(dom.contains("ABCD2345"), "{dom}");
    for gone in ["/client", "install.sh", "Download client"] {
        assert!(!dom.contains(gone), "{gone}: {dom}");
    }
}

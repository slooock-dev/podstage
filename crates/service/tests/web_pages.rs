//! The web pages of the shell, sign-in and Play, loaded in headless Chromium
//! over canned answers (`web_support`).

use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::web_support::{Site, fixture};

const PLAY: &str = "localStorage.setItem('podstage.mode', 'play');";
const THREE: &str = "three-sandboxes-one-running";

fn running() -> Value {
    fixture(THREE, "state")
}

/// The markup of the first element that carries `marker`, up to its close.
fn element<'a>(dom: &'a str, marker: &str, close: &str) -> &'a str {
    let at = dom
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker}: {dom}"));
    let start = dom[..at].rfind('<').expect("tag");
    let end = dom[at..].find(close).map_or(dom.len(), |e| at + e);
    &dom[start..end]
}

#[test]
fn the_shell_shows_the_host_and_one_tile_per_sandbox() {
    if !present() {
        return;
    }
    covers!("F-WEB-01", "F-WEB-04");
    let site = Site::new(THREE);
    site.script(PLAY);
    let dom = site.dom("/", 3000);
    for name in ["stream-a", "stream-b", "stream-c"] {
        assert!(dom.contains(&format!("tile:{name}")), "{name}: {dom}");
    }
    assert!(element(&dom, "data-key=\"tile:stream-b\"", "</button>").contains("running"));
    assert!(element(&dom, "data-key=\"tile:stream-a\"", "</button>").contains("ready"));
    assert!(dom.contains("tile:+"), "new-sandbox entry");
}

#[test]
fn the_bar_names_the_host_only_when_the_name_says_more_than_the_brand() {
    if !present() {
        return;
    }
    covers!("F-WEB-01");
    for (name, shown) in [
        ("podstage", false),
        (" PodStage ", false),
        ("example-game", true),
    ] {
        let mut hello = fixture("one-sandbox", "hello");
        hello["host"] = json!(name);
        let site = Site::new(THREE);
        site.answer("GET", "/api/v1/hello", 200, hello);
        let dom = site.dom("/", 3000);
        let bar = element(&dom, "id=\"bar\"", "</header>");
        assert!(bar.contains("class=\"brand\">podstage<"), "{bar}");
        assert!(!bar.contains("null"), "{name}: {bar}");
        assert_eq!(bar.contains("class=\"host\""), shown, "{name}: {bar}");
        assert!(
            !shown || bar.contains(&format!(">{name}<")),
            "{name}: {bar}"
        );
    }
}

#[test]
fn a_host_that_does_not_answer_says_so() {
    if !present() {
        return;
    }
    covers!("F-WEB-01");
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/hello", 503, json!(null));
    let dom = site.dom("/", 3000);
    assert!(dom.contains("The host does not answer."), "{dom}");
}

#[test]
fn a_running_session_screen_offers_stop_and_its_numbers() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let site = Site::new(THREE);
    site.script(&format!(
        "{PLAY} after(500, '[data-key=\"tile:stream-b\"]');"
    ));
    let dom = site.dom("/", 4000);
    assert!(!dom.contains("data-key=\"play\""), "{dom}");
    assert!(!dom.contains("0.11"), "{dom}");
    assert!(dom.contains("data-action=\"session.stop\""), "{dom}");
    assert!(dom.contains("Example Game"), "{dom}");
    assert!(dom.contains("60 FPS"), "{dom}");
    for gone in ["PIN", "sunshine", "moonshine"] {
        assert!(!dom.contains(gone), "{gone} is shown: {dom}");
    }
}

#[test]
fn a_ready_sandbox_has_no_stop() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let site = Site::new(THREE);
    site.script(&format!(
        "{PLAY} after(500, '[data-key=\"tile:stream-a\"]');"
    ));
    let dom = site.dom("/", 4000);
    assert!(!dom.contains("session.stop"), "{dom}");
    assert!(dom.contains("data-action=\"session.surface\""), "{dom}");
}

#[test]
fn a_blocked_sandbox_says_why_and_a_foreign_session_says_how_to_stop_it() {
    if !present() {
        return;
    }
    covers!("F-WEB-04", "F-WEB-05");
    let mut state = fixture(THREE, "state");
    state["sandboxes"][0]["status"] = json!("blocked");
    state["sandboxes"][0]["blockers"] = json!([{"code": "image_missing", "detail": "the session image is not built", "answers": []}]);
    state["sessions"][0]["foreign"] = json!(true);
    state["sessions"][0]["sandbox"] = json!(null);
    state["sessions"][0]["container"] = json!("podstage-runtime");
    state["sandboxes"][1]["status"] = json!("ready");
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/state", 200, state);
    site.script(PLAY);
    let dom = site.dom("/", 3000);
    assert!(element(&dom, "data-key=\"tile:stream-a\"", "</button>").contains("image missing"));
    assert!(dom.contains("podman stop podstage-runtime"), "{dom}");

    site.script(&format!(
        "{PLAY} after(500, '[data-key=\"tile:stream-a\"]');"
    ));
    let dom = site.dom("/", 4000);
    assert!(
        dom.contains(
            "The streaming image is missing or outdated. Build it, then start the session again."
        ),
        "{dom}"
    );
}

#[test]
fn a_held_stop_sends_the_start_it_saw() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let site = Site::new(THREE);
    site.answer("POST", "/api/v1/session/stop", 202, json!({"job": "j1"}));
    site.answer_partial("GET", "/api/v1/jobs/j1", 200, json!({"state": "done"}));
    site.script(&format!(
        "{PLAY} after(500, '[data-key=\"tile:stream-b\"]');
         setTimeout(() => document.dispatchEvent(new KeyboardEvent('keydown', {{key: 'y'}})), 1000);"
    ));
    site.dom("/", 4000);
    let sent = site.sent("POST", "/api/v1/session/stop");
    assert_eq!(sent, [json!({"sandbox": "stream-b", "since": 1799999000})]);
}

#[test]
fn the_surface_switch_patches_the_sandbox() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let site = Site::new(THREE);
    site.answer_partial("PATCH", "/api/v1/sandboxes/stream-a", 200, json!({}));
    site.script(&format!(
        "{PLAY} after(500, '[data-key=\"tile:stream-a\"]');
         after(1000, '[data-key=\"surface-next\"]');"
    ));
    site.dom("/", 4000);
    let sent = site.sent("PATCH", "/api/v1/sandboxes/stream-a");
    assert_eq!(sent, [json!({"surface": "podstage"})]);
}

#[test]
fn a_new_sandbox_is_created_by_name() {
    if !present() {
        return;
    }
    covers!("F-WEB-04");
    let site = Site::new(THREE);
    site.answer_partial(
        "POST",
        "/api/v1/sandboxes",
        201,
        json!({"name": "stream-d"}),
    );
    site.script(&format!(
        "{PLAY} after(500, '[data-key=\"tile:+\"]');
         setTimeout(() => {{ document.querySelector('.new-sandbox input').value = 'stream-d';
           document.querySelector('.new-sandbox button[type=submit]').click(); }}, 1000);"
    ));
    let dom = site.dom("/", 4000);
    assert_eq!(
        site.sent("POST", "/api/v1/sandboxes"),
        [json!({"name": "stream-d"})]
    );
    assert!(dom.contains("Sandbox stream-d created."), "{dom}");
}

#[test]
fn the_hint_shows_and_is_dismissed_once() {
    if !present() {
        return;
    }
    covers!("F-CFG-13");
    let mut state = running();
    state["hint"] = json!(true);
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/state", 200, state);
    site.answer("POST", "/api/v1/hint/dismiss", 200, json!({}));
    site.script(PLAY);
    let dom = site.dom("/", 3000);
    assert!(dom.contains("migrating-with-an-agent.md"), "{dom}");
    assert!(dom.contains("data-action=\"setup.hint_dismiss\""), "{dom}");

    site.script(&format!(
        "{PLAY} after(500, '[data-action=\"setup.hint_dismiss\"]');"
    ));
    let dom = site.dom("/", 3000);
    assert_eq!(site.sent("POST", "/api/v1/hint/dismiss").len(), 1);
    assert!(!dom.contains("migrating-with-an-agent.md"), "{dom}");
}

#[test]
fn the_catalog_follows_the_hosts_language() {
    if !present() {
        return;
    }
    covers!("F-WEB-14");
    let mut hello = fixture("one-sandbox", "hello");
    hello["lang"] = json!("de");
    let mut state = fixture(THREE, "state");
    state["sandboxes"][0]["status"] = json!("blocked");
    state["sandboxes"][0]["blockers"] =
        json!([{"code": "image_missing", "detail": "english detail", "answers": []}]);
    // A code without tile words reads "blocked", translated.
    state["sandboxes"][2]["status"] = json!("blocked");
    state["sandboxes"][2]["blockers"] =
        json!([{"code": "other_session", "detail": "english detail", "answers": []}]);
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/hello", 200, hello);
    site.answer("GET", "/api/v1/state", 200, state);
    site.script(PLAY);
    let dom = site.dom("/", 3000);
    let tile = element(&dom, "data-key=\"tile:stream-c\"", "</button>");
    assert!(tile.contains("blockiert"), "{tile}");

    site.script(&format!(
        "{PLAY} after(800, '[data-key=\"tile:stream-a\"]');"
    ));
    let dom = site.dom("/", 4000);
    assert!(
        dom.contains("Das Streaming-Image fehlt oder ist veraltet."),
        "{dom}"
    );
    assert!(dom.contains("lang=\"de\""), "{dom}");
}

fn hello_requests(on: bool) -> Value {
    let mut hello = fixture("one-sandbox", "hello");
    hello["access_requests"] = json!(on);
    hello
}

#[test]
fn the_login_page_pairs_with_a_code_and_names_a_wrong_one() {
    if !present() {
        return;
    }
    covers!("F-WEB-02");
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/hello", 200, hello_requests(false));
    site.answer(
        "POST",
        "/api/v1/auth/pair",
        401,
        json!({"error": {"code": "bad_code", "detail": ""}}),
    );
    site.script(
        "setTimeout(() => { const f = document.getElementById('login-form');
           f.elements.code.value = 'ABCD2345'; f.elements.device.value = 'tablet';
           f.querySelector('button[type=submit]').click(); }, 800);",
    );
    site.signed_out();
    let dom = site.dom("/login", 3000);
    assert_eq!(
        site.sent("POST", "/api/v1/auth/pair"),
        [json!({"code": "ABCD2345", "device": "tablet"})]
    );
    assert!(dom.contains("Wrong code."), "{dom}");
    assert!(dom.contains("podstage on podstage"), "{dom}");
    assert!(element(&dom, "id=\"request-access\"", ">").contains("hidden"));
}

#[test]
fn an_access_request_shows_the_check_number_and_polls() {
    if !present() {
        return;
    }
    covers!("F-WEB-02");
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/hello", 200, hello_requests(true));
    site.answer(
        "POST",
        "/api/v1/auth/request",
        200,
        json!({"id": "r1", "poll": "secret", "check": 42}),
    );
    site.answer(
        "POST",
        "/api/v1/auth/request/poll",
        200,
        json!({"state": "pending"}),
    );
    site.script(
        "setTimeout(() => { document.querySelector('[name=device]').value = 'tablet';
           document.querySelector('[data-role=request]').click(); }, 800);",
    );
    site.signed_out();
    let dom = site.dom("/login", 6000);
    assert!(dom.contains("Compare on the host: 42"), "{dom}");
    assert_eq!(
        site.sent("POST", "/api/v1/auth/request/poll").first(),
        Some(&json!({"id": "r1", "poll": "secret", "cookie": true}))
    );
}

#[test]
fn a_local_ticket_that_did_not_trade_leaves_one_line() {
    if !present() {
        return;
    }
    covers!("F-WEB-02");
    // The service serves the sign-in page at `/local`; the query with the
    // ticket leaves the history.
    let site = Site::new(THREE);
    site.signed_out();
    let dom = site.dom("/local?t=used", 3000);
    assert!(dom.contains("Run podstage open again."), "{dom}");
}

#[test]
fn keys_move_focus_and_a_destructive_answer_ignores_the_leftover_press() {
    if !present() {
        return;
    }
    covers!("F-WEB-13");
    let site = Site::new(THREE);
    site.script(
        "window.addEventListener('load', async () => {
           // app.mjs bound the keys already.
           const { deliberate } = await import('/static/js/focus.mjs');
           const out = [];
           const row = document.createElement('div');
           document.body.append(row);
           const make = (id) => { const b = document.createElement('button'); b.id = id;
             b.textContent = id; b.setAttribute('data-focus', ''); row.append(b); return b; };
           const a = make('a'), b = make('b'), c = make('c');
           c.setAttribute('data-back', ''); c.onclick = () => out.push('back');
           b.onclick = () => out.push('destroyed');
           deliberate(b);
           a.focus();
           const key = (k) => document.activeElement.dispatchEvent(
             new KeyboardEvent('keydown', { key: k, bubbles: true }));
           key('ArrowRight'); out.push(document.activeElement.id);
           b.click();
           setTimeout(() => { b.click(); key('Escape');
             document.body.dataset.result = out.join(','); }, 800);
         });",
    );
    let dom = site.dom("/", 4000);
    assert!(dom.contains("data-result=\"b,destroyed,back\""), "{dom}");
}

/// Opens the session screen of `name` over the state `change` made of the
/// running one, and returns the site and the document.
fn session_screen(name: &str, change: impl FnOnce(&mut Value)) -> (Site, String) {
    let mut state = running();
    change(&mut state);
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/state", 200, state);
    site.script(&format!("{PLAY} after(500, '[data-key=\"tile:{name}\"]');"));
    let dom = site.dom("/", 4000);
    (site, dom)
}

fn previews(site: &Site) -> Vec<String> {
    site.requests()
        .into_iter()
        .map(|(_, path, _)| path)
        .filter(|p| p.starts_with("/api/v1/session/preview.png"))
        .collect()
}

#[test]
fn a_session_without_a_kind_is_a_session() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let (_, dom) = session_screen("stream-b", |s| s["sessions"][0]["kind"] = json!(null));
    assert!(dom.contains("data-action=\"session.stop\""), "{dom}");
    assert!(!dom.contains("data-action=\"session.surface\""), "{dom}");
    assert!(dom.contains("Example Game"), "{dom}");
}

#[test]
fn a_session_podman_does_not_answer_for_says_so_and_can_be_stopped() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let (_, dom) = session_screen("stream-b", |s| {
        s["sessions"][0]["kind"] = json!(null);
        s["sessions"][0]["status"] = json!("no_answer");
    });
    assert!(
        element(&dom, "class=\"state-label", "</span>").contains("no answer"),
        "{dom}"
    );
    assert!(dom.contains("data-action=\"session.stop\""), "{dom}");
}

#[test]
fn a_runtime_session_is_not_the_sandboxes_session() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let (_, dom) = session_screen("stream-b", |s| {
        s["sessions"][0]["kind"] = json!("runtime");
        s["sandboxes"][1]["status"] = json!("ready");
    });
    assert!(!dom.contains("session.stop"), "{dom}");
}

#[test]
fn the_surface_is_locked_while_the_sandbox_runs() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let (_, dom) = session_screen("stream-b", |_| {});
    assert!(
        dom.contains("Stop the session to switch the surface."),
        "{dom}"
    );
    assert!(!dom.contains("data-action=\"session.surface\""), "{dom}");
}

#[test]
fn the_preview_is_read_for_a_live_session_only() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let (site, _) = session_screen("stream-a", |_| {});
    assert_eq!(previews(&site), Vec::<String>::new());

    let (site, _) = session_screen("stream-b", |_| {});
    assert_eq!(
        previews(&site).first().map(String::as_str),
        Some("/api/v1/session/preview.png?sandbox=stream-b")
    );

    for (preview, text) in [
        ("off", "Preview is off"),
        (
            "waiting",
            "Big Picture starts when the first client connects.",
        ),
    ] {
        let (site, dom) =
            session_screen("stream-b", |s| s["sessions"][0]["preview"] = json!(preview));
        assert_eq!(previews(&site), Vec::<String>::new(), "{preview}");
        assert!(dom.contains(text), "{preview}: {dom}");
    }
}

#[test]
fn a_waiting_session_says_what_it_waits_for() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let client = "Waiting for the first client.";
    let picture = "Big Picture starts when the first client connects.";
    let steam = "Steam is getting ready.";
    // The stream is null or idle until a client has launched the app.
    for (surface, has_steam, login, stream, expected) in [
        ("bigpicture", true, false, None, picture),
        ("bigpicture", true, false, Some("idle"), picture),
        ("bigpicture", true, false, Some("starting"), steam),
        ("bigpicture", true, false, Some("streaming"), steam),
        ("podstage", true, false, None, client),
        ("podstage", false, false, None, client),
        ("podstage", true, false, Some("starting"), client),
        ("bigpicture", true, true, None, steam),
    ] {
        let (_, dom) = session_screen("stream-b", |s| {
            let session = &mut s["sessions"][0];
            session["preview"] = json!("waiting");
            session["surface"] = json!(surface);
            session["steam"] = json!(has_steam);
            session["login"] = json!(login);
            if let Some(phase) = stream {
                session["stream"] = json!({"state": phase, "device": null, "since": 1799999000,
                    "mode": null, "codec": null});
            }
        });
        let case = format!("{surface} steam={has_steam} login={login} stream={stream:?}");
        for text in [client, picture, steam] {
            assert_eq!(dom.contains(text), text == expected, "{case} {text}: {dom}");
        }
    }
}

#[test]
fn a_blocked_tile_names_the_first_blocker_that_has_no_answer() {
    if !present() {
        return;
    }
    covers!("F-WEB-04");
    let mut state = running();
    state["sandboxes"][0]["status"] = json!("blocked");
    state["sandboxes"][0]["blockers"] = json!([
        {"code": "resolution_needed", "detail": "", "answers": ["resolution"]},
        {"code": "no_login", "detail": "", "answers": []},
    ]);
    state["sandboxes"][2]["status"] = json!("blocked");
    state["sandboxes"][2]["blockers"] =
        json!([{"code": "max_sessions", "detail": "", "answers": []}]);
    let site = Site::new(THREE);
    site.answer("GET", "/api/v1/state", 200, state);
    site.script(PLAY);
    let dom = site.dom("/", 3000);
    assert!(
        element(&dom, "data-key=\"tile:stream-a\"", "</button>").contains("no login"),
        "{dom}"
    );
    assert!(
        element(&dom, "data-key=\"tile:stream-c\"", "</button>").contains("blocked"),
        "{dom}"
    );
}

#[test]
fn a_starting_session_shows_no_preview_text() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let (site, dom) = session_screen("stream-b", |s| {
        s["sessions"][0]["status"] = json!("reserved");
        s["sessions"][0]["preview"] = json!("off");
    });
    assert!(!dom.contains("Preview is off"), "{dom}");
    assert!(
        element(&dom, "class=\"preview\"", ">").contains("hidden"),
        "{dom}"
    );
    assert_eq!(previews(&site), Vec::<String>::new());
}

#[test]
#[should_panic(expected = "off the contract")]
fn a_canned_answer_off_the_contract_fails() {
    covers!("T-API-24");
    Site::new(THREE).answer("GET", "/api/v1/games", 200, json!({"game": []}));
}

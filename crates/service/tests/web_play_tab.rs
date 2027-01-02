//! "Play here" in a browser without the Android app: the web UI's half over
//! canned answers (`web_support`) with a fake tab, and both halves in live
//! tabs against the service, over its own https and certificate.

use podstage_service::ServeOpts;
use podstage_testkit::browser::{self, present};
use podstage_testkit::fake_streamer::BROWSER_TOKEN;
use podstage_testkit::{covers, session_scene as scene};
use serde_json::{Value, json};

use std::net::TcpListener;
use std::sync::atomic::Ordering;

use crate::common::Request;
use crate::common::local;
use crate::common::manage::programs;
use crate::web_support::{Site, fixture};

const SCENARIO: &str = "three-sandboxes-one-running";
const PLAY: &str = "localStorage.setItem('podstage.mode', 'play');";
const HERE: &str = "[data-action=\"session.play_here\"]";
const KNOWN: &str = "localStorage.setItem('podstage.stream-tab', '1');";
const TOKEN: &str = "5ec5ec5ec5ec5ec5";

/// A fake of the tab `window.open` gives: the window of a frame. `opened`
/// lists the addresses, `told` what the tab was handed as `origin data`.
/// `say(data, origin, source)` is a message that arrives. `onopen` runs once
/// the tab is there, `page` is the origin the stream page has.
const TAB: &str = r#"
const page = `https://${location.host}`;
const marks = document.documentElement.dataset;
const mark = (name, text) => { marks[name] = (marks[name] || "") + text + " "; };
let onopen = () => {};
let tab = null;
let other = null;
window.open = (url, name) => {
  mark("opened", `${url} ${name}`);
  if (window.blocks) return null;
  other = document.body.appendChild(document.createElement("iframe")).contentWindow;
  const frame = document.body.appendChild(document.createElement("iframe"));
  tab = frame.contentWindow;
  tab.postMessage = (data, origin) => mark("told", `${origin} ${data}`);
  tab.close = () => { mark("closed", "yes"); frame.remove(); };
  setTimeout(() => onopen(), 50);
  return tab;
};
const say = (data, origin = page, source = tab) =>
  window.dispatchEvent(new MessageEvent("message", { data, origin, source }));
"#;

fn state() -> Value {
    let mut state = fixture(SCENARIO, "state");
    state["host"]["up"] = json!(true);
    state
}

/// The site with a stream page named by its own address.
fn site() -> Site {
    let site = Site::new(SCENARIO);
    site.answer("GET", "/api/v1/state", 200, state());
    site.answer(
        "POST",
        "/api/v1/session/connect",
        200,
        json!({"name": "podstage", "addresses": ["192.168.1.50"], "port": 47989, "app": "stream-a"}),
    );
    site.answer("POST", "/api/v1/session/stream", 200, ticket());
    hello(&site, &site.url("/").replacen("http://", "https://", 1));
    site
}

fn hello(site: &Site, page: &str) {
    let mut hello = fixture("one-sandbox", "hello");
    hello["stream_page"] = json!(page);
    site.answer("GET", "/api/v1/hello", 200, hello);
}

fn ticket() -> Value {
    json!({"sandbox": "stream-b", "url": format!("https://192.168.1.50:48111/stream?token={TOKEN}"),
        "cert_hash": "ab".repeat(32), "token": TOKEN})
}

/// The Play screen of `sandbox` with [`TAB`] and `script`, after its press on
/// "Play here".
fn press(site: &Site, sandbox: &str, script: &str) -> String {
    site.script(&format!(
        "{PLAY} {TAB} {script}
         after(500, '[data-key=\"tile:{sandbox}\"]'); after(1500, '{HERE}');"
    ));
    let dom = site.dom("/", 6000);
    // Not in the page, not in its address or storage.
    let shown = dom.replace(data(&dom, "told"), "");
    assert!(!shown.contains(TOKEN), "the token is in the page: {dom}");
    dom
}

fn data<'a>(dom: &'a str, name: &str) -> &'a str {
    let mark = format!("data-{name}=\"");
    let Some(at) = dom.find(&mark) else {
        return "";
    };
    dom[at + mark.len()..].split('"').next().unwrap_or("")
}

fn streams(site: &Site) -> Vec<Value> {
    site.sent("POST", "/api/v1/session/stream")
}

fn starts(site: &Site) -> Vec<Value> {
    site.sent("POST", "/api/v1/session/start")
}

#[test]
fn play_here_is_offered_where_the_host_names_a_page_of_this_address() {
    if !present() {
        return;
    }
    covers!("F-BRS-12", "F-BRS-07");
    let offers = |page: Option<&str>, script: &str| {
        let site = site();
        if let Some(page) = page {
            hello(&site, page);
        }
        site.script(&format!(
            "{PLAY} {script} after(500, '[data-key=\"tile:stream-b\"]');"
        ));
        let dom = site.dom("/", 4000);
        assert!(dom.contains("data-action=\"session.stop\""), "{dom}");
        dom.contains("data-action=\"session.play_here\"")
    };
    assert!(offers(None, ""));
    // Another host, another port, no https, no address.
    for page in [
        "https://192.0.2.9:47800/",
        "https://127.0.0.1:1/",
        "http://127.0.0.1/",
        "nonsense",
    ] {
        assert!(!offers(Some(page), ""), "{page}");
    }
    // In the Android app its own page alone counts.
    assert!(!offers(
        None,
        "window.podstageAndroid = { postMessage: () => {} };"
    ));
    // A browser without the features, on an address where they show.
    assert!(!offers(None, "delete window.WebTransport;"));
    assert!(!offers(None, "delete window.VideoDecoder;"));
}

#[test]
fn the_ticket_is_asked_for_once_the_page_runs_and_goes_to_its_origin() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    let site = site();
    let dom = press(
        &site,
        "stream-b",
        &format!(
            "{KNOWN} onopen = () => {{
               say({{ type: 'ready', hz: 119.88 }});
               say({{ type: 'ready', hz: 30 }});
               setTimeout(() => {{ say({{ type: 'ready', hz: 30 }});
                 mark('kept', JSON.stringify(localStorage) + JSON.stringify(sessionStorage) + location.href); }}, 1000);
             }};"
        ),
    );
    let page = site.url("/").replacen("http://", "https://", 1);
    assert_eq!(data(&dom, "opened"), format!("{page} _blank "));
    let sent = streams(&site);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["sandbox"], "stream-b");
    assert_eq!(sent[0]["kind"], "browser");
    assert_eq!(sent[0]["mode"]["fps"], 120);
    assert!(starts(&site).is_empty());
    let told = data(&dom, "told").replace("&quot;", "\"");
    let (origin, handed) = told.trim().split_once(' ').unwrap();
    assert_eq!(origin, page.trim_end_matches('/'));
    assert_eq!(serde_json::from_str::<Value>(handed).unwrap(), ticket());
    assert_eq!(data(&dom, "closed"), "");
    assert!(data(&dom, "kept").contains("podstage.stream-tab"), "{dom}");
}

#[test]
fn a_message_from_another_origin_or_another_tab_asks_for_no_ticket() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    for wrong in [
        "say({ type: 'ready', hz: 60 }, location.origin)",
        "say({ type: 'ready', hz: 60 }, 'https://evil.example')",
        "say({ type: 'ready', hz: 60 }, `https://${location.hostname}`)",
        "say({ type: 'ready', hz: 60 }, 'null')",
        "say({ type: 'ready', hz: 60 }, page, other)",
        "say({ type: 'ready', hz: 60 }, page, window)",
        "say({ type: 'ready', hz: 60 }, page, null)",
        "say({ type: 'other' })",
        "say('ready')",
        "say(null)",
    ] {
        let site = site();
        let dom = press(
            &site,
            "stream-b",
            &format!("{KNOWN} onopen = () => {wrong};"),
        );
        assert!(streams(&site).is_empty(), "{wrong}");
        assert_eq!(data(&dom, "told"), "", "{wrong}");
        assert!(dom.contains("The stream starts there."), "{wrong}: {dom}");
    }
}

#[test]
fn the_first_time_a_dialog_explains_the_warning() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    let unread = site();
    let focus = "setTimeout(() => mark('focus', document.activeElement.dataset.action), 2500);";
    let dom = press(&unread, "stream-b", focus);
    assert_eq!(data(&dom, "focus"), "session.open_tab ", "{dom}");
    assert!(dom.contains("so the browser warns"), "{dom}");
    assert!(dom.contains("Firefox from version 155"), "{dom}");
    assert_eq!(data(&dom, "opened"), "");
    // Read, and the page runs: the browser is known from then on.
    let read = site();
    let open = "after(2500, '[data-action=\"session.open_tab\"]');
      onopen = () => { say({ type: 'ready', hz: 60 });
        mark('known', localStorage.getItem('podstage.stream-tab')); };";
    let dom = press(&read, "stream-b", open);
    assert_eq!(data(&dom, "known"), "1 ", "{dom}");
    assert_eq!(streams(&read).len(), 1);
    // Turned back at the warning: explained again the next time.
    let back = site();
    let dom = press(
        &back,
        "stream-b",
        "after(2500, '[data-action=\"session.open_tab\"]');
         onopen = () => { tab.close(); mark('known', localStorage.getItem('podstage.stream-tab')); };",
    );
    assert_eq!(data(&dom, "known"), "null ", "{dom}");
}

#[test]
fn a_tab_that_closes_or_is_blocked_starts_nothing_and_says_so() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    // Over a sandbox without a session: a start would be the first call.
    let closed = site();
    let dom = press(
        &closed,
        "stream-a",
        &format!("{KNOWN} onopen = () => tab.close();"),
    );
    assert!(dom.contains("The stream page did not open."), "{dom}");
    assert!(starts(&closed).is_empty() && streams(&closed).is_empty());
    let blocked = site();
    let dom = press(
        &blocked,
        "stream-a",
        &format!("{KNOWN} window.blocks = true;"),
    );
    assert!(dom.contains("The browser blocked the new tab."), "{dom}");
    assert!(starts(&blocked).is_empty() && streams(&blocked).is_empty());
}

#[test]
fn an_idle_sandbox_starts_once_the_page_runs() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    let site = site();
    site.answer("POST", "/api/v1/session/start", 202, json!({"job": "j1"}));
    site.answer_partial("GET", "/api/v1/jobs/j1", 200, json!({"state": "done"}));
    let dom = press(
        &site,
        "stream-a",
        &format!("{KNOWN} onopen = () => say({{ type: 'ready', hz: 60 }});"),
    );
    assert_eq!(starts(&site), [json!({"sandbox": "stream-a"})], "{dom}");
    assert_eq!(streams(&site).len(), 1, "{dom}");
    assert_ne!(data(&dom, "told"), "", "{dom}");
}

#[test]
fn a_refused_ticket_closes_the_tab_and_is_explained_here() {
    if !present() {
        return;
    }
    covers!("F-BRS-12", "F-BRS-05");
    let site = site();
    site.answer(
        "POST",
        "/api/v1/session/stream",
        409,
        json!({"error": {"code": "busy", "detail": "", "in_use_by": "tablet"}}),
    );
    let dom = press(
        &site,
        "stream-b",
        &format!("{KNOWN} onopen = () => say({{ type: 'ready', hz: 60 }});"),
    );
    assert!(dom.contains("tablet"), "{dom}");
    assert_eq!(data(&dom, "closed"), "yes ", "{dom}");
    assert_eq!(data(&dom, "told"), "", "{dom}");
}

#[test]
fn a_browser_that_cannot_play_is_remembered_until_its_next_version() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    let cannot = "This browser cannot play the stream.";
    let site1 = site();
    let dom = press(
        &site1,
        "stream-b",
        &format!("{KNOWN} onopen = () => say({{ type: 'unsupported' }});"),
    );
    assert!(streams(&site1).is_empty());
    assert!(dom.contains(cannot), "{dom}");
    assert!(!dom.contains("data-action=\"session.play_here\""), "{dom}");
    // The tab says why; it stays.
    assert_eq!(data(&dom, "closed"), "");
    let kept = |agent: &str| {
        let site = site();
        site.script(&format!(
            "{PLAY} localStorage.setItem('podstage.stream-cannot', {agent});
             after(500, '[data-key=\"tile:stream-b\"]');"
        ));
        site.dom("/", 4000).contains(cannot)
    };
    assert!(kept("navigator.userAgent"));
    assert!(!kept("'an older version'"));
}

/// Both halves in live tabs: the web UI of the service over http, the press,
/// the stream page over the service's own https with its own certificate, the
/// ticket of a streamer, the connection the page opens with it, the end and
/// the way back.
#[test]
fn a_browser_plays_over_the_services_own_https() {
    covers!("F-BRS-06", "F-BRS-10", "F-BRS-11", "F-BRS-12");
    // The person who goes on past the warning.
    let Some(browser) = browser::open_with(&["--ignore-certificate-errors"]) else {
        return;
    };
    let s = scene::bare(20400);
    s.w.sandbox("stream-a").logged_in("player_one");
    let me = std::process::id();
    s.init_pid.store(me, Ordering::SeqCst);
    s.procs.add_complete(me, "fake-streamer");
    s.runs();
    s.w.run().on("journalctl", [""; 0]).ok("");
    programs(&s.w);
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    s.config_with(
        "steam = true",
        "",
        &format!("\n[web]\nlan = false\nport = {port}\n"),
    );
    let svc = podstage_service::start(s.ctx.clone(), ServeOpts::default()).expect("start");
    let signed_in = local(&svc, &Request::post("/api/v1/auth/local-ticket", "{}")).json();

    let ui = browser.page();
    ui.goto(signed_in["url"].as_str().unwrap());
    // No Moonlight head runs here: the page is told one does. The ticket is
    // held back until the test looked at the waiting tab.
    ui.eval(
        "(() => { const real = window.fetch; window.go = new Promise((r) => { window.release = r; });
           window.fetch = async (url, init) => {
             if (String(url).endsWith('session/stream')) await window.go;
             const answer = await real(url, init);
             if (!String(url).endsWith('/state')) return answer;
             const state = await answer.json(); state.host.up = true;
             return new Response(JSON.stringify(state), { status: answer.status, headers: answer.headers });
           }; })()",
    );
    ui.click_on("#mode-switch");
    ui.click_on("[data-key=\"tile:stream-a\"]");
    // The Moonlight lines come last and move the button: a press during that
    // redraw is lost.
    ui.wait_for("#play .connect");
    ui.click("session.play_here");
    // A dialog's answer takes no press from its first 600 ms.
    ui.wait_for("[data-action=\"session.open_tab\"]");
    std::thread::sleep(std::time::Duration::from_millis(800));
    ui.click("session.open_tab");
    let tab = ui.popup();
    let secure = format!("https://127.0.0.1:{port}");
    tab.wait_until("document.querySelector('#end p')?.textContent.startsWith('Waiting')");
    assert_eq!(tab.eval("location.href"), json!(format!("{secure}/")));
    assert_eq!(tab.eval("isSecureContext"), json!(true));
    // The page reaches its own files and the stream. The API answers a
    // device by its token here: the web UI's cookie is no key.
    let reach = |url: &str| {
        tab.eval(&format!(
            "fetch({url:?}, {{ credentials: 'include' }}).then((r) => String(r.status), () => 'blocked')"
        ))
    };
    assert_eq!(
        reach(&format!("http://127.0.0.1:{port}/api/v1/state")),
        "blocked"
    );
    assert_eq!(reach("/api/v1/state"), "401");
    assert_eq!(reach("https://192.0.2.1/"), "blocked");
    assert_eq!(tab.eval("document.cookie"), json!(""));
    // What the connection is opened with, and whether the policy lets it out.
    tab.eval(
        "(() => { window.stopped = []; window.asked = [];
           document.addEventListener('securitypolicyviolation', (e) => stopped.push(e.blockedURI));
           const Real = window.WebTransport;
           window.WebTransport = class extends Real { constructor(url, options) {
             super(url, options); asked.push([new URL(url).origin, options.serverCertificateHashes[0].value.length]); } };
         })()",
    );
    ui.eval("window.release()");
    // The fake streamer has no QUIC side: the connection fails, and the page
    // says so and leads back.
    tab.wait_until("asked.length === 1");
    assert_eq!(tab.eval("asked[0][1]"), json!(32));
    tab.wait_until("document.querySelector('#end p[role=alert]')");
    assert_eq!(tab.eval("stopped"), json!([]));
    assert_eq!(tab.eval("window.opener"), json!(null));
    let text = tab.text("#end p");
    assert!(
        text.contains("The stream connection to 127.0.0.1"),
        "{text}"
    );
    for (page, name) in [(&tab, "the tab"), (&ui, "the web UI")] {
        let kept = page.eval(
            "document.documentElement.outerHTML + location.href + JSON.stringify(localStorage)
               + JSON.stringify(sessionStorage)",
        );
        assert!(!kept.as_str().unwrap().contains(BROWSER_TOKEN), "{name}");
    }
    let streamers = s.streamers.lock().unwrap();
    assert_eq!(streamers[0].browsers().len(), 1);
    drop(streamers);
    // Loaded again, the tab asks for nothing and says what to do.
    tab.goto(&format!("{secure}/"));
    let text = tab.text("#end p");
    assert!(
        text.contains("Press Play here in podstage again."),
        "{text}"
    );
    let streamers = s.streamers.lock().unwrap();
    assert_eq!(streamers[0].browsers().len(), 1);
    drop(streamers);
    // A second press needs no dialog, and "Back" closes its tab.
    tab.eval("setTimeout(() => window.close())");
    ui.wait_popup_closed();
    ui.click("session.play_here");
    let tab = ui.popup();
    tab.wait_until("document.querySelector('#end p[role=alert]')");
    tab.click_on("#end button");
    ui.wait_popup_closed();
    svc.stop().expect("stop");
}

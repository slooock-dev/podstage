//! The page in a browser tab: a fake web UI stands behind it as
//! `window.opener`. What the page says to it and to which origin, whose
//! ticket it takes, how often, and what a tab without one shows.

use podstage_testkit::browser::present;
use podstage_testkit::covers;

use super::{TOKEN, data, handed, page_after, ticket};

/// No app object, and a web UI behind the tab: the window of a frame, whose
/// `postMessage` is recorded as `type>origin` on `data-told`. `give(data,
/// origin, source)` is a message that arrives, `web` the web UI's origin.
/// `heard()` runs when the page says something.
const OPENER: &str = r#"
Object.defineProperty(window, "podstagePlayer", { get: () => undefined });
const behind = document.createElement("iframe");
document.documentElement.append(behind);
const other = document.createElement("iframe");
document.documentElement.append(other);
const web = `http://${location.host}`;
window.opener = behind.contentWindow;
let heard = () => {};
behind.contentWindow.postMessage = (message, target) => {
  const data = document.documentElement.dataset;
  data.told = (data.told || "") + `${message.type}>${target} `;
  if (message.type === "ready") data.hz = String(message.hz);
  setTimeout(() => heard(message), 0);
};
const give = (data, origin, source) =>
  window.dispatchEvent(new MessageEvent("message", { data, origin, source }));
"#;

/// A server that takes the stream and says nothing more.
const PLAYS: &str = r#"[5, "something new"]"#;

/// The page with [`OPENER`] and then `then` in front.
fn tab(lang: &str, then: &str) -> String {
    page_after(&format!("{OPENER}\n{then}"), lang, "null", PLAYS)
}

/// The origins of the messages, without the harness's port.
fn told(dom: &str) -> String {
    let told = data(dom, "told");
    let mut words: Vec<String> = Vec::new();
    for one in told.split_whitespace() {
        let (kind, target) = one.split_once("&gt;").or(one.split_once('>')).unwrap();
        assert!(target.starts_with("http://127.0.0.1:"), "{told}");
        words.push(kind.to_owned());
    }
    words.join(" ")
}

#[test]
fn a_tab_says_ready_to_the_web_ui_and_plays_the_ticket_it_hands_over() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    let give = format!(
        "heard = () => {{ give({}, web, behind.contentWindow);
           document.documentElement.dataset.opener = String(window.opener);
           document.documentElement.dataset.address = location.pathname + location.search + location.hash;
           document.documentElement.dataset.kept = JSON.stringify(sessionStorage); }};",
        ticket()
    );
    let dom = tab("en", &give);
    assert_eq!(told(&dom), "ready", "{dom}");
    assert_eq!(data(&dom, "opened"), "true", "{dom}");
    assert!(dom.contains("data-start="), "{dom}");
    // Whatever the tab shows later has no hold on the web UI.
    assert_eq!(data(&dom, "opener"), "null");
    assert_eq!(data(&dom, "address"), "/index.html");
    assert!(data(&dom, "kept").contains("stream-taken"), "{dom}");
    assert!(!data(&dom, "kept").contains(&TOKEN[..8]), "{dom}");
    let hz = data(&dom, "hz");
    assert!(
        hz == "null" || hz.parse::<f64>().is_ok_and(|hz| hz > 1.0),
        "{hz}"
    );
}

#[test]
fn only_a_browser_gets_the_desks_controls() {
    if !present() {
        return;
    }
    covers!("F-BRS-13");
    // A server that says nothing: the stream's page stays up.
    let give = format!(
        "{OPENER} heard = () => give({}, web, behind.contentWindow);",
        ticket()
    );
    for (dom, desk) in [
        (page_after(&give, "en", "null", "[]"), true),
        (page_after("", "en", &ticket(), "[]"), false),
    ] {
        assert!(dom.contains("data-act=\"disconnect\""), "{dom}");
        assert_eq!(dom.contains("data-act=\"fullscreen\""), desk, "{dom}");
        assert_eq!(dom.contains("stream-note"), desk, "{dom}");
        assert_eq!(dom.contains("Click the picture for sound"), desk, "{dom}");
    }
}

#[test]
fn a_message_from_another_origin_or_another_window_opens_nothing() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    // Each is wrong in one way only.
    for wrong in [
        "https://${location.host}|behind.contentWindow",
        "http://evil.example|behind.contentWindow",
        "http://${location.hostname}|behind.contentWindow",
        "null|behind.contentWindow",
        "http://${location.host}|other.contentWindow",
        "http://${location.host}|window",
        "http://${location.host}|null",
    ] {
        let (origin, source) = wrong.split_once('|').unwrap();
        let dom = tab(
            "en",
            &format!("heard = () => give({}, `{origin}`, {source});", ticket()),
        );
        assert_eq!(data(&dom, "opened"), "", "{wrong}");
        assert_eq!(told(&dom), "ready", "{wrong}");
        assert!(dom.contains("Waiting for podstage"), "{wrong}: {dom}");
    }
    // An object is no ticket either, and does not use the page up.
    let dom = tab(
        "en",
        &format!(
            "heard = () => {{ give({{}}, web, behind.contentWindow);
               give({}, web, behind.contentWindow); }};",
            ticket()
        ),
    );
    assert_eq!(data(&dom, "opened"), "true", "{dom}");
}

#[test]
fn a_tab_takes_one_ticket() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    // The second names another path: the fake would mark it as opened wrong.
    let second = handed(
        "https://192.168.1.50:48111/stream?token=00",
        &"00".repeat(32),
    );
    let dom = tab(
        "en",
        &format!(
            "heard = () => {{ give({}, web, behind.contentWindow);
               give({second}, web, behind.contentWindow);
               setTimeout(() => give({second}, web, behind.contentWindow), 500); }};",
            ticket()
        ),
    );
    assert_eq!(data(&dom, "opened"), "true", "{dom}");
    // A wrong first one is the one it takes: no second try.
    let dom = tab(
        "en",
        &format!(
            "heard = () => {{ give('nonsense', web, behind.contentWindow);
               give({}, web, behind.contentWindow); }};",
            ticket()
        ),
    );
    assert_eq!(data(&dom, "opened"), "", "{dom}");
    assert!(
        dom.contains("podstage handed over no stream ticket."),
        "{dom}"
    );
}

/// The parts every tab without a web UI shows: what to do, where, and how it
/// may have come here.
fn alone(dom: &str, text: &str) {
    assert!(dom.contains(text), "{dom}");
    assert_eq!(told(dom), "", "{dom}");
    assert_eq!(data(dom, "opened"), "", "{dom}");
    assert!(
        dom.contains("class=\"btn\" href=\"http://127.0.0.1:"),
        "{dom}"
    );
    assert!(dom.contains("changed http to https"), "{dom}");
}

#[test]
fn a_tab_without_a_web_ui_or_loaded_again_says_what_to_do() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    let by_hand =
        "This page plays the stream podstage hands over. Open podstage and press Play here.";
    alone(&tab("en", "window.opener = null;"), by_hand);
    // The web UI's tab closed before this one loaded.
    alone(&tab("en", "behind.remove();"), by_hand);
    alone(
        &tab("en", "sessionStorage.setItem('stream-taken', '1');"),
        "This tab's stream is over. Press Play here in podstage again.",
    );
    let dom = tab("de-DE", "window.opener = null;");
    assert!(
        dom.contains("Öffne podstage und drücke Hier spielen."),
        "{dom}"
    );
}

#[test]
fn a_tab_whose_web_ui_closes_stops_waiting() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    let dom = tab(
        "en",
        &format!(
            "heard = () => {{ const gone = behind.contentWindow; behind.remove();
               setTimeout(() => give({}, web, gone), 1500); }};",
            ticket()
        ),
    );
    assert_eq!(told(&dom), "ready", "{dom}");
    assert_eq!(data(&dom, "opened"), "", "{dom}");
    assert!(
        dom.contains("The podstage page behind this tab is gone."),
        "{dom}"
    );
}

#[test]
fn a_browser_that_leads_back_here_is_not_sent_round_again() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    let left = |ago: u32| {
        format!(
            "window.opener = null; sessionStorage.setItem('stream-left', String(Date.now() - {ago}));"
        )
    };
    let dom = tab("en", &left(2000));
    assert!(dom.contains("lands on this page again"), "{dom}");
    assert!(dom.contains("Always use secure connections"), "{dom}");
    assert!(dom.contains("HTTPS-Only Mode"), "{dom}");
    assert!(!dom.contains("href=\"http://"), "a link: {dom}");
    // Another day it is a tab like any other.
    alone(&tab("en", &left(3_600_000)), "This page plays the stream");
}

#[test]
fn a_browser_without_the_features_is_told_and_gets_no_ticket() {
    if !present() {
        return;
    }
    covers!("F-BRS-12");
    for lacks in [
        // WebTransport that ignores the certificate's hash.
        "const Plain = class { constructor(url) { throw new Error(url); } };
         Object.defineProperty(window, 'WebTransport', { get: () => Plain });",
        "Object.defineProperty(window, 'WebTransport', { get: () => undefined });",
        "const None = class { static async isConfigSupported() { return { supported: false }; } };
         Object.defineProperty(window, 'VideoDecoder', { get: () => None });",
        "Object.defineProperty(window, 'VideoDecoder', { get: () => undefined });",
    ] {
        let dom = tab(
            "en",
            &format!(
                "{lacks} heard = () => give({}, web, behind.contentWindow);",
                ticket()
            ),
        );
        assert_eq!(told(&dom), "unsupported", "{lacks}");
        assert_eq!(data(&dom, "opened"), "", "{lacks}");
        assert!(
            dom.contains("Chrome, Edge and Firefox from version 155 can."),
            "{lacks}: {dom}"
        );
    }
}

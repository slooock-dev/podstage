//! What the head serves: the GameStream core and none of the stream
//! library's other routes, `/serverinfo` with the GameStream fields alone
//! (S9), and no second device beside the one that streams (S13).

use std::time::Duration;

use podstage_testkit::covers;
use serde_json::json;

use super::fixture::{LOOPBACK, TestHead, steamdeck, stranger, tablet};
use super::launch::resume_path;
use super::moonlight::{Answer, Moonlight, http, http_method, https_anonymous};
use super::service::{Service, app, device};

/// Requests over HTTPS that reach none of the head's routes: the library's
/// PAKE, clipboard, power, metrics, probes and native API (the guest list
/// among it), the core paths with another method, and variants of core
/// paths.
const HTTPS_EXTRAS: &[(&str, &str)] = &[
    ("POST", "/access/v1/pake/start"),
    ("POST", "/access/v1/pake/finish"),
    ("GET", "/api/hardware-metrics"),
    ("GET", "/bitrate"),
    ("GET", "/actions/clipboard"),
    ("POST", "/actions/clipboard"),
    ("GET", "/api/network-path"),
    ("GET", "/power-actions/v1"),
    ("POST", "/power-actions/v1/sleep"),
    ("GET", "/power-actions/v1/sleep"),
    ("GET", "/bandwidth-probe"),
    ("GET", "/pyrowave-bandwidth-probe"),
    ("GET", "/pyrowave-udp-probe"),
    ("GET", "/api/native/v1/wake"),
    ("GET", "/api/native/v1/files"),
    ("POST", "/api/native/v1/files/content"),
    ("GET", "/api/native/v1/folders"),
    ("GET", "/api/native/v1/folders/x"),
    ("GET", "/api/native/v1/dvr/clips/1/content"),
    ("GET", "/api/native/v1/capabilities"),
    ("GET", "/api/native/v1/session"),
    // The guest list and the answer to a join (S13).
    ("GET", "/api/native/v1/session/guests"),
    ("POST", "/api/native/v1/session/guests/approve"),
    ("GET", "/pin"),
    ("HEAD", "/serverinfo"),
    ("OPTIONS", "/serverinfo"),
    ("HEAD", "/applist"),
    ("OPTIONS", "/launch"),
    ("POST", "/launch"),
    ("POST", "/pair"),
    ("GET", "/serverinfo/"),
    ("GET", "/ServerInfo"),
    ("GET", "//serverinfo"),
    ("GET", "/server%69nfo"),
    ("GET", "/serverinfo;x"),
    ("GET", "/launch/"),
];

/// The same over plain HTTP: the library's PIN page and form, and the
/// core paths with another method.
const HTTP_EXTRAS: &[(&str, &str)] = &[
    ("GET", "/pin"),
    ("POST", "/submit-pin"),
    ("HEAD", "/serverinfo"),
    ("OPTIONS", "/pair"),
    ("GET", "/applist"),
];

/// The fields of the GameStream `/serverinfo` answer, in order.
const SERVERINFO_FIELDS: [&str; 14] = [
    "hostname",
    "appversion",
    "GfeVersion",
    "uniqueid",
    "HttpsPort",
    "ExternalPort",
    "mac",
    "MaxLumaPixelsHEVC",
    "LocalIP",
    "ServerCodecModeSupport",
    "SupportedDisplayMode",
    "PairStatus",
    "currentgame",
    "state",
];

/// The element names of an XML answer in order, `root` left out.
fn elements(answer: &Answer) -> Vec<String> {
    answer
        .text()
        .split('<')
        .skip(1)
        .filter(|part| !part.starts_with('/') && !part.starts_with('?'))
        .filter_map(|part| part.split(['>', ' ']).next().map(str::to_owned))
        .filter(|name| name != "root")
        .collect()
}

/// Every route the head does not serve answers 404 before its access
/// check, to a client without a certificate and to an unpaired one alike,
/// not 401, 403 or `not_paired`: an answer after the check says the route
/// exists, and a route placed in the core by mistake is served without a
/// sign. A paired device gets the same 404.
#[test]
fn the_head_answers_404_for_every_upstream_extra() {
    covers!("F-HST-02");
    let t = TestHead::start();
    let (deck, other) = (steamdeck(), stranger());
    let mut svc = Service::subscribed(&t.socket());
    svc.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    svc.apps(vec![app(1001, "stream-a", Some(&deck.fingerprint))]);
    let closed = |answer: Answer, who: &str, method: &str, path: &str| {
        let text = answer.text();
        assert_eq!(answer.status, 404, "{who}: {method} {path}: {text}");
        assert!(
            !text.contains("not_paired"),
            "{who}: {method} {path}: {text}"
        );
    };
    let https = t.https_port();
    for &(method, path) in HTTPS_EXTRAS {
        let anonymous = https_anonymous(LOOPBACK, https, method, path);
        closed(anonymous, "no certificate", method, path);
        let unpaired = other.https_method(LOOPBACK, https, method, path);
        closed(unpaired, "unpaired", method, path);
        let paired = deck.https_method(LOOPBACK, https, method, path);
        closed(paired, "paired", method, path);
    }
    for &(method, path) in HTTP_EXTRAS {
        let plain = http_method(LOOPBACK, t.http_port(), method, path);
        closed(plain, "plain HTTP", method, path);
    }
    // The core is there: its access check refuses a client without a
    // certificate and lets the paired device through.
    let refused = https_anonymous(LOOPBACK, https, "GET", "/applist");
    assert_eq!(refused.status, 401, "{}", refused.text());
    assert_eq!(deck.https(LOOPBACK, https, "/applist").status, 200);
    assert!(svc.next_call(Duration::from_millis(300)).is_none());
}

/// `/serverinfo` carries the GameStream fields and no other, over HTTP and
/// HTTPS, paired or not: a client that reads one of the library's own
/// fields (permissions, power, native API, extensions) would call routes
/// the head does not have.
#[test]
fn serverinfo_has_only_the_gamestream_fields() {
    covers!("F-HST-02");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = Service::connect(&t.socket());
    svc.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    svc.apps(vec![app(1001, "stream-a", Some(&deck.fingerprint))]);
    let https = t.https_port();
    for (who, info) in [
        ("plain HTTP", http(LOOPBACK, t.http_port(), "/serverinfo")),
        (
            "no certificate",
            https_anonymous(LOOPBACK, https, "GET", "/serverinfo"),
        ),
        ("unpaired", stranger().https(LOOPBACK, https, "/serverinfo")),
        ("paired", deck.https(LOOPBACK, https, "/serverinfo")),
    ] {
        assert_eq!(info.status, 200, "{who}: {}", info.text());
        assert_eq!(elements(&info), SERVERINFO_FIELDS, "{who}: {}", info.text());
    }
}

/// A second device's `/resume` while another device streams gets
/// podstage's answer and reaches nobody: the relay resumes only the
/// device the app list names as streaming. Upstream's own `/resume` would
/// let it stream the game beside the owner.
#[test]
fn a_second_device_s_resume_gets_podstage_s_answer() {
    covers!("F-HST-05");
    let t = TestHead::start();
    let (deck, tab) = (steamdeck(), tablet());
    let mut svc = Service::subscribed(&t.socket());
    svc.devices(vec![
        device("0000000a", "steamdeck", &deck, json!("all")),
        device("0000000b", "tablet", &tab, json!("all")),
    ]);
    svc.apps(vec![
        app(1001, "stream-a", None),
        app(1002, "stream-b", Some(&deck.fingerprint)),
    ]);

    let answer = tab.https(LOOPBACK, t.https_port(), &resume_path());
    assert_eq!(answer.root_status().0, "409", "{}", answer.text());
    assert!(answer.tag("sessionUrl0").is_none(), "{}", answer.text());
    let call = svc.next_call(Duration::from_millis(300));
    assert!(call.is_none(), "a call reached the service: {call:?}");
    let game = |ml: &Moonlight| {
        ml.https(LOOPBACK, t.https_port(), "/serverinfo")
            .tag("currentgame")
    };
    assert_eq!(game(&deck).as_deref(), Some("1002"));
    assert_eq!(game(&tab).as_deref(), Some("0"));
}

//! The Sessions page's stream, quality and notice lines, loaded in
//! headless Chromium over canned answers (`web_support`).

// The tab row of the Sessions page.
#[path = "web_session/tabs.rs"]
mod tabs;

use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage;
use crate::manage::*;
use crate::web_support::{Site, fixture};

fn streaming(change: impl FnOnce(&mut Value)) -> Site {
    let s = site();
    let mut state = state();
    state["host"]["up"] = json!(true);
    state["sessions"][0]["stream"] = json!({"state": "streaming", "device": "tablet",
        "since": 1, "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": "hevc"});
    state["sessions"][0]["quality"] = json!({"fps": 59.6, "bitrate_kbps": 20000.0,
        "encode_ms": 3.24, "round_trip_ms": 8.2, "loss_percent": 2.5, "hint": "network"});
    change(&mut state);
    s.answer("GET", "/api/v1/state", 200, state);
    s
}

#[test]
fn sessions_page_shows_quality_and_hint() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(&streaming(|_| {}), "session", 3000);
    for (caption, expected) in [
        ("Device", "tablet"),
        ("Resolution", "1280x800"),
        ("Frame rate", "60 fps"),
        ("Codec", "HEVC"),
        ("Stream FPS", "60 fps"),
        ("Bitrate", "20.0 Mbit/s"),
        ("Encode time", "3.2 ms"),
        ("Round trip", "8 ms"),
        ("Loss", "2.5 %"),
    ] {
        assert_eq!(value(&dom, caption), Some(expected), "{caption}: {dom}");
    }
    // Lost packets are a figure, no warning.
    assert!(!dom.contains("Packets get lost"), "{dom}");
    let dom = page(
        &streaming(|s| s["sessions"][0]["quality"]["hint"] = json!("host")),
        "session",
        3000,
    );
    assert!(dom.contains("The host encodes slower"), "{dom}");
}

/// A second device beside the one that plays: one line on both views, and
/// none without it.
#[test]
fn the_second_device_is_named_while_it_is_there() {
    if !present() {
        return;
    }
    covers!("F-BSD-03");
    let with = |guest: Value| streaming(|s| s["sessions"][0]["stream"]["beside"] = guest);
    let dom = page(&streaming(|_| {}), "session", 3000);
    assert_eq!(value(&dom, "Second device"), None, "{dom}");
    let watches = || json!({"device": "phone", "sends": "watch"});
    let dom = page(&with(watches()), "session", 3000);
    assert_eq!(value(&dom, "Second device"), Some("phone watches"));
    assert_eq!(value(&dom, "Device"), Some("tablet"));
    let unknown = with(json!({"device": null, "sends": "pads"}));
    let dom = page(&unknown, "session", 3000);
    let shown = value(&dom, "Second device");
    assert_eq!(shown, Some("Unnamed device plays along"));

    for (site, there) in [(with(watches()), true), (streaming(|_| {}), false)] {
        let sandbox = state()["sessions"][0]["sandbox"].clone();
        let tile = format!("tile:{}", sandbox.as_str().expect("its sandbox"));
        site.script(&format!(
            "localStorage.setItem('podstage.mode', 'play'); after(500, '[data-key=\"{tile}\"]');"
        ));
        let dom = site.dom("/", 4000);
        assert_eq!(dom.contains("phone watches"), there, "{dom}");
    }
}

/// The course of the figures beside them: a band for each one the stream
/// has, from the second answer on.
#[test]
fn sessions_page_draws_the_course_of_the_figures() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    // Not the aria-hidden of the drawings.
    const HIDDEN: &str = " hidden=\"\"";
    let band = |dom: &str, key: &str| {
        let at = dom.find(&format!("data-band=\"{key}\"")).expect("band");
        let start = dom[..at].rfind('<').expect("tag");
        let end = at + dom[at..].find("</svg>").expect("drawing");
        dom[start..end].to_owned()
    };
    let dom = page(&streaming(|_| {}), "session", 5000);
    for (key, worst) in [
        ("fps", "min 60 fps"),
        ("bitrate", "max 20.0 Mbit/s"),
        ("encode", "max 3.2 ms"),
        ("roundTrip", "max 8 ms"),
        ("loss", "max 2.5 %"),
    ] {
        let band = band(&dom, key);
        assert!(band.contains(worst), "{key}: {band}");
        assert!(
            band.contains("m-course-line") && band.contains("d=\"M "),
            "{key}: {band}"
        );
        assert!(!band.contains(HIDDEN), "{key}: {band}");
    }
    assert!(dom.contains("1 min ago"), "{dom}");

    let site = streaming(|s| s["sessions"][0]["quality"]["loss_percent"] = json!(null));
    let dom = page(&site, "session", 5000);
    assert!(band(&dom, "loss").contains(HIDDEN), "{dom}");
    assert!(!band(&dom, "fps").contains(HIDDEN), "{dom}");

    let site = streaming(|s| s["sessions"][0]["quality"] = json!(null));
    let dom = page(&site, "session", 5000);
    let course = element(&dom, "class=\"m-course\"", ">");
    assert!(course.contains(HIDDEN), "{course}");
}

#[test]
fn sessions_page_shows_round_trip() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(&streaming(|_| {}), "session", 3000);
    assert_eq!(value(&dom, "Round trip"), Some("8 ms"), "{dom}");
    let dom = page(
        &streaming(|s| {
            s["sessions"][0]["quality"]["round_trip_ms"] = json!(null);
            s["sessions"][0]["quality"]["loss_percent"] = json!(null);
            s["sessions"][0]["quality"]["hint"] = json!(null);
        }),
        "session",
        3000,
    );
    assert_eq!(value(&dom, "Round trip"), None, "{dom}");
    assert!(!dom.contains("null"), "{dom}");
}

#[test]
fn sessions_page_says_when_the_loss_is_not_measured() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let unmeasured = |s: &mut Value| {
        s["sessions"][0]["quality"]["loss_percent"] = json!(null);
        s["sessions"][0]["quality"]["hint"] = json!(null);
    };
    let dom = page(&streaming(unmeasured), "session", 3000);
    assert_eq!(value(&dom, "Loss"), Some("not measured"), "{dom}");
    let site = streaming(unmeasured);
    german(&site);
    let dom = page(&site, "session", 3000);
    assert_eq!(value(&dom, "Verlust"), Some("nicht gemessen"), "{dom}");
}

/// The shown session's own value while it runs (its streamer read it at
/// the start), the host's where none runs; a difference is named.
#[test]
fn sessions_page_says_when_mouse_and_keyboard_are_off() {
    if !present() {
        return;
    }
    covers!("F-WEB-07", "F-SES-09");
    let until = "off until the session restarts";
    for (session, host, want) in [
        (Some(true), true, None),
        (Some(false), false, Some("off")),
        (Some(false), true, Some(until)),
        (Some(true), false, Some("on until the session restarts")),
        (None, false, Some("off")),
    ] {
        let site = streaming(|s| {
            match session {
                Some(on) => s["sessions"][0]["mouse_keyboard"] = json!(on),
                None => s["sessions"] = json!([]),
            }
            s["host"]["mouse_keyboard"] = json!(host);
        });
        let dom = page(&site, "session", 3000);
        let case = format!("{session:?} {host}");
        assert_eq!(value(&dom, "Mouse and keyboard"), want, "{case}: {dom}");
    }
    let site = streaming(|s| s["sessions"][0]["mouse_keyboard"] = json!(false));
    german(&site);
    let dom = page(&site, "session", 3000);
    let german_until = "aus bis zum Neustart der Session";
    assert_eq!(
        value(&dom, "Maus und Tastatur"),
        Some(german_until),
        "{dom}"
    );
}

#[test]
fn sessions_page_shows_refused_and_saves_lines() {
    if !present() {
        return;
    }
    covers!("F-WEB-07", "F-SES-10");
    let dom = page(
        &streaming(|s| {
            s["sessions"][0]["refused"] = json!([{"game": "example-game", "name": "Example Game",
                "holder": null, "at": 1}]);
            s["sessions"][0]["lan"] = json!(false);
            s["sessions"][0]["saves_elsewhere"] = json!([{"game": "demo-racer",
                "name": "Demo Racer", "holder": "stream-a", "at": 1}]);
        }),
        "session",
        3000,
    );
    assert!(dom.contains("Example Game is in use."), "{dom}");
    assert!(
        dom.contains("Demo Racer runs without save sync: its saves sync in stream-a."),
        "{dom}"
    );
    let no_lan = "LAN games do not find this session.";
    assert!(dom.contains(no_lan), "{dom}");
    assert!(!dom.contains("null"), "{dom}");
    // On the LAN, and one that was not to join.
    for lan in [json!(true), json!(null)] {
        let site = streaming(|s| s["sessions"][0]["lan"] = lan.clone());
        let dom = page(&site, "session", 3000);
        assert!(!dom.contains(no_lan), "{lan}: {dom}");
    }
}

#[test]
fn host_offline_line_shows() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(
        &streaming(|s| s["host"]["up"] = json!(false)),
        "session",
        3000,
    );
    let line = element(&dom, "class=\"warn m-host-down\"", "</p>");
    assert!(line.contains("The stream host is not running."), "{line}");
    assert!(!line.contains("hidden"), "{line}");
    let dom = page(&streaming(|_| {}), "session", 3000);
    let line = element(&dom, "class=\"warn m-host-down\"", "</p>");
    assert!(line.contains("hidden"), "{line}");
}

#[test]
fn sessions_page_says_when_the_surface_is_not_measured() {
    if !present() {
        return;
    }
    covers!("F-WEB-07", "F-MON-04");
    let perf = |surface: &str, fps: Value| {
        let dom = page(
            &streaming(|s| {
                s["sessions"][0]["surface"] = json!(surface);
                s["sessions"][0]["perf"] = json!({"fps": fps, "samples": 0});
            }),
            "session",
            3000,
        );
        ["not measured", "no new frames", "30 fps<"].map(|text| dom.contains(text))
    };
    assert_eq!(perf("podstage", json!(null)), [true, false, false]);
    assert_eq!(perf("bigpicture", json!(null)), [false, true, false]);
    assert_eq!(perf("podstage", json!(30.0)), [false, false, true]);
}

/// stream-b follows its client: the host names the session's start mode, the
/// stream runs at the client's.
fn following(stream_mode: bool) -> Site {
    let s = site();
    let mut state = state();
    state["sandboxes"][1]["dynamic_resolution"] = json!(true);
    state["sandboxes"][1]["resolution"] = json!("1080p60");
    state["sessions"][0]["resolution"] = json!("1920x1080@60");
    if stream_mode {
        state["sessions"][0]["stream"] = json!({"state": "streaming", "device": "tablet",
            "since": 1799999000, "mode": {"width": 1280, "height": 800, "fps": 60},
            "codec": "hevc"});
    }
    s.answer("GET", "/api/v1/state", 200, state);
    let mut list = fixture(THREE, "sandboxes");
    list["sandboxes"][1]["dynamic_resolution"] = json!(true);
    list["sandboxes"][1]["resolution"] = json!("1080p60");
    s.answer("GET", "/api/v1/sandboxes", 200, list);
    s
}

/// The value beside `caption` in a label/value row, None for a hidden row.
fn value<'a>(dom: &'a str, caption: &str) -> Option<&'a str> {
    let at = dom
        .find(&format!(">{caption}</span>"))
        .unwrap_or_else(|| panic!("no row {caption}: {dom}"));
    let row = dom[..at].rfind("<div").expect("row");
    if dom[row..at]
        .split('>')
        .next()
        .expect("tag")
        .contains("hidden")
    {
        return None;
    }
    let rest = &dom[at + caption.len() + "></span>".len()..];
    let start = rest.find('>').expect("value") + 1;
    Some(&rest[start..start + rest[start..].find('<').expect("end")])
}

#[test]
fn sessions_page_shows_the_streams_mode_as_resolution() {
    if !present() {
        return;
    }
    covers!("F-WEB-07");
    let dom = page(&following(true), "session", 3000);
    assert_eq!(value(&dom, "Resolution"), Some("1280x800"), "{dom}");
    assert_eq!(value(&dom, "Frame rate"), Some("60 fps"), "{dom}");
    assert!(!dom.contains("1920x1080"), "{dom}");

    let dom = page(&following(false), "session", 3000);
    assert_eq!(
        value(&dom, "Resolution"),
        Some("Automatic (from the device), otherwise 1080p60"),
        "{dom}"
    );
    assert_eq!(value(&dom, "Frame rate"), None, "{dom}");
}

#[test]
fn play_shows_the_streams_mode_as_resolution() {
    if !present() {
        return;
    }
    covers!("F-WEB-05");
    let play = "localStorage.setItem('podstage.mode', 'play');";
    let s = following(true);
    s.script(play);
    let dom = s.dom("/", 3000);
    assert!(dom.contains("1280x800 at 60 fps"), "tile: {dom}");

    s.script(&format!(
        "{play} after(500, '[data-key=\"tile:stream-b\"]');"
    ));
    let dom = s.dom("/", 4000);
    assert!(dom.contains("1280x800 at 60 fps"), "session: {dom}");

    let s = following(false);
    s.script(play);
    let dom = s.dom("/", 3000);
    assert!(
        dom.contains(">Automatic (from the device)</span>"),
        "tile: {dom}"
    );
}

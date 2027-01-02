//! The notices of what happens beside the sessions' ends, and the menu's
//! lines and entries that go with them.

use podstage_proto::api::{SessionStream, WebPage};
use podstage_proto::host::StreamPhase;
use podstage_service::tray::events::{Events, Streams};
use podstage_service::tray::notices::Notice;
use podstage_service::tray::run::Checked;

use super::*;

fn stream(phase: StreamPhase, device: Option<&str>) -> SessionStream {
    SessionStream {
        state: phase.into(),
        device: device.map(str::to_owned),
        since: 1,
        mode: None,
        codec: None,
        beside: None,
        can_join: false,
        hdr: false,
    }
}

fn streams(list: &[(&str, StreamPhase, Option<&str>)]) -> Extras {
    let map: Streams = list
        .iter()
        .map(|(n, p, d)| (sid(n), stream(*p, *d)))
        .collect();
    Extras {
        streams: Some(map),
        ..Extras::default()
    }
}

fn bodies(n: &[Notice]) -> Vec<&str> {
    n.iter().map(|n| n.body.as_str()).collect()
}

#[test]
fn test_a_stream_start_and_drop_are_told_once() {
    covers!("F-TRY-01");
    let mut e = Events::new();
    let start = std::time::Instant::now();
    let later = |secs| start + std::time::Duration::from_secs(secs);
    // What runs at the start is shown, not told.
    let first = streams(&[("stream-b", StreamPhase::Streaming, Some("tablet"))]);
    assert!(e.observe(&first, "en").is_empty());

    let both = |a| {
        streams(&[
            ("stream-a", a, Some("steamdeck")),
            ("stream-b", StreamPhase::Streaming, Some("tablet")),
        ])
    };
    assert!(e.observe(&both(StreamPhase::Starting), "en").is_empty());
    let n = e.observe(&both(StreamPhase::Streaming), "en");
    assert_eq!(bodies(&n), ["steamdeck started streaming 'stream-a'."]);
    assert_eq!(n[0].page, Some(WebPage::Session));
    assert!(e.observe(&both(StreamPhase::Streaming), "en").is_empty());

    let n = e.observe(&both(StreamPhase::Grace), "en");
    assert_eq!(
        bodies(&n),
        ["steamdeck disconnected; the session of 'stream-a' keeps running."]
    );
    assert_eq!(n[0].page, Some(WebPage::Session));
    assert!(e.observe(&both(StreamPhase::Grace), "en").is_empty());
    // It comes back: a start again.
    let n = e.observe_at(&both(StreamPhase::Streaming), "en", later(120));
    assert_eq!(n.len(), 1);
    // A stream a person ends goes idle: no drop.
    assert!(e.observe(&both(StreamPhase::Idle), "en").is_empty());
    // No look yet (None) changes nothing, and nothing is told after it.
    assert!(e.observe(&Extras::default(), "en").is_empty());
    assert!(e.observe(&both(StreamPhase::Idle), "en").is_empty());

    // Unknown holder.
    let mut e = Events::new();
    e.observe(&streams(&[]), "de");
    let n = e.observe(
        &streams(&[("stream-a", StreamPhase::Streaming, None)]),
        "de",
    );
    assert_eq!(bodies(&n), ["Ein Gerät streamt jetzt „stream-a“."]);
}

/// The bodies of the notices `list` brings, each read one second apart from
/// `from` on.
fn told(e: &mut Events, from: std::time::Instant, list: &[Extras]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, x) in (0u64..).zip(list) {
        let at = from + std::time::Duration::from_secs(i);
        out.extend(e.observe_at(x, "en", at).into_iter().map(|n| n.body));
    }
    out
}

fn one(phase: StreamPhase, device: Option<&str>) -> Extras {
    streams(&[("stream-a", phase, device)])
}

#[test]
fn test_a_resume_or_a_lost_name_is_no_new_start() {
    covers!("F-TRY-01");
    use StreamPhase::{Grace, Starting, Streaming};
    let deck = Some("steamdeck");
    let start = std::time::Instant::now();
    let mut e = Events::new();
    let first = told(
        &mut e,
        start,
        &[
            streams(&[]),
            one(Starting, deck),
            one(Streaming, deck),
            one(Starting, deck),
            one(Streaming, deck),
            // The device's name is not resolved for a read, then is again.
            one(Streaming, None),
            one(Streaming, deck),
            one(Starting, None),
            one(Streaming, None),
        ],
    );
    assert_eq!(first, ["steamdeck started streaming 'stream-a'."]);
    // The drop of a resumed stream names the device it was told with.
    let later = start + std::time::Duration::from_secs(20);
    let drop = told(&mut e, later, &[one(Starting, None), one(Grace, None)]);
    assert_eq!(
        drop,
        ["steamdeck disconnected; the session of 'stream-a' keeps running."]
    );

    // A stream first seen without a name is not told again with one, and
    // another device taking over is a start.
    let mut e = Events::new();
    let n = told(
        &mut e,
        start,
        &[streams(&[]), one(Streaming, None), one(Streaming, deck)],
    );
    assert_eq!(n, ["A device started streaming 'stream-a'."]);
    let later = start + std::time::Duration::from_secs(120);
    let n = told(&mut e, later, &[one(Streaming, Some("tablet"))]);
    assert_eq!(n, ["tablet started streaming 'stream-a'."]);
}

/// The last word matches the truth: a stream that comes back after a told
/// drop is told, however soon.
#[test]
fn test_a_reconnect_after_a_told_drop_is_told() {
    covers!("F-TRY-01");
    use StreamPhase::{Grace, Streaming};
    let deck = Some("steamdeck");
    let start = std::time::Instant::now();
    let mut e = Events::new();
    e.observe_at(&streams(&[]), "en", start);
    let n = told(
        &mut e,
        start,
        &[
            one(Streaming, deck),
            one(Grace, deck),
            one(Streaming, deck),
            // A second drop inside the minute stays untold, and so does the
            // start that would answer it.
            one(Grace, deck),
            one(Streaming, deck),
        ],
    );
    assert_eq!(
        n,
        [
            "steamdeck started streaming 'stream-a'.",
            "steamdeck disconnected; the session of 'stream-a' keeps running.",
            "steamdeck started streaming 'stream-a'.",
        ]
    );
}

/// A game can write `stream.json`: whatever it writes, a sandbox raises at
/// most one drop and two start notices a minute.
#[test]
fn test_a_flipping_stream_file_does_not_flood_the_notices() {
    covers!("F-TRY-01");
    use StreamPhase::{Grace, Idle, Streaming};
    let start = std::time::Instant::now();
    let flips: Vec<Extras> = (0..110)
        .map(|i| {
            let phase = [Streaming, Grace, Idle][i % 3];
            let device = [Some("steamdeck"), Some("tablet"), None][i % 5 % 3];
            streams(&[
                ("stream-a", phase, device),
                ("stream-b", StreamPhase::Streaming, device),
            ])
        })
        .collect();
    let mut e = Events::new();
    e.observe_at(&streams(&[]), "en", start);
    let count = |n: &[String], name: &str, what: &str| {
        n.iter()
            .filter(|b| b.contains(name) && b.contains(what))
            .count()
    };
    // One minute: a start, its drop and the start that answers the drop.
    let mut n = told(&mut e, start, &flips[..60]);
    assert_eq!(count(&n, "stream-a", "started"), 2, "{n:?}");
    assert_eq!(count(&n, "stream-a", "disconnected"), 1, "{n:?}");
    // Another sandbox has its own minute: devices taking over in turn.
    assert_eq!(count(&n, "stream-b", "started"), 1, "{n:?}");
    // The next minute raises one more of each.
    let later = start + std::time::Duration::from_secs(60);
    n.extend(told(&mut e, later, &flips[60..]));
    assert_eq!(count(&n, "stream-a", "started"), 3, "{n:?}");
    assert_eq!(count(&n, "stream-a", "disconnected"), 2, "{n:?}");
    assert_eq!(count(&n, "stream-b", "started"), 2, "{n:?}");
}

#[test]
fn test_requests_and_pairing_are_told_once_and_not_at_the_start() {
    covers!("F-TRY-01");
    let request = PendingDevice {
        id: "r1".to_owned(),
        name: "tablet".to_owned(),
        address: "192.168.1.50".to_owned(),
        check: 42,
        handover: false,
    };
    let asks = Extras {
        requests: vec![request],
        pairing: vec![super::pending_pairing()],
        ..Extras::default()
    };
    let mut e = Events::new();
    assert!(e.observe(&asks, "en").is_empty());
    assert!(e.observe(&asks, "en").is_empty());

    let mut e = Events::new();
    e.observe(&Extras::default(), "en");
    let n = e.observe(&asks, "en");
    assert_eq!(n.len(), 2, "{n:?}");
    assert!(n[0].body.ends_with("Allow only if the device shows 42."));
    assert_eq!(n[0].page, Some(WebPage::Devices));
    assert_eq!(
        n[1].body,
        "192.168.1.50 (name: \"tablet\"): Moonlight device waiting for a PIN"
    );
    assert_eq!(n[1].page, Some(WebPage::Devices));
    assert!(e.observe(&asks, "en").is_empty());
}

/// The question of another podstage says what it is, and no click of the
/// menu answers it.
#[test]
fn test_another_podstage_is_a_question_for_the_devices_page() {
    covers!("F-HND-02", "F-TRY-01");
    let asks = Extras {
        requests: vec![PendingDevice {
            id: "r1".to_owned(),
            name: "desk".to_owned(),
            address: "192.168.1.50".to_owned(),
            check: 42,
            handover: true,
        }],
        ..Extras::default()
    };
    let mut e = Events::new();
    e.observe(&Extras::default(), "en");
    let n = e.observe(&asks, "en");
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(
        n[0].body,
        "Hand the devices of this PC over to podstage on 'desk' (192.168.1.50)?\n\
         Allow only if 'desk' shows 42."
    );
    assert_eq!(n[0].page, Some(WebPage::Devices));
    // One sandbox: a device that asks could be let in from the menu.
    let s = state(ready(&["stream-a"]), vec![]);
    let m = model::model(&s, &asks, "en");
    let entry = m.find(&format!("{ALLOW}:r1")).unwrap();
    assert_eq!(entry.label, "Hand the devices over to 'desk' …");
    assert_eq!(entry.action, Some(Action::Open(Some(WebPage::Devices))));
    assert!(
        m.tooltip
            .contains("podstage on 'desk' asks for the devices of this PC.")
    );
}

fn checked(failed: &[&str], warned: &[&str]) -> Checked {
    Checked {
        fails: u32::try_from(failed.len()).unwrap(),
        warns: u32::try_from(warned.len()).unwrap(),
        finished: 1,
        failed: failed
            .iter()
            .map(|i| ((*i).to_owned(), format!("Check {i}")))
            .collect(),
        warned: warned.iter().map(|i| (*i).to_owned()).collect(),
    }
}

#[test]
fn test_a_newly_failing_check_is_told_once_until_it_passes() {
    covers!("F-TRY-01");
    let mut e = Events::new();
    let mut run = |c: Checked| {
        e.checked(&c, "en");
        e.observe(&Extras::default(), "en")
    };
    // Failing at the start: the icon shows it.
    assert!(run(checked(&["a"], &[])).is_empty());
    let n = run(checked(&["a", "b"], &[]));
    assert_eq!(bodies(&n), ["Setup check failed: Check b"]);
    assert_eq!(n[0].page, Some(WebPage::Setup));
    assert!(run(checked(&["a", "b"], &[])).is_empty());
    // A warning is not a pass.
    assert!(run(checked(&["a"], &["b"])).is_empty());
    assert!(run(checked(&["a", "b"], &[])).is_empty());
    assert!(run(checked(&["a"], &[])).is_empty());
    assert_eq!(run(checked(&["a", "b"], &[])).len(), 1);
}

#[test]
fn test_a_finished_image_is_told_when_the_head_is_up() {
    covers!("F-TRY-01");
    let at = |no_image, head_up| Extras {
        no_image,
        head_up,
        ..Extras::default()
    };
    let mut e = Events::new();
    assert!(e.observe(&at(false, true), "en").is_empty(), "no wait");
    assert!(e.observe(&at(true, false), "en").is_empty());
    // The image is there, the head not yet.
    assert!(e.observe(&at(false, false), "en").is_empty());
    let n = e.observe(&at(false, true), "en");
    assert_eq!(bodies(&n), ["Ready to stream"]);
    assert_eq!(n[0].page, Some(WebPage::Session));
    assert!(e.observe(&at(false, true), "en").is_empty());
}

#[test]
fn test_a_failed_image_build_is_told_once() {
    covers!("F-TRY-01", "F-RUN-07");
    let at = |image_failed| Extras {
        image_failed,
        ..Extras::default()
    };
    // One that failed before this start is no news.
    let mut e = Events::new();
    assert!(e.observe(&at(true), "en").is_empty());
    assert!(e.observe(&at(false), "en").is_empty());
    let n = e.observe(&at(true), "en");
    assert_eq!(
        bodies(&n),
        ["Setup needed: building the session image failed"]
    );
    assert_eq!(n[0].page, Some(WebPage::Setup));
    assert!(e.observe(&at(true), "en").is_empty());
}

#[test]
fn test_menu_order_with_every_part() {
    covers!("F-TRY-01");
    let mut s = super::state(
        vec![
            sandbox("stream-a", PlayStatus::Running),
            sandbox("stream-b", PlayStatus::Ready),
        ],
        vec![session("stream-a", SessionStatus::Running)],
    );
    s.host.load = Some(podstage_proto::api::HostLoad {
        cpu_percent: Some(3.0),
        ram_used_mb: None,
        ram_total_mb: None,
        gpu: None,
    });
    let extras = Extras {
        fails: 1,
        pairing: vec![super::pending_pairing()],
        load: true,
        requests: vec![PendingDevice {
            id: "r1".to_owned(),
            name: "tablet".to_owned(),
            address: "192.168.1.50".to_owned(),
            check: 42,
            handover: false,
        }],
        ..Extras::default()
    };
    let m = model::model(&s, &extras, "en");
    let (allow, stop) = (format!("{ALLOW}:r1"), format!("{STOP}:stream-a"));
    assert_eq!(
        keys(&m),
        [
            "session.tab:stream-a",
            "load",
            SHOW_PROBLEMS,
            "sep:1",
            allow.as_str(),
            "devices.pair:r1",
            "sep:requests",
            START,
            stop.as_str(),
            "sep:2",
            OPEN,
            INVITE,
            LOGIN_START,
            "sep:3",
            QUIT
        ]
    );
    assert_eq!(m.find("load").unwrap().label, "CPU 3 %");
    assert_eq!(m.find("load").unwrap().kind, Kind::Status);
    assert_eq!(
        m.find(&format!("{PAIR}:r1")).unwrap().label,
        "192.168.1.50 (name: \"tablet\"): enter pairing PIN …"
    );
    assert_eq!(
        m.find("session.tab:stream-a").unwrap().action,
        Some(Action::Session(sid("stream-a")))
    );
}

#[test]
fn test_a_session_line_opens_that_sessions_tab() {
    covers!("F-TRY-01");
    let running = super::state(
        vec![sandbox("stream-a", PlayStatus::Running)],
        vec![session("stream-a", SessionStatus::Running)],
    );
    let scene = Scene::new("en", running);
    scene.click("session.tab:stream-a");
    wait("the session tab", || scene.opened().len() == 1);
    assert_eq!(page_of(&scene, &scene.opened()[0]), "/#session:stream-a");
}

#[test]
fn test_the_setting_silences_the_notices() {
    covers!("F-TRY-01", "T-TRY-02");
    let off = "schema = 1\n\n[web]\nlan = false\n\n[app]\nnotifications = false\n";
    let running = super::state(
        vec![sandbox("stream-a", PlayStatus::Running)],
        vec![session("stream-a", SessionStatus::Running)],
    );
    let scene = Scene::with("en", running, off, Checked::default());
    let companion = scene.shared().companion.clone();
    let idle = || super::state(ready(&["stream-a"]), vec![]);
    companion.set_streams(Streams::new());
    scene.next(idle());
    companion.set_pairing(vec![super::pending_pairing()]);
    companion.set_streams([(sid("stream-a"), stream(StreamPhase::Streaming, None))].into());
    scene.next(idle());
    scene.next(idle());
    assert!(scene.notices().is_empty(), "{:?}", scene.notices());
    // The menu entry stays.
    assert!(scene.model().find(&format!("{PAIR}:r1")).is_some());
}

/// A host on the LAN that asks anew every second, with or without a gap in
/// the list, raises one notice per quiet time, not one per request.
#[test]
fn test_replaced_pairing_requests_do_not_flood_the_notices() {
    covers!("F-TRY-01");
    let waits = |request: &str| Extras {
        pairing: vec![podstage_proto::api::PendingPairing {
            request: request.to_owned(),
            ..super::pending_pairing()
        }],
        ..Extras::default()
    };
    let start = std::time::Instant::now();
    let at = |secs| start + std::time::Duration::from_secs(secs);
    let mut e = Events::new();
    e.observe_at(&Extras::default(), "en", at(0));
    assert_eq!(e.observe_at(&waits("r1"), "en", at(1)).len(), 1);
    for i in 2..50 {
        let next = if i % 2 == 0 {
            waits(&format!("r{i}"))
        } else {
            Extras::default()
        };
        assert!(e.observe_at(&next, "en", at(i)).is_empty(), "{i}");
    }
    // Later, a new waiting period is told again; a lasting one is not.
    e.observe_at(&Extras::default(), "en", at(100));
    assert_eq!(e.observe_at(&waits("r90"), "en", at(101)).len(), 1);
    assert!(e.observe_at(&waits("r91"), "en", at(300)).is_empty());
}

/// The client chooses its name; the address stands first, before anything
/// the name could imitate.
#[test]
fn test_a_name_that_looks_like_an_address_stays_behind_the_address() {
    covers!("F-DEV-12");
    let extras = Extras {
        pairing: vec![podstage_proto::api::PendingPairing {
            name: "192.168.1.50".to_owned(),
            address: "192.0.2.66".to_owned(),
            ..super::pending_pairing()
        }],
        ..Extras::default()
    };
    let mut e = Events::new();
    e.observe(&Extras::default(), "en");
    let body = &e.observe(&extras, "en")[0].body;
    assert!(
        body.starts_with("192.0.2.66 (name: \"192.168.1.50\")"),
        "{body}"
    );
}

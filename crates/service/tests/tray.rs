//! The tray's logic on a started service: the menu per state, the notices,
//! and what its entries run. The item on the session bus is `tray_bus.rs`,
//! the tray's log lines `tray_log.rs`.

#[path = "tray/events.rs"]
mod events;
#[path = "tray/icon.rs"]
mod icon;
#[path = "tray/notices.rs"]
mod notices;

use std::time::Duration;

use ksni::{MenuItem, Status, Tray};
use podstage_core::run::Caller;
use podstage_proto::api::{JobKind, JobState, PlayStatus, SessionStatus, WebPage};
use podstage_service::tray::menu::{self, Event};
use podstage_service::tray::model::{self, Action, Extras, IconState, Kind, PendingDevice};
use podstage_service::tray::{
    ALLOW, INVITE, LOGIN_START, OPEN, PAIR, QUIT, SHOW_PROBLEMS, START, STOP,
};
use podstage_testkit::covers;
use serde_json::json;

use crate::common::local_session::{forward_of, trade};
use crate::common::tray::*;
use crate::common::{Request, local};

fn keys(m: &model::TrayModel) -> Vec<String> {
    m.entries.iter().map(|e| e.key.clone()).collect()
}

fn ready(names: &[&str]) -> Vec<podstage_proto::api::PlaySandbox> {
    names
        .iter()
        .map(|n| sandbox(n, PlayStatus::Ready))
        .collect()
}

#[test]
fn test_menu_for_each_state() {
    covers!("F-TRY-01", "T-TRY-01");
    let none = Extras::default();

    // Idle: every sandbox can start, Quit stops the service.
    let idle = state(ready(&["stream-a", "stream-b"]), vec![]);
    let m = model::model(&idle, &none, "en");
    assert_eq!(m.icon, IconState::Idle);
    assert_eq!(m.tooltip, "podstage\n○ stopped");
    assert_eq!(
        keys(&m),
        [
            "status:0",
            "sep:1",
            START,
            "sep:2",
            OPEN,
            INVITE,
            LOGIN_START,
            "sep:3",
            QUIT
        ]
    );
    assert_eq!(m.find(OPEN).unwrap().label, "Open podstage");
    assert_eq!(m.find(OPEN).unwrap().action, Some(Action::Open(None)));
    let start = m.find(START).unwrap();
    assert!(start.enabled);
    let names: Vec<&str> = start.children.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(names, ["stream-a", "stream-b"]);
    assert_eq!(
        m.find(&format!("{START}:stream-a")).unwrap().action,
        Some(Action::Call {
            route: "play.start",
            body: json!({ "sandbox": "stream-a" })
        })
    );
    assert_eq!(
        m.find(INVITE).unwrap().action,
        Some(Action::Open(Some(WebPage::Devices)))
    );
    let login = m.find(LOGIN_START).unwrap();
    assert_eq!(login.checked, Some(false));
    assert_eq!(
        login.action,
        Some(Action::Call {
            route: "settings.patch",
            body: json!({ "app": { "login_start": "tray" } })
        })
    );
    assert_eq!(
        m.find(QUIT).unwrap().action,
        Some(Action::Call {
            route: "settings.quit",
            body: json!({})
        })
    );

    // A start under way: the reserved session's line, its sandbox out of
    // Start, Quit asks.
    let mut starting = state(
        vec![
            sandbox("stream-a", PlayStatus::Reserved),
            sandbox("stream-b", PlayStatus::Ready),
        ],
        vec![session("stream-a", SessionStatus::Reserved)],
    );
    let m = model::model(&starting, &none, "en");
    assert_eq!(m.icon, IconState::Running);
    assert_eq!(
        m.find("session.tab:stream-a").unwrap().label,
        "Starting stream-a …"
    );
    assert_eq!(m.find("session.tab:stream-a").unwrap().kind, Kind::Item);
    assert!(m.find(&format!("{START}:stream-a")).is_none());
    assert_eq!(
        m.find(QUIT).unwrap().action,
        Some(Action::Open(Some(WebPage::Quit)))
    );
    // A job holds the lane: its Stop waits.
    starting
        .jobs
        .push(job_summary("j1", JobKind::PlayStart, "stream-a"));
    let m = model::model(&starting, &none, "en");
    assert!(!m.find(&format!("{STOP}:stream-a")).unwrap().enabled);

    // Running, in German.
    let running = state(
        vec![
            sandbox("stream-a", PlayStatus::Running),
            sandbox("stream-b", PlayStatus::Ready),
        ],
        vec![session("stream-a", SessionStatus::Running)],
    );
    let m = model::model(&running, &none, "de");
    assert_eq!(
        m.find("session.tab:stream-a").unwrap().label,
        "● stream-a · kein Gerät"
    );
    assert_eq!(
        m.find(&format!("{STOP}:stream-a")).unwrap().label,
        "stream-a stoppen"
    );
    assert_eq!(m.find(OPEN).unwrap().label, "podstage öffnen");

    // Attention outranks running: a device asks, the setup has problems.
    let asks = Extras {
        fails: 1,
        warns: 1,
        requests: vec![PendingDevice {
            id: "r1".to_owned(),
            name: "tablet".to_owned(),
            address: "192.168.1.50".to_owned(),
            check: 42,
            handover: false,
        }],
        login_tray: true,
        load: true,
        pairing: Vec::new(),
        no_image: false,
        ..Extras::default()
    };
    let m = model::model(&running, &asks, "en");
    assert_eq!(m.icon, IconState::Attention);
    assert_eq!(
        m.tooltip,
        "podstage\n● stream-a · no device\nDevice 'tablet' asks for access."
    );
    let allow = m.find(&format!("{ALLOW}:r1")).unwrap();
    assert_eq!(allow.label, "Allow device 'tablet' …");
    assert_eq!(allow.action, Some(Action::Open(Some(WebPage::Devices))));
    let problems = m.find(SHOW_PROBLEMS).unwrap();
    assert_eq!(problems.label, "Setup: 2 problem(s)");
    assert_eq!(problems.action, Some(Action::Open(Some(WebPage::Setup))));
    assert_eq!(m.find(LOGIN_START).unwrap().checked, Some(true));
    let problems_only = Extras {
        requests: vec![],
        ..asks
    };
    let m = model::model(&idle, &problems_only, "en");
    assert_eq!(m.icon, IconState::Attention);
    assert_eq!(m.tooltip, "podstage\n○ stopped\nSetup: 2 problem(s)");

    // A missing image is its failed check's reason: steady, not attention.
    let unbuilt = Extras {
        no_image: true,
        ..problems_only
    };
    let m = model::model(&idle, &unbuilt, "en");
    assert_eq!(m.icon, IconState::Attention);
    let line = "Setup needed: the session image is missing or outdated";
    assert_eq!(m.tooltip, format!("podstage\n○ stopped\n{line}"));
    let setup = m.find(SHOW_PROBLEMS).unwrap();
    assert_eq!(setup.label, line);
    assert_eq!(setup.action, Some(Action::Open(Some(WebPage::Setup))));
    // So is a failed build, also while the image before still serves.
    for no_image in [true, false] {
        let failed = Extras {
            image_failed: true,
            no_image,
            ..unbuilt.clone()
        };
        let m = model::model(&idle, &failed, "en");
        assert_eq!(m.icon, IconState::Attention);
        let setup = m.find(SHOW_PROBLEMS).unwrap();
        assert_eq!(
            setup.label,
            "Setup needed: building the session image failed"
        );
        assert_eq!(setup.action, Some(Action::Open(Some(WebPage::Setup))));
    }

    // A sandbox whose gate holds a blocker needs an answer: its page.
    let mut gated = sandbox("stream-b", PlayStatus::Blocked);
    gated.blockers.push(blocker());
    let m = model::model(&state(vec![gated], vec![]), &none, "en");
    assert_eq!(
        m.find(&format!("{START}:stream-b")).unwrap().action,
        Some(Action::Open(Some(WebPage::Session)))
    );
}

fn job_summary(id: &str, kind: JobKind, name: &str) -> podstage_proto::api::JobSummary {
    podstage_proto::api::JobSummary {
        id: id.to_owned(),
        lane: format!("session:{name}"),
        kind,
        sandbox: Some(sid(name)),
        state: JobState::Running,
        progress: None,
        started: 0,
    }
}

#[test]
fn test_menu_with_two_running_sessions() {
    covers!("F-TRY-01");
    let two = state(
        vec![
            sandbox("stream-a", PlayStatus::Running),
            sandbox("stream-b", PlayStatus::Running),
            sandbox("stream-c", PlayStatus::Ready),
        ],
        vec![
            session("stream-a", SessionStatus::Running),
            session("stream-b", SessionStatus::Running),
        ],
    );
    let m = model::model(&two, &Extras::default(), "en");
    let stop_a = format!("{STOP}:stream-a");
    let stop_b = format!("{STOP}:stream-b");
    assert_eq!(
        keys(&m),
        [
            "session.tab:stream-a",
            "session.tab:stream-b",
            "sep:1",
            START,
            stop_a.as_str(),
            stop_b.as_str(),
            "sep:2",
            OPEN,
            INVITE,
            LOGIN_START,
            "sep:3",
            QUIT
        ]
    );
    assert_eq!(
        m.find("session.tab:stream-b").unwrap().label,
        "● stream-b · no device"
    );
    assert_eq!(
        m.find(&stop_b).unwrap().action,
        Some(Action::Call {
            route: "play.stop",
            body: json!({ "sandbox": "stream-b" })
        })
    );
    let start = m.find(START).unwrap();
    assert_eq!(start.children.len(), 1);
    assert_eq!(start.children[0].label, "stream-c");
    assert_eq!(
        m.tooltip,
        "podstage\n● stream-a · no device\n● stream-b · no device"
    );
}

#[test]
fn test_a_session_of_an_older_version_is_named_and_start_opens_its_page() {
    covers!("F-TRY-01");
    let mut old = session("stream-a", SessionStatus::Running);
    old.sandbox = None;
    old.foreign = true;
    old.container = "podstage-runtime".to_owned();
    let foreign = state(ready(&["stream-a", "stream-b"]), vec![old]);
    let m = model::model(&foreign, &Extras::default(), "en");
    let line = "● A session of an older version is running";
    assert_eq!(m.find("status:foreign").unwrap().label, line);
    assert!(m.find("status:0").is_none());
    assert_eq!(m.tooltip, format!("podstage\n{line}"));
    assert_eq!(m.icon, IconState::Running);
    // Every start is refused while it runs: the entry leads to the page
    // that says how to stop it, and nothing offers to stop it from here.
    for name in ["stream-a", "stream-b"] {
        let entry = m.find(&format!("{START}:{name}")).unwrap();
        assert!(entry.enabled);
        assert_eq!(entry.action, Some(Action::Open(Some(WebPage::Session))));
        assert!(m.find(&format!("{STOP}:{name}")).is_none());
    }
    let m = model::model(&foreign, &Extras::default(), "de");
    assert_eq!(
        m.find("status:foreign").unwrap().label,
        "● Eine Session einer älteren Version läuft"
    );
}

#[test]
fn test_labels_escape_the_access_key() {
    covers!("F-TRY-01");
    let m = model::model(
        &state(ready(&["stream_c"]), vec![]),
        &Extras::default(),
        "en",
    );
    let items = menu::items(&m.entries);
    let start = items
        .iter()
        .find_map(|i| match i {
            MenuItem::Submenu(s) if s.label == "Start" => Some(s),
            _ => None,
        })
        .unwrap();
    let MenuItem::Standard(first) = &start.submenu[0] else {
        panic!("a sandbox is a standard entry");
    };
    assert_eq!(first.label, "stream__c");
}

#[test]
fn test_start_without_a_startable_sandbox_is_a_plain_disabled_item() {
    covers!("F-TRY-01");
    let m = model::model(&state(vec![], vec![]), &Extras::default(), "en");
    let items = menu::items(&m.entries);
    let start = items
        .iter()
        .find_map(|i| match i {
            MenuItem::Standard(s) if s.label == "Start" => Some(s),
            _ => None,
        })
        .expect("Start is a standard item");
    assert!(!start.enabled);
}

/// The page a browser URL of the tray opens: its ticket traded.
fn page_of(scene: &Scene, url: &str) -> String {
    let t = url.rsplit("t=").next().unwrap();
    let answer = trade(scene.svc.as_ref().unwrap(), t);
    forward_of(&answer).unwrap_or_default()
}

#[test]
fn test_open_asks_for_a_ticket_and_the_browser() {
    covers!("F-TRY-01");
    let scene = Scene::new("en", state(ready(&["stream-a"]), vec![]));
    scene.click(OPEN);
    scene.click(INVITE);
    let opened = scene.opened();
    assert_eq!(opened.len(), 2, "{opened:?}");
    assert_eq!(page_of(&scene, &opened[0]), "/");
    assert_eq!(page_of(&scene, &opened[1]), "/#devices");
    // The ticket is a secret argument: no log line shows it.
    let call = scene
        .world
        .run()
        .calls()
        .into_iter()
        .find(|c| c.program == "systemd-run");
    let call = call.unwrap();
    assert!(call.secret.contains(&(call.args.len() - 1)));
    // A left click opens the web UI too.
    scene.send(Event::Click(OPEN.to_owned()));
    wait("the third browser start", || scene.opened().len() == 3);
}

#[test]
fn test_quit_with_a_running_session_opens_the_quit_page() {
    covers!("T-TRY-05");
    let running = state(
        vec![sandbox("stream-a", PlayStatus::Running)],
        vec![session("stream-a", SessionStatus::Running)],
    );
    let scene = Scene::new("en", running.clone());
    scene.click(QUIT);
    wait("the quit page", || scene.opened().len() == 1);
    assert_eq!(page_of(&scene, &scene.opened()[0]), "/#quit");

    // The menu read idle, a session started since: the route refuses and
    // the dialog opens.
    scene.next(state(ready(&["stream-a"]), vec![]));
    assert!(matches!(
        scene.model().find(QUIT).unwrap().action,
        Some(Action::Call { .. })
    ));
    scene.set(running);
    scene.click(QUIT);
    wait("the second quit page", || scene.opened().len() == 2);
    assert_eq!(page_of(&scene, &scene.opened()[1]), "/#quit");
    assert!(scene.svc.as_ref().unwrap().tcp_addr().is_some());
}

#[test]
fn test_quit_at_rest_stops_the_service_and_the_tray() {
    covers!("T-TRY-05");
    let mut scene = Scene::new("en", state(ready(&["stream-a"]), vec![]));
    scene.send(Event::Click(QUIT.to_owned()));
    // The tray's task ends with the service; no browser starts.
    scene.join();
    assert!(scene.opened().is_empty());
}

/// Hosts animate `NeedsAttention` without end: only what waits for a
/// reaction now may ask for it.
#[test]
fn test_failed_checks_mark_the_icon_without_asking_for_attention() {
    covers!("F-TRY-01");
    let idle = state(ready(&["stream-a"]), vec![]);
    let status = |extras: &Extras| {
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let m = model::model(&idle, extras, "en");
        assert_eq!(m.icon, IconState::Attention, "{extras:?}");
        menu::Item::new(
            "dev",
            ["podstage-dev".to_owned(), "podstage-dev".to_owned()],
            m,
            tx,
        )
        .status()
    };
    let failed = Extras {
        fails: 1,
        ..Extras::default()
    };
    assert_eq!(status(&failed), Status::Active);
    let unbuilt = Extras {
        no_image: true,
        ..failed.clone()
    };
    assert_eq!(status(&unbuilt), Status::Active);
    let pairing = Extras {
        pairing: vec![pending_pairing()],
        ..failed.clone()
    };
    assert_eq!(status(&pairing), Status::NeedsAttention);
    let asked = Extras {
        requests: vec![PendingDevice {
            id: "r1".to_owned(),
            name: "tablet".to_owned(),
            address: "192.168.1.50".to_owned(),
            check: 42,
            handover: false,
        }],
        ..failed
    };
    assert_eq!(status(&asked), Status::NeedsAttention);
}

/// A Moonlight that waits for its PIN.
fn pending_pairing() -> podstage_proto::api::PendingPairing {
    podstage_proto::api::PendingPairing {
        request: "r1".to_owned(),
        name: "tablet".to_owned(),
        address: "192.168.1.50".to_owned(),
        since: 1,
    }
}

//! The tiles and session pages, driven as the window loop drives them.

mod support;

use podstage_remote::args::{Missing, StartMode};
use podstage_remote::flow::Status;
use podstage_remote::screens::{App, Page, Row, Shell, notices, quality_lines, status_text};
use podstage_remote::state::{ClientState, Pointer};
use podstage_sdlui::input::Button;
use podstage_sdlui::{Action, Router};
use podstage_testkit::covers;
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;
use support::client::*;
use support::*;

#[test]
fn test_forbidden_sandboxes_are_not_tiles() {
    covers!("F-CLT-04");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/state" => ok(state(
            vec![],
            vec![
                sandbox("stream-a", true, json!([])),
                sandbox("stream-b", false, json!([])),
                sandbox("stream-c", true, json!([])),
            ],
        )),
        _ => plain(false)(r),
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the tiles", |a| !a.shown().is_empty());
    let names: Vec<String> = c.app.shown().iter().map(|s| s.name.to_string()).collect();
    assert_eq!(names, ["stream-a", "stream-c"]);
}

#[test]
fn test_ended_host_returns_to_the_sandbox_screen() {
    covers!("F-CLT-06", "F-CLT-05", "F-RMT-02");
    let host = FakeHost::start(plain(true));
    let home = Home::new(&ends("host"));
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 3
    });
    c.app.act(Action::Confirm);
    c.until("the end of the stream", |a| {
        !a.streaming()
            && a.local
                .get(&sid("stream-a"))
                .is_some_and(|l| l.status == Some(Status::SessionEnded))
    });
    assert!(matches!(&c.app.page, Page::Session(p) if p.sandbox == sid("stream-a")));
    assert!(c.app.overlay.is_none());
    assert!(
        c.text().contains("The session ended on the host."),
        "{}",
        c.text()
    );
}

#[test]
fn test_exit_2_shows_the_detail() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(plain(true));
    let home = Home::new(
        "echo '{\"event\":\"ended\",\"reason\":\"error\",\"detail\":\"no route to 192.168.1.50\"}'\nexit 2\n",
    );
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 3
    });
    c.app.act(Action::Confirm);
    c.until("the failure", |a| {
        a.local.get(&sid("stream-a")).is_some_and(|l| l.failed)
    });
    let status = c.status().expect("a status");
    assert_eq!(
        status,
        Status::PlayFailed {
            exit: 2,
            detail: "no route to 192.168.1.50".to_owned()
        }
    );
    let (text, _) = status_text("en", &sid("stream-a"), &status);
    assert!(text.contains("(2)"), "{text}");
    assert!(
        c.text().contains("no route to 192.168.1.50"),
        "{}",
        c.text()
    );
}

#[test]
fn test_refused_games_and_saves_elsewhere_have_a_line() {
    covers!("F-RMT-03");
    let notice = |holder: serde_json::Value| json!({"game": "game-a", "name": "Game A", "holder": holder, "at": 1});
    let mut entry = session("stream-a");
    entry["refused"] = json!([notice(json!("stream-b"))]);
    entry["saves_elsewhere"] = json!([notice(serde_json::Value::Null)]);
    let entry = serde_json::from_value(entry).expect("entry");
    assert_eq!(
        notices("en", &entry),
        [
            "Game A not started: its prefix is in use by stream-b.",
            "Game A runs without save sync: its saves sync in another session.",
        ]
    );
}

#[test]
fn test_a_session_that_could_not_join_the_lan_has_a_line() {
    covers!("F-RMT-03", "F-SES-10");
    let lines = |lan: serde_json::Value| {
        let mut entry = session("stream-a");
        entry["lan"] = lan;
        notices("en", &serde_json::from_value(entry).expect("entry"))
    };
    assert_eq!(
        lines(json!(false)),
        ["LAN games do not find this session. The host's log names the cause."]
    );
    // Joined, not to join, and a host from before the field.
    assert!(lines(json!(true)).is_empty());
    assert!(lines(serde_json::Value::Null).is_empty());
    let before = serde_json::from_value(session("stream-a")).expect("entry");
    assert!(notices("en", &before).is_empty());
}

#[test]
fn test_the_hint_names_the_part_that_falls_behind() {
    covers!("F-RMT-04");
    let mut entry = session("stream-a");
    let quality = |hint: serde_json::Value| {
        json!({"fps": 59.0, "bitrate_kbps": 20000.0, "encode_ms": 4.0,
               "round_trip_ms": 3.0, "loss_percent": 0.0, "hint": hint})
    };
    entry["quality"] = quality(serde_json::Value::Null);
    let fine = serde_json::from_value(entry.clone()).expect("entry");
    assert_eq!(quality_lines("en", &fine, Some(5.0), 60).len(), 1);
    let slow = quality_lines("en", &fine, Some(25.0), 60);
    assert_eq!(
        slow.last().expect("hint"),
        "This device decodes too slowly."
    );
    entry["quality"] = quality(json!("network"));
    let lossy = serde_json::from_value(entry).expect("entry");
    // Lost packets give no line, also from a host that still names them.
    assert_eq!(quality_lines("en", &lossy, Some(5.0), 60).len(), 1);
}

#[test]
fn test_a_held_y_stops_the_running_session() {
    covers!("F-CLT-05", "F-CLT-09");
    let idle = FakeHost::start(plain(false));
    let home = Home::new("");
    let mut c = Client::new(&idle, &home);
    c.open_first_tile();
    c.app.act(Action::Hold(Button::Y));
    std::thread::sleep(PAUSE * 10);
    assert_eq!(idle.count("/api/v1/session/stop"), 0, "nothing runs");

    let host = FakeHost::start(plain(true));
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.app.act(Action::Hold(Button::Y));
    c.until("the stop", |_| host.count("/api/v1/session/stop") == 1);
}

#[test]
fn test_pointer_is_kept_and_the_surface_is_locked_while_running() {
    covers!("F-CLT-05");
    let host = FakeHost::start(plain(true));
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 3
    });
    press(&mut c.app, 1);
    let saved = ClientState::load(&home.dirs().state_file());
    assert_eq!(saved.pointer_of("stream-a"), Pointer::Desktop);
    press(&mut c.app, 2);
    std::thread::sleep(PAUSE * 10);
    assert_eq!(host.count("/api/v1/sandboxes/stream-a"), 0);
}

/// The session's own value while it runs (its streamer read it at the
/// start), the host's where none runs; a difference is named.
#[test]
fn test_the_pointer_switch_is_off_while_the_session_drops_mouse_and_keyboard() {
    covers!("F-SES-09", "F-CLT-05");
    let off_host = "Mouse and keyboard are off on the host.";
    let until = "Mouse and keyboard are off until the session restarts.";
    let turn = "Mouse and keyboard turn off when the session restarts.";
    let lines = [off_host, until, turn];
    for (own, host_on, enabled, line) in [
        (Some(false), false, false, Some(off_host)),
        (Some(false), true, false, Some(until)),
        (Some(true), false, true, Some(turn)),
        (Some(true), true, true, None),
        (None, false, false, Some(off_host)),
    ] {
        let host = FakeHost::start(move |r: &Req| {
            if r.path != "/api/v1/state" {
                return plain(own.is_some())(r);
            }
            let sessions = own.map(|on| {
                let mut entry = session("stream-a");
                entry["mouse_keyboard"] = json!(on);
                entry
            });
            let mut st = state(
                sessions.into_iter().collect(),
                vec![sandbox("stream-a", true, json!([]))],
            );
            st["host"]["mouse_keyboard"] = json!(host_on);
            ok(st)
        });
        let home = Home::new("");
        let mut c = Client::new(&host, &home);
        c.open_first_tile();
        c.until("the session page", |a| a.rows(&sid("stream-a")).len() > 3);
        let case = format!("{own:?} {host_on}");
        let pointer = c.app.row_enabled(&sid("stream-a"), &Row::Pointer);
        assert_eq!(pointer, enabled, "{case}");
        let text = c.text();
        for l in lines {
            assert_eq!(text.contains(l), line == Some(l), "{case}: {text}");
        }
        if !enabled {
            press(&mut c.app, 1);
            let saved = ClientState::load(&home.dirs().state_file());
            assert_eq!(saved.pointer_of("stream-a"), Pointer::Game, "{case}");
        }
    }
}

#[test]
fn test_a_running_tile_asks_for_its_preview_with_the_first_state() {
    covers!("F-CLT-04");
    let host = FakeHost::start(plain(true));
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the tiles", |a| !a.shown().is_empty());
    // The clock stands: the preview's own period never comes due.
    until("the preview", || {
        c.app.tick(c.now);
        host.count("/api/v1/session/preview.png") > 0
    });
}

/// Every page and overlay draws; a layout that panics fails here.
#[test]
fn test_the_pages_draw() {
    covers!("F-CLT-07", "F-CLT-08");
    let draw = |app: App| {
        let app = Rc::new(RefCell::new(app));
        let mut router = Router::new(Box::new(Shell::new(app.clone())));
        router.frame(1280.0, 0);
        (app, router)
    };
    let home = Home::new("");
    let missing = StartMode::Missing(vec![Missing::SignIn, Missing::Player]);
    draw(App::new(
        home.env(),
        ClientState::default(),
        missing,
        "",
        "",
    ));

    let sign_in = App::new(
        home.env(),
        ClientState::default(),
        StartMode::SignIn,
        "",
        "",
    );
    let (app, mut router) = draw(sign_in);
    // Code is focused first: open its keys and draw them.
    app.borrow_mut().act(Action::Confirm);
    router.frame(1280.0, 0);
    assert!(app.borrow().takes_text());

    let host = FakeHost::start(plain(true));
    let mut c = Client::new(&host, &home);
    c.until("the tiles", |a| !a.shown().is_empty());
    let app = Rc::new(RefCell::new(c.app));
    let mut router = Router::new(Box::new(Shell::new(app.clone())));
    router.frame(1280.0, 0);
    app.borrow_mut().act(Action::Menu);
    router.frame(1280.0, 0);
    app.borrow_mut().act(Action::Back);
    app.borrow_mut().act(Action::Confirm);
    router.frame(1280.0, 0);
    assert!(matches!(app.borrow().page, Page::Session(_)));
}

//! The session detail and the text entry beside the look: the keyboard's
//! hint on a field, the preview a tile already holds, the failure reason
//! before the figures.

mod support;

use podstage_proto::Sid;
use podstage_remote::args::StartMode;
use podstage_remote::flow::Status;
use podstage_remote::screens::{App, Local, Page};
use podstage_remote::state::ClientState;
use podstage_sdlui::widgets::Image;
use podstage_sdlui::{Action, Bind, Dir};
use podstage_testkit::covers;
use serde_json::json;
use support::*;

fn sid(name: &str) -> Sid {
    Sid::parse(name).expect("sid")
}

fn picture() -> Image {
    Image {
        width: 1,
        height: 1,
        rgba: vec![9, 9, 9, 255].into(),
    }
}

/// `stream-a` and `stream-b` run; previews are refused.
fn two_running(r: &Req) -> Answer {
    let sandboxes = vec![
        sandbox("stream-a", true, json!([])),
        sandbox("stream-b", true, json!([])),
    ];
    match r.path.as_str() {
        "/api/v1/hello" => ok(hello()),
        "/api/v1/state" => ok(state(
            vec![session("stream-a"), session("stream-b")],
            sandboxes,
        )),
        _ => refuse(404, "not_found", json!({})),
    }
}

fn client(host: &FakeHost, home: &Home) -> (App, u64) {
    let state = ClientState {
        host: host.base.clone(),
        token: "test-token".to_owned(),
        device: "tablet".to_owned(),
        ..ClientState::default()
    };
    let mut app = App::new(home.env(), state, StartMode::Tiles, "", "");
    let mut now = 0;
    until("the state", || {
        now += 100;
        app.tick(now);
        app.host_state.is_some()
    });
    (app, now)
}

#[test]
fn test_the_detail_shows_the_tiles_preview_and_keeps_the_others() {
    covers!("F-CLT-05");
    let host = FakeHost::start(two_running);
    let home = Home::new("");
    let (mut app, mut now) = client(&host, &home);
    app.previews.insert(sid("stream-a"), picture());
    app.previews.insert(sid("stream-b"), picture());
    app.act(Action::Confirm);
    let Page::Session(page) = &app.page else {
        panic!("the session page");
    };
    assert!(page.preview.is_none(), "not fetched yet");
    assert!(app.session_preview(page).is_some(), "the tile's picture");
    // Polls come and fail: the last pictures of running sessions stay.
    for _ in 0..12 {
        now += 1000;
        app.tick(now);
    }
    assert!(app.previews.contains_key(&sid("stream-a")));
    assert!(app.previews.contains_key(&sid("stream-b")));
}

#[test]
fn test_a_failure_reason_comes_first() {
    covers!("F-CLT-05");
    let host = FakeHost::start(two_running);
    let home = Home::new("");
    let (mut app, _) = client(&host, &home);
    let local = Local {
        status: Some(Status::StartFailed("the image is missing".to_owned())),
        failed: true,
        ..Local::default()
    };
    app.local.insert(sid("stream-a"), local);
    let lines = app.session_lines(&sid("stream-a"));
    assert!(
        lines.len() > 2,
        "the game and its figures follow: {lines:?}"
    );
    let first: Vec<&str> = lines.iter().take(2).map(|(l, _)| l.as_str()).collect();
    assert!(first.concat().contains("the image is missing"), "{lines:?}");
}

#[test]
fn test_return_on_a_field_reads_ok() {
    covers!("F-CLT-04");
    let host = FakeHost::start(two_running);
    let home = Home::new("");
    let (mut app, _) = client(&host, &home);
    // The New sandbox tile, its name field, the focus down on Cancel.
    for _ in 0..2 {
        app.act(Action::Move(Dir::Right));
    }
    app.act(Action::Confirm);
    assert!(app.takes_text());
    for _ in 0..4 {
        app.act(Action::Move(Dir::Down));
    }
    for _ in 0..2 {
        app.act(Action::Move(Dir::Right));
    }
    let hints = app.hints();
    let confirm = hints
        .items
        .iter()
        .find(|h| h.bind == Bind::Confirm)
        .expect("confirm");
    assert_eq!(confirm.label.as_deref(), Some("Cancel"), "the pad's focus");
    assert_eq!(confirm.keys.as_deref(), Some("OK"), "Return submits");
}

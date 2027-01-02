//! What a device that only plays finds in the client: its sandboxes, and
//! nothing the host would refuse it.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use podstage_remote::flow::Status;
use podstage_remote::screens::{App, Overlay, Page, Row, status_text};
use podstage_sdlui::{Action, Dir};
use podstage_testkit::covers;
use serde_json::{Value, json};
use support::client::*;
use support::*;

/// `state` for a device with `right`.
fn read_by(right: &str, sandboxes: Vec<Value>) -> Value {
    let mut state = state(vec![], sandboxes);
    state["right"] = json!(right);
    state
}

fn host_of(right: &'static str, names: &'static [&'static str]) -> FakeHost {
    FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/state" => {
            let own = names.iter().map(|n| sandbox(n, true, json!([])));
            ok(read_by(right, own.collect()))
        }
        _ => plain(false)(r),
    })
}

/// "New sandbox" is the tile after the last sandbox: a confirm there opens
/// the name entry.
fn offers_new(c: &mut Client) -> bool {
    for _ in 0..4 {
        c.app.act(Action::Move(Dir::Right));
    }
    c.app.act(Action::Confirm);
    matches!(&c.app.page, Page::Tiles(t) if t.entry.is_some())
}

#[test]
fn test_a_device_of_play_makes_and_changes_no_sandbox() {
    covers!("F-CLT-04", "F-CLT-05", "F-DEV-13");
    // An older host names no right: its devices manage.
    for (host, manages) in [
        (host_of("play", &["stream-a", "stream-b"]), false),
        (host_of("manage", &["stream-a", "stream-b"]), true),
        (FakeHost::start(plain(false)), true),
    ] {
        let home = Home::new("");
        let mut c = Client::new(&host, &home);
        c.until("the tiles", |a| !a.shown().is_empty());
        assert_eq!(c.app.no_sandbox(), None);
        assert_eq!(offers_new(&mut c), manages);
        let surface = c.app.rows(&sid("stream-a")).contains(&Row::Surface);
        assert_eq!(surface, manages, "the surface is a setting");
    }
}

#[test]
fn test_a_device_of_play_without_a_sandbox_is_told_where_to_get_one() {
    covers!("F-CLT-04", "F-DEV-13");
    let host = host_of("play", &[]);
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the first state", |a| a.host().state.is_some());
    let line = c.app.no_sandbox().expect("the line");
    assert!(line.contains("on the host"), "{line}");
    // Menu is all there is to press.
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.overlay, Some(Overlay::Menu(_))));
    // A managing device helps itself.
    let host = host_of("manage", &[]);
    let mut c = Client::new(&host, &home);
    c.until("the first state", |a| a.host().state.is_some());
    assert_eq!(c.app.no_sandbox(), None);
    assert!(offers_new(&mut c));
}

/// The right can change while the client is open: the next state takes the
/// tile and an open name entry away, or brings the tile.
#[test]
fn test_a_changed_right_counts_with_the_next_state() {
    covers!("F-CLT-04", "F-DEV-13");
    let plays = Arc::new(AtomicBool::new(false));
    let now = plays.clone();
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/state" => {
            let right = if now.load(Ordering::Acquire) {
                "play"
            } else {
                "manage"
            };
            ok(read_by(right, vec![sandbox("stream-a", true, json!([]))]))
        }
        // The host judges, not the page.
        "/api/v1/sandboxes" => refuse(403, "manage_only", json!({})),
        _ => plain(false)(r),
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the right", App::manages);
    assert!(offers_new(&mut c));
    plays.store(true, Ordering::Release);
    c.until("the lowered right", |a| !a.manages());
    assert!(matches!(&c.app.page, Page::Tiles(t) if t.entry.is_none()));
    assert!(!offers_new(&mut c));
    c.app.act(Action::Back);
    plays.store(false, Ordering::Release);
    c.until("the right again", App::manages);
}

/// The stand-in for a detail a device that only plays does not get reads in
/// the client's language.
#[test]
fn test_a_cut_detail_reads_in_the_clients_language() {
    covers!("F-DEV-16", "F-CLT-06");
    let detail = podstage_core::ops::play::reader::SEE_HOST.to_owned();
    for status in [Status::StartFailed(detail.clone()), Status::Refused(detail)] {
        let (text, _) = status_text("de", &sid("stream-a"), &status);
        assert!(text.contains("Protokoll auf dem Host"), "{text}");
    }
}

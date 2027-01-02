//! The session page of a sandbox another device plays: the two ways to join
//! it, only where its player can be asked.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use podstage_proto::host::{Over, Sends};
use podstage_remote::flow::{Note, Status};
use podstage_remote::screens::{Do, Row};
use podstage_testkit::covers;
use serde_json::json;
use support::client::*;
use support::*;

fn page(can_join: Arc<AtomicBool>) -> impl Fn(&Req) -> Answer + Send + Sync + 'static {
    move |r| match r.path.as_str() {
        "/api/v1/state" => {
            let mut running = session("stream-a");
            running["stream"] = json!({
                "state": "streaming", "device": "tablet", "since": 1, "mode": null,
                "codec": null,
            });
            if can_join.load(Ordering::Acquire) {
                running["stream"]["can_join"] = json!(true);
            }
            ok(state(
                vec![running],
                vec![sandbox("stream-a", true, json!([]))],
            ))
        }
        "/api/v1/session/stream" => refuse(409, "declined", json!({})),
        _ => plain(true)(r),
    }
}

/// Without a player to ask the page is what it was; with one the two ways
/// come below the main action, so nothing moves under the focus. What the
/// player said stays on the page, and the session is no failed start.
#[test]
fn test_the_page_offers_to_join_only_a_player_that_can_be_asked() {
    covers!("F-BSD-05");
    let can_join = Arc::new(AtomicBool::new(false));
    let host = FakeHost::start(page(can_join.clone()));
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    let sid = sid("stream-a");
    let (connect, surface) = (Row::Main(Do::Connect), Row::Surface);
    let (watch, pads) = (Row::Beside(Sends::Watch), Row::Beside(Sends::Pads));
    let alone = [connect.clone(), surface.clone(), Row::Back];
    assert_eq!(c.app.rows(&sid), alone);
    assert!(!c.text().contains("tablet"), "{}", c.text());

    can_join.store(true, Ordering::Release);
    c.until("the two ways", |a| a.rows(&sid).len() == 5);
    let all = [connect.clone(), watch, pads, surface, Row::Back];
    assert_eq!(c.app.rows(&sid), all);
    assert!(c.text().contains("stream-a is in use by tablet."));

    press(&mut c.app, 1);
    let declined = Status::Beside(Note::Declined("tablet".to_owned()));
    c.until("the answer", |a| a.rows(&sid).len() == 5);
    assert_eq!(c.status(), Some(declined));
    assert_eq!(host.last("/api/v1/session/stream").body["beside"], "watch");
    assert_eq!(c.app.rows(&sid)[0], connect, "no failed start");
    let text = c.text();
    assert!(text.contains("tablet does not let this device in."));
    assert!(!text.contains("keeps running"), "{text}");
}

/// The page of a sandbox this device may not open any more still says why
/// its stream ended, and nothing of the session.
#[test]
fn test_the_page_names_the_lost_right() {
    covers!("F-BSD-05");
    let host = FakeHost::start(|r| match r.path.as_str() {
        "/api/v1/state" => ok(state(
            vec![session("stream-a")],
            vec![sandbox("stream-a", false, json!([]))],
        )),
        _ => plain(true)(r),
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the state", |a| a.host().state.is_some());
    assert_eq!(c.text(), "");
    c.over(Over::Right);
    assert_eq!(c.text(), "This device may not open stream-a.");
}

/// That the player left is said only until somebody plays again.
#[test]
fn test_the_page_forgets_that_the_player_left_once_one_plays() {
    covers!("F-BSD-05");
    let can_join = Arc::new(AtomicBool::new(false));
    let host = FakeHost::start(page(can_join.clone()));
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.over(Over::Left);
    assert!(c.text().contains("tablet no longer plays stream-a."));
    can_join.store(true, Ordering::Release);
    c.until("the two ways", |a| a.rows(&sid("stream-a")).len() == 5);
    let text = c.text();
    assert!(!text.contains("no longer plays"), "{text}");
    assert!(text.contains("stream-a is in use by tablet."), "{text}");
}

impl Client {
    /// Its stream beside the tablet's is over.
    fn over(&mut self, why: Over) {
        let local = self.app.host_mut().local.entry(sid("stream-a"));
        let note = Note::Over(Some(why), "tablet".to_owned());
        local.or_default().status = Some(Status::Beside(note));
    }
}

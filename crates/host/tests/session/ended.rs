//! Every way the stream of a second device ends, and with it what the one
//! that plays said about it. Who lets it in: [`super::beside`].

use std::time::Duration;

use podstage_host::engine::RtspStep;
use podstage_host::session::beside::ALONE;
use podstage_host::session::state::HOLD;
use podstage_proto::host::beside::{Over, ToClient, ToHost};
use podstage_testkit::covers;

use super::beside::{
    PLAYER, SECOND, beside, beside_line, code, grace, handshake, play, played, plays, shown, there,
    watched,
};
use super::browser::{ORIGIN, READY, open, ticket};
use super::harness::{Client, Harness};

/// The streams beside the one that plays that were ended, and why.
fn parted(h: &Harness) -> Vec<(String, Option<Over>)> {
    h.engine.book().parted.clone()
}

fn phone_over(why: Over) -> Vec<(String, Option<Over>)> {
    vec![("phone".to_owned(), Some(why))]
}

/// A device that is let in and never connects ends with the hold, and the
/// gate closes with it.
#[test]
fn a_second_device_that_never_connects_is_ended() {
    covers!("F-BSD-02");
    let (h, refreshes, mut c) = played();
    beside(&mut c, 3, "phone", "watch");
    h.advance(HOLD - Duration::from_secs(1));
    refreshes.two();
    assert_eq!(there(&h), ["phone"]);
    assert!(h.admit(SECOND, RtspStep::Options));
    h.advance(Duration::from_secs(1));
    refreshes.two();
    assert!(there(&h).is_empty() && shown(&h).is_none());
    assert!(!h.admit(SECOND, RtspStep::Options));
}

/// A device that leaves by itself is gone from the state and the mark.
#[test]
fn a_second_device_that_leaves_is_shown_no_longer() {
    covers!("F-BSD-02");
    let (h, refreshes, mut c) = watched();
    h.engine.book().joined.clear();
    refreshes.two();
    assert_eq!(shown(&h), None);
    assert_eq!(h.engine.book().told.last(), Some(&ToClient::Beside(None)));
    // Its yes stands: the player let it in.
    assert_eq!(beside(&mut c, 4, "phone", "watch")["ok"], true);
    assert_eq!(h.engine.questions().len(), 1);
}

/// The service names a device that lost its right: its stream ends and the
/// yes to it, one that still joins loses its handshake and one that is asked
/// about its question, and nobody else notices.
#[test]
fn a_cancel_ends_the_second_device_alone() {
    covers!("F-BSD-02");
    let cancel = r#"{"type":"cancel","id":9,"device":"phone"}"#;
    let (h, _, mut c) = watched();
    assert_eq!(c.ask(cancel)["ok"], true);
    assert_eq!(parted(&h), phone_over(Over::Right));
    assert!(there(&h).is_empty() && shown(&h).is_none());
    let stream = h.stream().expect("stream.json");
    assert_eq!(stream.device.as_deref(), Some("tablet"));
    assert_eq!(h.engine.book().cancels, 0);
    h.engine.book().answer = Some(false);
    let again = beside(&mut c, 4, "phone", "watch");
    assert_eq!(code(&again), "declined", "the player is asked again");

    let (h, _, mut c) = played();
    beside(&mut c, 3, "phone", "watch");
    assert!(h.admit(SECOND, RtspStep::Options));
    c.ask(cancel);
    assert!(there(&h).is_empty() && !h.admit(SECOND, RtspStep::Options));

    let (h, _, mut c) = played();
    h.engine.book().answer = None;
    let mut phone = h.greeted();
    phone.send(&beside_line(2, "phone", "watch"));
    h.until("the player is asked", |h| !h.engine.questions().is_empty());
    c.ask(cancel);
    h.engine.says(ToHost::Answer { id: 1, allow: true });
    assert_eq!(code(&phone.line().expect("an answer")), "in_use");
    assert!(there(&h).is_empty());
}

/// Lost between the player's yes and the stream, the right still counts:
/// whichever is first, the device is not there afterwards.
#[test]
fn a_yes_lets_nobody_in_whose_right_went_meanwhile() {
    covers!("F-BSD-02");
    let (h, _, mut c) = played();
    {
        let mut book = h.engine.book();
        (book.answer, book.tell_held) = (None, true);
    }
    let mut phone = h.greeted();
    phone.send(&beside_line(2, "phone", "watch"));
    h.until("the player is asked", |h| !h.engine.questions().is_empty());
    c.send(r#"{"type":"cancel","id":9,"device":"phone"}"#);
    h.engine.says(ToHost::Answer { id: 1, allow: true });
    // Time for both to wait for the session.
    std::thread::sleep(Duration::from_millis(200));
    h.engine.book().tell_held = false;
    assert_eq!(c.line().expect("an answer")["ok"], true);
    phone.line().expect("an answer");
    assert!(there(&h).is_empty() && shown(&h).is_none());
}

/// The player ends it from its menu: that device hears who did, and is asked
/// about again.
#[test]
fn the_player_ends_the_stream_beside_it() {
    covers!("F-BSD-02");
    let (h, _, mut c) = watched();
    h.engine.says(ToHost::End);
    h.until("the stream beside it is over", |h| shown(h).is_none());
    assert_eq!(parted(&h), phone_over(Over::Player));
    assert_eq!(h.engine.book().cancels, 0);
    h.engine.book().answer = Some(false);
    assert_eq!(code(&beside(&mut c, 4, "phone", "watch")), "declined");
}

/// The player goes away: the second device streams on for a moment, then
/// its stream ends and the session waits out its own grace. The player
/// that comes back in time finds it still there.
#[test]
fn a_second_device_does_not_outlast_the_player() {
    covers!("F-BSD-02");
    let (h, refreshes, _c) = watched();
    grace(&h);
    refreshes.two();
    h.advance(ALONE - Duration::from_secs(1));
    refreshes.two();
    assert_eq!(there(&h), ["phone"]);
    h.engine.active(Duration::ZERO);
    h.until_phase("streaming");
    refreshes.two();
    h.advance(ALONE * 2);
    refreshes.two();
    assert_eq!(there(&h), ["phone"]);
    grace(&h);
    refreshes.two();
    h.advance(ALONE);
    refreshes.two();
    assert_eq!(parted(&h), phone_over(Over::Left));
    assert!(there(&h).is_empty() && shown(&h).is_none());
    assert_eq!(h.engine.book().cancels, 0);
}

/// Each way the session ends or gets another player ends the stream beside
/// it first: what runs next is never seen by a device somebody else let in.
#[test]
fn a_change_of_the_player_ends_the_second_device_before_it() {
    covers!("F-BSD-02");
    type Step = fn(&Harness, &mut Client);
    let ways: [(&str, Step, Over, &str); 5] = [
        (
            "another device resumes",
            |h, c| {
                grace(h);
                assert_eq!(plays(c, 9, "laptop")["resumed"], true);
            },
            Over::Taken,
            "resume",
        ),
        (
            "the same device resumes with a client that does not ask",
            |h, c| assert_eq!(h.prepare(c, 9, "tablet")["resumed"], true),
            Over::Left,
            "resume",
        ),
        (
            "the player's stream is cancelled",
            |_, c| {
                assert_eq!(
                    c.ask(r#"{"type":"cancel","id":9,"device":"tablet"}"#)["ok"],
                    true
                )
            },
            Over::Left,
            "cancel",
        ),
        (
            "any stream is cancelled",
            |_, c| assert_eq!(c.ask(r#"{"type":"cancel","id":9}"#)["ok"], true),
            Over::Left,
            "cancel",
        ),
        (
            "the grace is over",
            |h, _| {
                h.engine.active(Duration::from_secs(600));
                h.until_phase("idle");
            },
            Over::Left,
            "cancel",
        ),
    ];
    for (way, step, why, then) in ways {
        let (h, _, mut c) = watched();
        step(&h, &mut c);
        assert_eq!(parted(&h), phone_over(why), "{way}");
        assert!(there(&h).is_empty() && shown(&h).is_none(), "{way}");
        let calls = h.engine.book().calls.clone();
        let at = |call| calls.iter().rposition(|c| *c == call);
        assert!(at("part") < at(then), "{way}: {calls:?}");
    }
    let (h, _, _c) = watched();
    let engine = h.engine.clone();
    h.finish().expect("the streamer ends");
    assert_eq!(engine.book().parted, phone_over(Over::Ended));
}

/// A page joins no session of a client, it launches after one. With the
/// second device of the last session still there, that one goes first.
#[test]
fn a_browser_ends_the_second_device_before_it() {
    covers!("F-BSD-02");
    let h = Harness::start_browser(ORIGIN);
    let mut c = play(&h);
    assert_eq!(beside(&mut c, 3, "phone", "watch")["ok"], true);
    h.engine.book().status = None;
    let page = ticket(&mut c, 4, "laptop", "loopback");
    let port = h.file.ports.browser.expect("a page's port");
    let (kind, reply) = open(port, &page, ORIGIN).expect("the page connects");
    assert_eq!(kind, READY, "{reply}");
    assert_eq!(parted(&h), phone_over(Over::Taken));
    assert!(there(&h).is_empty() && shown(&h).is_none());
    let calls = h.engine.book().calls.clone();
    assert!(calls.ends_with(&["part", "browser"]), "{calls:?}");
}

/// What one player said is not said for the next, however the session
/// changed hands: each is asked itself.
#[test]
fn a_yes_ends_with_its_player() {
    covers!("F-BSD-02");
    let (h, _, mut c) = played();
    assert_eq!(beside(&mut c, 3, "phone", "pads")["ok"], true);
    for (id, device) in [(10, "laptop"), (20, "tablet")] {
        grace(&h);
        assert_eq!(plays(&mut c, id, device)["resumed"], true);
        handshake(&h, PLAYER);
        h.stream_to_client();
        h.engine.book().answer = Some(false);
        let again = beside(&mut c, id + 1, "phone", "watch");
        assert_eq!(code(&again), "declined", "{device}");
    }
    assert_eq!(h.engine.questions().len(), 3);
    c.ask(r#"{"type":"cancel","id":30}"#);
    assert_eq!(plays(&mut c, 31, "tablet")["resumed"], false);
    handshake(&h, PLAYER);
    h.stream_to_client();
    assert_eq!(code(&beside(&mut c, 32, "phone", "watch")), "declined");
    assert_eq!(h.engine.questions().len(), 4);
}

/// The player goes while it is asked: its yes lets nobody into what the next
/// one plays, now or later.
#[test]
fn a_late_yes_is_not_the_next_player_s() {
    covers!("F-BSD-02");
    let (h, _, mut c) = played();
    h.engine.book().answer = None;
    let mut phone = h.greeted();
    phone.send(&beside_line(2, "phone", "pads"));
    h.until("the player is asked", |h| !h.engine.questions().is_empty());
    grace(&h);
    assert_eq!(plays(&mut c, 3, "laptop")["resumed"], true);
    handshake(&h, PLAYER);
    h.engine.says(ToHost::Answer { id: 1, allow: true });
    h.stream_to_client();
    assert_eq!(code(&phone.line().expect("an answer")), "in_use");
    assert!(there(&h).is_empty() && !h.admit(SECOND, RtspStep::Options));
    h.engine.book().answer = Some(false);
    assert_eq!(code(&beside(&mut c, 4, "phone", "pads")), "declined");
    assert_eq!(h.engine.questions().len(), 2);
}

/// The player's own client comes back at once: the second device stays, and
/// the gate waits for the player's handshake, also past the tick's look.
#[test]
fn the_player_s_own_resume_keeps_the_second_device() {
    covers!("F-BSD-02");
    let (h, refreshes, mut c) = watched();
    assert_eq!(plays(&mut c, 4, "tablet")["resumed"], true);
    h.until_phase("streaming");
    refreshes.two();
    handshake(&h, PLAYER);
    assert_eq!(there(&h), ["phone"]);
    assert_eq!(shown(&h).as_deref(), Some("phone"));
    assert!(parted(&h).is_empty());
}

/// A no holds until the player's client connects again: pressed by mistake
/// it ends without a new session. Until then the player is asked once.
#[test]
fn a_no_ends_when_the_player_connects_again() {
    covers!("F-BSD-02");
    let (h, _, mut c) = played();
    h.engine.book().answer = Some(false);
    for id in 3..5 {
        assert_eq!(code(&beside(&mut c, id, "phone", "watch")), "declined");
    }
    assert_eq!(h.engine.questions().len(), 1);
    assert_eq!(plays(&mut c, 5, "tablet")["resumed"], true);
    handshake(&h, PLAYER);
    h.until_phase("streaming");
    h.engine.book().answer = Some(true);
    assert_eq!(code(&beside(&mut c, 6, "phone", "watch")), "ok");
    assert_eq!(h.engine.questions().len(), 2);
}

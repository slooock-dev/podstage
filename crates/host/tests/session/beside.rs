//! A second device beside the one that plays: who lets it in. How its stream
//! ends: [`super::ended`].

use std::time::Duration;

use podstage_host::engine::RtspStep;
use podstage_host::session::beside::ASK;
use podstage_host::session::state::HOLD;
use podstage_proto::host::beside::{ToClient, ToHost};
use podstage_proto::host::{Beside, Sends};
use podstage_testkit::covers;
use serde_json::Value;

use super::harness::{Client, Harness, RTSP, Refreshes, prepare_line};

pub const PLAYER: [u8; 4] = [192, 0, 2, 60];
pub const SECOND: [u8; 4] = [192, 0, 2, 61];
const GONE: Duration = Duration::from_secs(5);

/// A `prepare` of `device` at [`SECOND`] beside the one that plays.
pub fn beside(c: &mut Client, id: u64, device: &str, sends: &str) -> Value {
    c.ask(&beside_line(id, device, sends))
}

pub fn beside_line(id: u64, device: &str, sends: &str) -> String {
    let line = prepare_line(id, device, None).replace("192.0.2.60", "192.0.2.61");
    let who = format!(r#"{{"name":"The {device}","sends":"{sends}"}}"#);
    let fields = format!(r#"{{"sealed":true,"beside":{who},"#);
    line.replacen('{', &fields, 1)
}

/// The `prepare` of a player whose client takes questions.
pub fn plays(c: &mut Client, id: u64, device: &str) -> Value {
    let line = prepare_line(id, device, None);
    c.ask(&line.replacen('{', r#"{"lets_in":true,"#, 1))
}

/// A session the tablet plays, its handshake done; its player says yes.
pub fn played() -> (Harness, Refreshes, Client) {
    let (h, refreshes) = Harness::start_refreshing(600, HOLD);
    let c = play(&h);
    (h, refreshes, c)
}

pub fn play(h: &Harness) -> Client {
    h.engine.book().answer = Some(true);
    let mut c = h.greeted();
    assert_eq!(plays(&mut c, 2, "tablet")["ok"], true);
    handshake(h, PLAYER);
    h.stream_to_client();
    c
}

/// The same with the phone beside it, connected.
pub fn watched() -> (Harness, Refreshes, Client) {
    let (h, refreshes, mut c) = played();
    assert_eq!(beside(&mut c, 3, "phone", "watch")["ok"], true);
    handshake(&h, SECOND);
    connect(&h, "phone");
    refreshes.two();
    (h, refreshes, c)
}

pub fn handshake(h: &Harness, from: [u8; 4]) {
    assert!(h.admit(from, RtspStep::Setup("video".into())));
    assert!(h.admit(from, RtspStep::Play));
}

/// The control stream of `device` connected.
pub fn connect(h: &Harness, device: &str) {
    let mut book = h.engine.book();
    let joined = book.joined.iter_mut().find(|j| j.device == device);
    joined.expect("a device that joins").connected = true;
}

/// The player of the last launch or resume went, and comes back or not.
pub fn grace(h: &Harness) {
    h.engine.active(GONE);
    h.until_phase("grace");
}

pub fn there(h: &Harness) -> Vec<String> {
    let book = h.engine.book();
    book.joined.iter().map(|j| j.device.clone()).collect()
}

/// Who `stream.json` says is beside the one that plays.
pub fn shown(h: &Harness) -> Option<String> {
    h.stream().and_then(|s| s.beside).map(|g| g.device)
}

pub fn code(answer: &Value) -> &str {
    answer["error"]["code"].as_str().unwrap_or("ok")
}

/// The second device joins with keys of its own and what it may send; the
/// one that plays keeps the session, its keys and its place, and is told who
/// is there. The gate opens for the second one's address alone.
#[test]
fn a_second_device_joins_beside_the_one_that_plays() {
    covers!("F-BSD-01");
    let (h, refreshes, mut c) = played();
    assert_eq!(code(&h.prepare(&mut c, 3, "phone")), "in_use");
    let answer = beside(&mut c, 4, "phone", "pads");
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        (&answer["rtsp_port"], &answer["resumed"]),
        (&RTSP.into(), &true.into())
    );
    assert_eq!(shown(&h).as_deref(), Some("phone"), "before it connects");
    assert!(!h.admit(PLAYER, RtspStep::Setup("video".into())));
    handshake(&h, SECOND);
    connect(&h, "phone");
    refreshes.two();
    assert_eq!(
        h.engine.questions(),
        [(1, "The phone".to_owned(), Sends::Pads)]
    );
    {
        let book = h.engine.book();
        let mark = ToClient::Beside(Some(Beside {
            name: "The phone".to_owned(),
            sends: Sends::Pads,
        }));
        assert_eq!(book.told.last(), Some(&mark));
        assert_eq!(book.joins[0].sends, Sends::Pads);
        assert!(book.resumes.is_empty() && book.cancels == 0);
    }
    let stream = h.stream().expect("stream.json");
    assert_eq!(stream.device.as_deref(), Some("tablet"));
    let guest = stream.beside.expect("the device beside it");
    assert_eq!(guest.sends, Sends::Pads);
}

/// One device, as before: nothing is told, asked or joined, and the stream
/// state has the words it had.
#[test]
fn a_session_of_one_device_hears_nothing_new() {
    covers!("F-BSD-01");
    let (h, refreshes) = Harness::start_refreshing(600, HOLD);
    let mut c = h.greeted();
    assert_eq!(h.prepare(&mut c, 2, "tablet")["ok"], true);
    handshake(&h, PLAYER);
    h.stream_to_client();
    refreshes.two();
    grace(&h);
    assert_eq!(h.prepare(&mut c, 3, "laptop")["resumed"], true);
    handshake(&h, PLAYER);
    h.stream_to_client();
    let text = std::fs::read_to_string(h.dir.path().join("stream.json")).expect("stream.json");
    let state: Value = serde_json::from_str(&text).expect("JSON");
    let words: Vec<&String> = state.as_object().expect("an object").keys().collect();
    assert_eq!(
        words,
        ["app_id", "codec", "device", "mode", "since", "state"]
    );
    assert_eq!(c.ask(r#"{"type":"cancel","id":4}"#)["ok"], true);
    let book = h.engine.book();
    assert!(book.told.is_empty(), "{:?}", book.told);
    assert_eq!(book.calls, ["launch", "launched", "resume", "cancel"]);
}

/// Where nobody can say yes, the answer comes at once and nobody is asked:
/// nobody plays, the player still connects, it is the same device, its
/// client takes no questions, or it is away.
#[test]
fn a_second_device_is_refused_at_once_without_a_player_to_ask() {
    covers!("F-BSD-01");
    let (h, _) = Harness::start_refreshing(600, HOLD);
    h.engine.book().answer = Some(true);
    let mut c = h.greeted();
    assert_eq!(code(&beside(&mut c, 2, "phone", "watch")), "in_use");
    plays(&mut c, 3, "tablet");
    assert_eq!(code(&beside(&mut c, 4, "phone", "watch")), "in_use");
    handshake(&h, PLAYER);
    h.stream_to_client();
    assert_eq!(code(&beside(&mut c, 5, "tablet", "watch")), "in_use");
    h.engine.book().deaf = true;
    assert_eq!(code(&beside(&mut c, 6, "phone", "watch")), "in_use");
    h.engine.book().deaf = false;
    grace(&h);
    assert_eq!(code(&beside(&mut c, 7, "phone", "watch")), "in_use");

    // Moonlight, a browser, an older client: none says that it asks.
    assert_eq!(h.prepare(&mut c, 8, "tablet")["resumed"], true);
    handshake(&h, PLAYER);
    h.stream_to_client();
    assert_eq!(h.stream().map(|s| s.lets_in), Some(false));
    assert_eq!(code(&beside(&mut c, 9, "phone", "watch")), "in_use");
    assert!(h.engine.questions().is_empty() && there(&h).is_empty());
}

/// The picture of the session leaves encrypted for the second device too:
/// the library hears that its client takes nothing less, and a request that
/// does not say so gets no stream and no question.
#[test]
fn a_second_device_gets_the_picture_encrypted_alone() {
    covers!("F-BSD-01", "F-HST-08");
    let (h, _, mut c) = played();
    let line = beside_line(3, "phone", "watch");
    for said in ["", r#""sealed":false,"#] {
        let plain = line.replace(r#""sealed":true,"#, said);
        assert_eq!(code(&c.ask(&plain)), "bad_request", "{plain}");
    }
    assert!(h.engine.questions().is_empty() && there(&h).is_empty());
    assert_eq!(beside(&mut c, 4, "phone", "watch")["ok"], true);
    assert!(h.engine.book().joins[0].sealed);
}

/// One at a time: while one is there or its question waits, another is
/// refused at once and the player hears nothing of it. The one that is there
/// may come again.
#[test]
fn one_second_device_at_a_time() {
    covers!("F-BSD-01");
    let (h, _, mut c) = watched();
    assert_eq!(code(&beside(&mut c, 4, "laptop", "watch")), "in_use");
    assert_eq!(beside(&mut c, 5, "phone", "watch")["ok"], true);
    assert_eq!(there(&h), ["phone"]);
    c.ask(r#"{"type":"cancel","id":6,"device":"phone"}"#);

    h.engine.book().answer = None;
    let mut laptop = h.greeted();
    laptop.send(&beside_line(2, "laptop", "watch"));
    h.until("the player is asked", |h| h.engine.questions().len() == 2);
    assert_eq!(code(&beside(&mut c, 7, "phone", "watch")), "in_use");
    assert_eq!(h.engine.questions().len(), 2);
    assert_eq!(
        c.ask(r#"{"type":"status","id":8}"#)["stream"]["state"],
        "streaming"
    );
    h.engine.says(ToHost::Answer { id: 2, allow: true });
    assert_eq!(laptop.line().expect("an answer")["ok"], true);
    assert_eq!(there(&h), ["laptop"]);
}

/// A device that asks again while its question waits is refused, and the
/// question stays the one on the player's screen: were it replaced, the
/// answer to it would count for nothing, and its *Refuse* never stand.
#[test]
fn a_question_that_waits_is_not_asked_again() {
    covers!("F-BSD-01");
    let (h, _, mut c) = played();
    h.engine.book().answer = None;
    let mut phone = h.greeted();
    phone.send(&beside_line(2, "phone", "watch"));
    h.until("the player is asked", |h| !h.engine.questions().is_empty());
    for (id, sends) in [(3, "watch"), (4, "pads")] {
        assert_eq!(code(&beside(&mut c, id, "phone", sends)), "in_use");
    }
    assert_eq!(h.engine.questions().len(), 1);
    h.engine.says(ToHost::Answer {
        id: 1,
        allow: false,
    });
    assert_eq!(code(&phone.line().expect("an answer")), "declined");
    assert_eq!(code(&beside(&mut c, 5, "phone", "watch")), "declined");
    assert_eq!(h.engine.questions().len(), 1);
}

/// Both handshakes run over one port and through one gate. While the
/// player's client comes back, a device with a yes of before waits for that
/// one's PLAY: let in earlier, it takes the gate from the player. A client
/// that never comes back keeps nobody out for longer than the hold.
#[test]
fn nobody_joins_while_the_player_s_client_comes_back() {
    covers!("F-BSD-02");
    let (h, _, mut c) = played();
    let joins = |id, c: &mut Client| {
        let answer = beside(c, id, "phone", "watch");
        h.engine.book().joined.clear();
        h.until("it left", |h| shown(h).is_none());
        code(&answer).to_owned()
    };
    assert_eq!(joins(3, &mut c), "ok");
    assert_eq!(plays(&mut c, 4, "tablet")["resumed"], true);
    h.until_phase("streaming");
    assert_eq!(joins(5, &mut c), "in_use");
    assert!(h.admit(PLAYER, RtspStep::Setup("video".into())));
    assert_eq!(joins(6, &mut c), "in_use");
    assert!(h.admit(PLAYER, RtspStep::Play));
    assert_eq!(joins(7, &mut c), "ok");

    assert_eq!(plays(&mut c, 8, "tablet")["resumed"], true);
    h.until_phase("streaming");
    h.advance(HOLD - Duration::from_secs(1));
    assert_eq!(joins(9, &mut c), "in_use");
    h.advance(Duration::from_secs(1));
    assert_eq!(joins(10, &mut c), "ok");
}

/// A no stands and a yes too: to watch for a device let in with pads, not
/// the other way round. A no to pads leaves watching to ask for.
#[test]
fn the_player_decides_who_joins() {
    covers!("F-BSD-01");
    let (h, _, mut c) = played();
    let mut asks = |id, device: &str, sends, yes| {
        h.engine.book().answer = Some(yes);
        let answer = beside(&mut c, id, device, sends);
        let result = code(&answer).to_owned();
        assert_eq!(there(&h).is_empty(), result != "ok", "{device}");
        // It leaves by itself: what the player said stays.
        h.engine.book().joined.clear();
        h.until("it left", |h| shown(h).is_none());
        (result, h.engine.questions().len())
    };
    let ok = |n| ("ok".to_owned(), n);
    let no = |n| ("declined".to_owned(), n);
    assert_eq!(asks(3, "phone", "watch", false), no(1));
    assert_eq!(asks(4, "phone", "watch", true), no(1));
    assert_eq!(asks(5, "phone", "pads", true), no(1));
    assert_eq!(asks(6, "laptop", "watch", true), ok(2));
    assert_eq!(asks(7, "laptop", "watch", false), ok(2));
    assert_eq!(asks(8, "laptop", "pads", true), ok(3));
    assert_eq!(asks(9, "laptop", "watch", false), ok(3));
    assert_eq!(asks(10, "pc", "pads", false), no(4));
    assert_eq!(asks(11, "pc", "watch", true), ok(5));
    assert_eq!(asks(12, "pc", "pads", true), no(5));
}

/// Nobody is let in before the answer, and none comes: the question is over
/// after its time, a late yes counts for nothing and the next try asks anew.
#[test]
fn an_unanswered_question_is_a_refusal() {
    covers!("F-BSD-01");
    let (h, refreshes, _c) = played();
    h.engine.book().answer = None;
    let mut phone = h.greeted();
    phone.send(&beside_line(2, "phone", "watch"));
    h.until("the player is asked", |h| !h.engine.questions().is_empty());
    h.advance(ASK - Duration::from_secs(1));
    refreshes.two();
    assert!(there(&h).is_empty() && !h.admit(SECOND, RtspStep::Options));
    h.advance(Duration::from_secs(1));
    assert_eq!(code(&phone.line().expect("an answer")), "unanswered");
    phone.send(&beside_line(3, "phone", "watch"));
    h.until("it is asked again", |h| h.engine.questions().len() == 2);
    h.engine.says(ToHost::Answer { id: 1, allow: true });
    h.engine.says(ToHost::Answer {
        id: 2,
        allow: false,
    });
    assert_eq!(code(&phone.line().expect("an answer")), "declined");
    assert!(there(&h).is_empty());
}

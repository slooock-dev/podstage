//! The session page follows the host: a session another surface stops
//! (the web UI) shows as stopped at the first state poll after the stop,
//! with no stream of this device, after its disconnect, and after a stream
//! the host ended.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use podstage_proto::api::limits::{POLL_PREVIEW_MS, POLL_STATE_MS};
use podstage_remote::flow::{Status, runs};
use podstage_remote::screens::{App, Do, Page, Row, Session};
use podstage_sdlui::Action;
use podstage_testkit::covers;
use support::client::*;
use support::*;

/// A 1x1 PNG, the picture of the running session.
const PICTURE: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 224, 228, 228, 252, 15, 0,
    1, 85, 1, 27, 70, 124, 185, 81, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// The routes of [`plain`] with `stream-a` running and its preview served
/// until `stopped` is set, as a stop on another surface ends it on the
/// host.
fn stopping(stopped: Arc<AtomicBool>) -> impl Fn(&Req) -> Answer + Send + Sync + 'static {
    let (running, gone) = (plain(true), plain(false));
    move |r| match r.path.as_str() {
        _ if stopped.load(Ordering::Acquire) => gone(r),
        "/api/v1/session/preview.png" => Answer {
            status: 200,
            headers: String::new(),
            body: PICTURE.to_vec(),
        },
        _ => running(r),
    }
}

fn session_page(app: &App) -> &Session {
    let Page::Session(page) = &app.page else {
        panic!("not on the session page");
    };
    page
}

/// The session page of `stream-a` shows a running session: Connect (or
/// Continue playing), its line, or the session's picture.
fn shows_running(app: &App) -> bool {
    let sid = sid("stream-a");
    let line = app
        .session_lines(&sid)
        .iter()
        .any(|(l, _)| l == "The session keeps running.");
    app.rows(&sid).first() == Some(&Row::Main(Do::Connect))
        || line
        || app.session_preview(session_page(app)).is_some()
}

/// The session page of `stream-a` with its session running and its
/// picture fetched.
fn open_running(c: &mut Client) {
    c.open_first_tile();
    c.until("the running session and its picture", |a| {
        shows_running(a) && a.session_preview(session_page(a)).is_some()
    });
}

/// Stops the session on the host, then runs the client's clock through one
/// state interval while its calls answer in real time: the page shows the
/// session stopped.
fn stop_on_host(c: &mut Client, stopped: &AtomicBool) {
    assert!(shows_running(&c.app), "the session runs before the stop");
    stopped.store(true, Ordering::Release);
    let end = c.now + POLL_STATE_MS;
    while c.now < end {
        c.now += 100;
        c.app.tick(c.now);
        std::thread::sleep(PAUSE);
    }
    // The answer of the poll that started within the interval.
    until("the stopped session within one state interval", || {
        c.app.tick(c.now);
        !shows_running(&c.app)
    });
    // And it stays stopped past the next preview poll.
    for _ in 0..POLL_PREVIEW_MS / 100 {
        c.now += 100;
        c.app.tick(c.now);
    }
    assert!(!shows_running(&c.app), "the stopped session stays stopped");
    assert_eq!(
        c.app.rows(&sid("stream-a")).first(),
        Some(&Row::Main(Do::Start))
    );
}

#[test]
fn test_session_view_sees_the_host_end_the_session_without_a_stream() {
    covers!("F-CLT-05", "F-CLT-04");
    let stopped = Arc::new(AtomicBool::new(false));
    let host = FakeHost::start(stopping(stopped.clone()));
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    open_running(&mut c);
    stop_on_host(&mut c, &stopped);
}

#[test]
fn test_session_view_sees_the_host_end_the_session_after_a_disconnect() {
    covers!("F-CLT-05", "F-CLT-06");
    let stopped = Arc::new(AtomicBool::new(false));
    let host = FakeHost::start(stopping(stopped.clone()));
    let home = Home::new(&ends("user"));
    let mut c = Client::new(&host, &home);
    open_running(&mut c);
    c.app.act(Action::Confirm);
    c.until("the disconnect", |a| {
        !a.streaming()
            && a.host()
                .local
                .get(&sid("stream-a"))
                .is_some_and(|l| l.returned)
    });
    c.until("the running session and its picture", |a| {
        shows_running(a) && a.session_preview(session_page(a)).is_some()
    });
    stop_on_host(&mut c, &stopped);
}

#[test]
fn test_session_view_sees_the_host_end_the_session_after_its_stream() {
    covers!("F-CLT-05", "F-CLT-06");
    let stopped = Arc::new(AtomicBool::new(false));
    let host = FakeHost::start(stopping(stopped.clone()));
    let home = Home::new(&ends("host"));
    let mut c = Client::new(&host, &home);
    open_running(&mut c);
    c.app.act(Action::Confirm);
    c.until("the end of the stream", |a| {
        let local = a.host().local.get(&sid("stream-a"));
        !a.streaming() && local.is_some_and(|l| l.status == Some(Status::SessionEnded))
    });
    stop_on_host(&mut c, &stopped);
}

#[test]
fn test_a_picture_answered_after_the_stop_is_not_shown() {
    covers!("F-CLT-05");
    // A preview asked while the session ran answers only after the state
    // that says it stopped.
    let stopped = Arc::new(AtomicBool::new(false));
    let (hold, release) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let running = stopping(stopped.clone());
    let (held, open) = (hold.clone(), release.clone());
    let host = FakeHost::start(move |r| {
        if r.path == "/api/v1/session/preview.png" && held.load(Ordering::Acquire) {
            until("the release of the picture", || {
                open.load(Ordering::Acquire)
            });
            return Answer {
                status: 200,
                headers: String::new(),
                body: PICTURE.to_vec(),
            };
        }
        running(r)
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    open_running(&mut c);
    hold.store(true, Ordering::Release);
    let asked = host.count("/api/v1/session/preview.png");
    c.until("a held preview call", |_| {
        host.count("/api/v1/session/preview.png") > asked
    });
    stopped.store(true, Ordering::Release);
    c.until("the stopped session", |a| !shows_running(a));
    // A stopped session is asked no picture: these are all the calls.
    let calls = host.count("/api/v1/session/preview.png");
    assert!(c.app.preview_pictures < calls, "a picture is still held");
    release.store(true, Ordering::Release);
    until("the picture of every preview call", || {
        c.app.tick(c.now);
        c.app.preview_pictures == calls
    });
    assert!(!shows_running(&c.app), "the late picture is dropped");
}

#[test]
fn test_a_stream_started_elsewhere_is_not_offered_to_continue() {
    covers!("F-CLT-05");
    let running = Arc::new(AtomicBool::new(true));
    let flag = running.clone();
    let host = FakeHost::start(move |r| plain(flag.load(Ordering::Acquire))(r));
    let home = Home::new(&ends("user"));
    let mut c = Client::new(&host, &home);
    let sid = sid("stream-a");
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid).first() == Some(&Row::Main(Do::Connect))
    });
    c.app.act(Action::Confirm);
    c.until("the end of the own stream", |a| {
        !a.streaming() && a.host().local.get(&sid).is_some_and(|l| l.returned)
    });
    // Ended on the web UI, then started from another device.
    running.store(false, Ordering::Release);
    c.until("the stopped session", |a| {
        a.rows(&sid).first() == Some(&Row::Main(Do::Start))
    });
    running.store(true, Ordering::Release);
    c.until("the session started elsewhere", |a| {
        a.rows(&sid).first() == Some(&Row::Main(Do::Connect))
    });
    assert!(
        !c.app.host().local[&sid].returned,
        "no stream of this device"
    );
    assert!(
        !c.text().contains("The session keeps running."),
        "{}",
        c.text()
    );
}

#[test]
fn test_an_ended_line_goes_when_the_session_starts_elsewhere() {
    covers!("F-CLT-05");
    let running = Arc::new(AtomicBool::new(true));
    let flag = running.clone();
    let host = FakeHost::start(move |r| plain(flag.load(Ordering::Acquire))(r));
    let home = Home::new(&ends("host"));
    let mut c = Client::new(&host, &home);
    let sid = sid("stream-a");
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid).first() == Some(&Row::Main(Do::Connect))
    });
    running.store(false, Ordering::Release);
    c.app.act(Action::Confirm);
    c.until("the ended stream", |a| {
        a.host()
            .local
            .get(&sid)
            .is_some_and(|l| l.status == Some(Status::SessionEnded))
            && a.rows(&sid).first() == Some(&Row::Main(Do::Start))
    });
    running.store(true, Ordering::Release);
    c.until("the session started elsewhere", |a| {
        a.rows(&sid).first() == Some(&Row::Main(Do::Connect))
    });
    assert_eq!(c.status(), None, "{}", c.text());
}

#[test]
fn test_an_ended_line_goes_when_the_flow_saw_the_session_end() {
    covers!("F-CLT-05");
    // A state shows the session ended while the flow waits for its ticket;
    // no state answers between the flow's end and the start elsewhere.
    let running = Arc::new(AtomicBool::new(true));
    let ticket_held = Arc::new(AtomicBool::new(true));
    let states_open = Arc::new(AtomicBool::new(true));
    let waiting = Arc::new(AtomicUsize::new(0));
    let (flag, ticket, open, held) = (
        running.clone(),
        ticket_held.clone(),
        states_open.clone(),
        waiting.clone(),
    );
    let host = FakeHost::start(move |r| {
        match r.path.as_str() {
            "/api/v1/session/stream" => {
                until("the release of the ticket", || {
                    !ticket.load(Ordering::Acquire)
                });
            }
            "/api/v1/state" if !open.load(Ordering::Acquire) => {
                held.fetch_add(1, Ordering::AcqRel);
                until("the release of the states", || open.load(Ordering::Acquire));
            }
            _ => {}
        }
        plain(flag.load(Ordering::Acquire))(r)
    });
    let home = Home::new(&ends("host"));
    let mut c = Client::new(&host, &home);
    let sid = sid("stream-a");
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid).first() == Some(&Row::Main(Do::Connect))
    });
    running.store(false, Ordering::Release);
    c.app.act(Action::Confirm);
    c.until("the ended session seen while the ticket is held", |a| {
        host.count("/api/v1/session/stream") == 1
            && a.host().state.as_ref().is_some_and(|s| !runs(s, &sid))
    });
    // The client asks one state at a time: a held call means every earlier
    // answer was read.
    states_open.store(false, Ordering::Release);
    c.until("a held state call", |_| waiting.load(Ordering::Acquire) > 0);
    ticket_held.store(false, Ordering::Release);
    c.until("the ended stream", |a| {
        a.host()
            .local
            .get(&sid)
            .is_some_and(|l| l.status == Some(Status::SessionEnded))
            && a.rows(&sid).first() == Some(&Row::Main(Do::Start))
    });
    running.store(true, Ordering::Release);
    states_open.store(true, Ordering::Release);
    c.until("the session started elsewhere", |a| {
        a.rows(&sid).first() == Some(&Row::Main(Do::Connect))
    });
    assert_eq!(c.status(), None, "{}", c.text());
}

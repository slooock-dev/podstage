//! The connect flow over a sandbox's login session.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use podstage_remote::flow::{Outcome, Request, Status};
use podstage_testkit::covers;
use serde_json::json;

use super::support::*;
use super::{Script, connect, request};

/// [`request`] with a settle no player outlasts: a signed-in login stream
/// ends on its own. With the short one a slow stand-in is stopped as signed
/// in, and while the host keeps the login the flow streams again.
fn unsettled() -> Request {
    Request {
        login_settle: Duration::from_secs(60),
        ..request(false)
    }
}

/// A host with a login session of `stream-a`: `finish` answers
/// `finish-login` by its count, `login` `sandboxes.list` by its count.
fn login_host(
    finish: impl Fn(usize) -> Answer + Send + Sync + 'static,
    login: impl Fn(usize) -> &'static str + Send + Sync + 'static,
) -> FakeHost {
    let (finished, listed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let routes = login_plain(move || finish(finished.fetch_add(1, Ordering::Relaxed)));
    FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/sandboxes" => ok(sandboxes(login(listed.fetch_add(1, Ordering::Relaxed)))),
        _ => routes(r),
    })
}

fn no_login() -> Answer {
    refuse(
        409,
        "blocked",
        json!({"blockers": [{"code": "no_login", "detail": "", "answers": []}]}),
    )
}

fn regular() -> Answer {
    refuse(409, "not_running", json!({}))
}

#[test]
fn test_a_login_is_finished_after_the_disconnect() {
    covers!("F-CLT-06", "F-RMT-06");
    // Signed in by the time of the disconnect: the job replaces the login.
    let host = login_host(
        |n| match n {
            0 => no_login(),
            1 => reply(202, json!({"job": "j1"})),
            _ => regular(),
        },
        |_| "logged_in",
    );
    let home = Home::new(&ends("user"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &unsettled(), &mut ui),
        Outcome::Returned
    );
    assert_eq!(
        host.count("/api/v1/session/stream"),
        1,
        "the user left: the library is not streamed"
    );
    assert_eq!(host.count(FINISH), 2);
    assert!(ui.seen.contains(&Status::FinishingLogin));
}

#[test]
fn test_a_login_without_sign_in_says_so() {
    covers!("F-RMT-06");
    let host = login_host(|_| no_login(), |_| "bootstrapped");
    let home = Home::new(&ends("user"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Returned
    );
    assert_eq!(ui.seen.last(), Some(&Status::NotSignedIn));
}

#[test]
fn test_a_regular_disconnect_says_nothing() {
    covers!("F-RMT-06", "F-CLT-06");
    // A regular session is never asked to finish: the state marks no
    // login, whatever finish-login would answer.
    for code in ["not_running", "busy"] {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            FINISH => refuse(409, code, json!({})),
            _ => plain(true)(r),
        });
        let mut ui = Script::default();
        let end = connect(&host, &Home::new(&ends("user")), &request(false), &mut ui);
        assert_eq!(end, Outcome::Returned);
        assert_eq!(
            ui.seen,
            vec![Status::Connecting, Status::Streaming],
            "{code}"
        );
        assert_eq!(host.count(FINISH), 0, "{code}");
        assert_eq!(host.count("/api/v1/sandboxes"), 0, "{code}");
    }
    // A login session another surface already continued: the host says so.
    for code in ["not_running", "busy"] {
        let host = login_host(move |_| refuse(409, code, json!({})), |_| "logged_in");
        let mut ui = Script::default();
        let end = connect(&host, &Home::new(&ends("user")), &unsettled(), &mut ui);
        assert_eq!(end, Outcome::Returned);
        assert!(!ui.seen.contains(&Status::NotSignedIn), "{code}");
    }
}

/// The host's refusal of a finish while another device holds the login
/// stream.
fn held_by_tablet() -> Answer {
    refuse(409, "busy", json!({"in_use_by": "tablet"}))
}

#[test]
fn test_another_holder_after_the_own_disconnect_says_nothing() {
    covers!("F-RMT-06", "F-CLT-06");
    // Not signed in at the connect; after this device's disconnect another
    // device resumed the login stream in its grace.
    let host = login_host(
        |n| match n {
            0 => no_login(),
            _ => held_by_tablet(),
        },
        |_| "bootstrapped",
    );
    let mut ui = Script::default();
    let end = connect(&host, &Home::new(&ends("user")), &request(false), &mut ui);
    assert_eq!(end, Outcome::Returned);
    assert_eq!(ui.seen, vec![Status::Connecting, Status::Streaming]);
    assert_eq!(
        host.count(FINISH),
        2,
        "asked once more after the disconnect"
    );
    assert_eq!(host.count("/api/v1/session/stream"), 1);
}

#[test]
fn test_another_holder_is_named_when_the_continue_was_asked() {
    covers!("F-RMT-06", "F-RMT-05");
    let host = login_host(|_| held_by_tablet(), |_| "logged_in");
    let mut ui = Script::default();
    let end = connect(&host, &Home::new(&ends("user")), &request(false), &mut ui);
    assert_eq!(end, Outcome::Blocked);
    assert_eq!(ui.seen, vec![Status::InUse("tablet".to_owned())]);
    assert_eq!(host.count("/api/v1/session/stream"), 0, "nothing streamed");
    // The lock of another caller (busy without a holder) stays quiet.
    let locked = login_host(|_| refuse(409, "busy", json!({})), |_| "logged_in");
    let mut ui = Script::default();
    let end = connect(&locked, &Home::new(&ends("user")), &unsettled(), &mut ui);
    assert_eq!(end, Outcome::Returned);
    assert!(!ui.seen.iter().any(|s| matches!(s, Status::InUse(_))));
}

#[test]
fn test_a_signed_in_login_is_continued_without_a_stream_of_it() {
    covers!("F-RMT-06");
    let host = login_host(
        |n| match n {
            0 => reply(202, json!({"job": "j1"})),
            _ => regular(),
        },
        |_| "logged_in",
    );
    let mut ui = Script::default();
    let end = connect(&host, &Home::new(&ends("user")), &request(false), &mut ui);
    assert_eq!(end, Outcome::Returned);
    assert_eq!(
        ui.seen,
        vec![
            Status::FinishingLogin,
            Status::Connecting,
            Status::Streaming
        ]
    );
}

#[test]
fn test_a_sign_in_during_the_stream_ends_it_and_continues() {
    covers!("F-RMT-06", "F-CLT-06");
    // The second look sees the sign-in; the login stream never ends itself.
    // The host's continue, not the player, marks the second stream: the stop
    // of the first may come before its script ran a line.
    let home = Home::new(&format!(
        "if [ -e \"$dir/second\" ]; then\n{}else\nexec sleep 60\nfi\n",
        ends("user")
    ));
    let second = home.run().join("second");
    let host = login_host(
        move |n| match n {
            0 => no_login(),
            1 => {
                std::fs::write(&second, "").expect("mark");
                reply(202, json!({"job": "j1"}))
            }
            _ => regular(),
        },
        |n| if n == 0 { "bootstrapped" } else { "logged_in" },
    );
    let mut ui = Script::default();
    let began = std::time::Instant::now();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Returned
    );
    assert!(began.elapsed() < Duration::from_secs(15));
    assert_eq!(host.count("/api/v1/session/stream"), 2);
    assert!(ui.seen.contains(&Status::FinishingLogin), "{:?}", ui.seen);
}

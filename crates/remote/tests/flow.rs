//! The connect flow against a fake host and a stand-in `podstage-play`.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use podstage_proto::api::StreamMode;
use podstage_proto::{Code, Sid};
use podstage_remote::flow::{self, Outcome, Question, Reply, Request, Status};
use podstage_remote::play::{End, Event};
use podstage_remote::state::Pointer;
use podstage_remote::stream::StreamSettings;
use podstage_testkit::covers;
use serde_json::json;
use support::*;

#[derive(Default)]
struct Script {
    seen: Vec<Status>,
    asked: Vec<Question>,
    reply: Option<Reply>,
}

impl flow::Ui for Script {
    fn status(&mut self, status: Status) {
        self.seen.push(status);
    }
    fn ask(&mut self, question: Question) -> Reply {
        self.asked.push(question);
        self.reply.unwrap_or(Reply::No)
    }
    fn pick_resolution(&mut self, _: Vec<String>) -> Option<String> {
        None
    }
    fn decode_ms(&mut self, _: f64) {}
    fn cancelled(&self) -> bool {
        false
    }
}

fn request(login: bool) -> Request {
    Request {
        sandbox: Sid::parse("stream-a").expect("sid"),
        login,
        mode: StreamMode {
            width: 1280,
            height: 800,
            fps: 60,
        },
        pointer: Pointer::Game,
        stream: StreamSettings::default(),
        retry_pause: PAUSE,
        login_settle: PAUSE * 5,
        login_poll: PAUSE * 2,
    }
}

/// [`request`] with a settle no player outlasts: a signed-in login stream
/// ends on its own. With the short one a slow stand-in is stopped as signed
/// in, and while the host keeps the login the flow streams again.
fn unsettled() -> Request {
    Request {
        login_settle: Duration::from_secs(60),
        ..request(false)
    }
}

fn connect(host: &FakeHost, home: &Home, req: &Request, ui: &mut Script) -> Outcome {
    let quit = AtomicBool::new(false);
    flow::connect(&host.client(), &home.player(), req, ui, &quit).expect("no call error")
}

#[test]
fn test_flow_streams_without_pairing() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(plain(false));
    let home = Home::new(&ends("user"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Returned
    );
    assert_eq!(
        ui.seen,
        vec![Status::Starting, Status::Connecting, Status::Streaming]
    );
    let stream = host.last("/api/v1/session/stream");
    assert_eq!(stream.body["kind"], "native", "{:?}", stream.body);
    assert_eq!(stream.body["mode"]["width"], 1280);
    assert_eq!(stream.auth.as_deref(), Some("Bearer test-token"));
    for r in host.requests() {
        assert!(
            !r.path.contains("pair") && !r.path.contains("devices"),
            "{}",
            r.path
        );
    }
}

#[test]
fn test_ticket_file_is_0600() {
    covers!("R-CLT-05", "F-RMT-01");
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!(
        "stat -c %a \"$2\" \"$(dirname \"$2\")\" > \"$dir/modes\"\necho \"$@\" > \"$dir/args\"\n{}",
        ends("user")
    ));
    connect(&host, &home, &request(false), &mut Script::default());
    assert_eq!(home.read("modes"), "600\n700\n");
    let args = home.read("args");
    let path = args.split_whitespace().nth(1).expect("ticket path");
    assert!(args.starts_with("--ticket "), "{args}");
    assert!(args.trim_end().ends_with("--fullscreen"), "{args}");
    assert!(
        !std::path::Path::new(path).exists(),
        "the ticket is removed"
    );
}

#[test]
fn test_desktop_pointer_reaches_the_player() {
    covers!("F-RMT-07");
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
    let req = Request {
        pointer: Pointer::Desktop,
        ..request(false)
    };
    connect(&host, &home, &req, &mut Script::default());
    assert!(home.read("args").trim_end().ends_with("--absolute-mouse"));
}

#[test]
fn test_end_session_stops_the_session() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!(
        "echo '{{\"event\":\"menu\",\"choice\":\"end_session\"}}'\n{}",
        ends("user")
    ));
    let end = connect(&host, &home, &request(false), &mut Script::default());
    assert_eq!(end, Outcome::Stopped);
    assert_eq!(host.count("/api/v1/session/stop"), 1);
}

#[test]
fn test_start_answers_the_blockers_it_is_asked() {
    covers!("F-CLT-06", "F-RMT-02");
    let blocked = |r: &Req| match r.path.as_str() {
        "/api/v1/session/check" => ok(json!({"blockers": [
            {"code": "desktop_steam", "detail": "", "answers": ["confirm_desktop_steam"]},
        ]})),
        _ => plain(false)(r),
    };
    let host = FakeHost::start(blocked);
    let home = Home::new(&ends("user"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Cancelled
    );
    assert_eq!(host.count("/api/v1/session/start"), 0, "no is no start");

    ui.reply = Some(Reply::Yes);
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Returned
    );
    let start = host.last("/api/v1/session/start").body;
    assert_eq!(start["confirm_desktop_steam"], true, "{start}");
}

#[test]
fn test_a_blocker_without_an_answer_blocks() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/session/check" => ok(json!({"blockers": [
            {"code": "image_missing", "detail": "", "answers": []},
        ]})),
        _ => plain(false)(r),
    });
    let mut ui = Script::default();
    let end = connect(&host, &Home::new(""), &request(false), &mut ui);
    assert_eq!(end, Outcome::Blocked);
    assert_eq!(ui.seen, vec![Status::Blocked(Code::ImageMissing)]);
    assert!(ui.asked.is_empty());
}

#[test]
fn test_a_busy_ticket_names_the_holder() {
    covers!("F-RMT-05");
    for (extra, want) in [
        (
            json!({"in_use_by": "tablet"}),
            Status::InUse("tablet".to_owned()),
        ),
        (json!({"in_use_by": ""}), Status::Blocked(Code::Busy)),
    ] {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/session/stream" => refuse(409, "busy", extra.clone()),
            _ => plain(true)(r),
        });
        let mut ui = Script::default();
        connect(&host, &Home::new(""), &request(false), &mut ui);
        assert_eq!(ui.seen.last(), Some(&want));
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

#[test]
fn test_the_ticket_is_removed_after_every_error_exit() {
    covers!("R-CLT-05", "F-RMT-01");
    let player = |code| Home::new(&format!("echo \"$2\" > \"$dir/path\"\nexit {code}\n"));
    for code in [2, 3, 4] {
        let home = player(code);
        let host = FakeHost::start(plain(true));
        let end = connect(&host, &home, &request(false), &mut Script::default());
        assert_eq!(end, Outcome::Failed);
        let path = home.read("path");
        assert!(!path.trim().is_empty());
        assert!(!std::path::Path::new(path.trim()).exists(), "exit {code}");
    }
}

#[test]
fn test_stop_ends_the_player_and_its_children() {
    covers!("R-CLT-05", "F-RMT-01");
    // The helper outlives the wait for its end below: only the stop of the
    // player's group ends it in time.
    let home = Home::new(&format!(
        "sleep {} &\necho $! > \"$dir/child\"\necho '{{\"event\":\"connected\"}}'\nwait\n",
        2 * podstage_testkit::wait::LIVENESS.as_secs()
    ));
    let player = home.player();
    let stop = Arc::new(AtomicBool::new(false));
    let ticket = serde_json::from_value(ticket()).expect("ticket");
    let flag = stop.clone();
    let began = std::time::Instant::now();
    let end = player.play(
        &ticket,
        Pointer::Game,
        &StreamSettings::default(),
        &stop,
        &mut |e| {
            if e == Event::Connected {
                flag.store(true, Ordering::Release);
            }
        },
    );
    assert_eq!(end, End::Stopped);
    assert!(began.elapsed() < Duration::from_secs(10));
    let child = format!("/proc/{}/stat", home.read("child").trim());
    until("the helper of the player is gone", || {
        std::fs::read_to_string(&child).map_or(true, |s| s.contains(") Z "))
    });
}

#[test]
fn test_a_missing_player_is_named_and_starts_nothing() {
    covers!("F-RMT-01");
    let host = FakeHost::start(plain(false));
    let mut player = Home::new("").player();
    player.binary = None;
    let mut ui = Script::default();
    let quit = AtomicBool::new(false);
    let end = flow::connect(&host.client(), &player, &request(false), &mut ui, &quit);
    assert_eq!(end.expect("no call"), Outcome::Failed);
    assert_eq!(ui.seen, vec![Status::NoPlayer]);
    assert!(host.requests().is_empty());
}

#[test]
fn test_a_ticket_the_host_drops_is_asked_again() {
    covers!("T-CLT-05", "F-CLT-06");
    let asked = AtomicUsize::new(0);
    let host = FakeHost::start(move |r: &Req| {
        if r.path == "/api/v1/session/stream" && asked.fetch_add(1, Ordering::Relaxed) < 2 {
            return Answer {
                status: 0,
                headers: String::new(),
                body: Vec::new(),
            };
        }
        plain(true)(r)
    });
    let home = Home::new(&ends("user"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Returned
    );
    assert_eq!(host.count("/api/v1/session/stream"), 3);
}

#[test]
fn test_an_answered_blocker_is_not_asked_again() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/session/start" => refuse(
            409,
            "blocked",
            json!({"blockers": [{"code": "desktop_steam", "detail": "",
                "answers": ["confirm_desktop_steam", "always_close_desktop_steam"]}]}),
        ),
        _ => plain(false)(r),
    });
    let mut ui = Script {
        reply: Some(Reply::Yes),
        ..Script::default()
    };
    let end = connect(&host, &Home::new(""), &request(false), &mut ui);
    assert_eq!(end, Outcome::Blocked);
    assert_eq!(ui.asked.len(), 1);
}

#[test]
fn test_no_call_lies_between_the_ticket_and_the_player() {
    covers!("F-CLT-06", "F-RMT-01");
    // The state stops answering once the ticket is out.
    let issued = Arc::new(AtomicBool::new(false));
    let seen = issued.clone();
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/session/stream" => {
            seen.store(true, Ordering::Release);
            plain(true)(r)
        }
        "/api/v1/state" if seen.load(Ordering::Acquire) => refuse(500, "internal", json!({})),
        _ => plain(true)(r),
    });
    let mut ui = Script::default();
    let end = connect(&host, &Home::new(&ends("host")), &request(false), &mut ui);
    assert_eq!(end, Outcome::Ended);
    assert!(issued.load(Ordering::Acquire));
}

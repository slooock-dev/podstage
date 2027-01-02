//! The connect flow as the screens run it: cancel, retry, leaving.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use podstage_remote::flow::Status;
use podstage_remote::screens::{Do, Page, Row, Shell, status_text};
use podstage_sdlui::{Action, Dir, Router};
use podstage_testkit::covers;
use serde_json::json;
use support::client::*;
use support::*;

/// The text of the page and what lies over it.
fn drawn(c: Client) -> (Client, String) {
    let Client { app, now } = c;
    let app = Rc::new(RefCell::new(app));
    let mut router = Router::new(Box::new(Shell::new(app.clone())));
    let text = router.frame(1280.0, now).texts().join("\n");
    drop(router);
    let app = Rc::into_inner(app).expect("one owner").into_inner();
    (Client { app, now }, text)
}

/// A running login session of `stream-a` whose stream `holder` holds.
fn streamed_by(holder: &str, r: &Req) -> Answer {
    match r.path.as_str() {
        "/api/v1/state" => {
            let mut entry = session("stream-a");
            entry["login"] = json!(true);
            entry["stream"] = json!({"state": "streaming", "device": holder, "since": 2,
                                     "mode": null, "codec": null});
            ok(state(
                vec![entry],
                vec![sandbox("stream-a", true, json!([]))],
            ))
        }
        _ => plain(true)(r),
    }
}

#[test]
fn test_cancel_frees_the_screens_and_drops_late_questions() {
    covers!("F-CLT-05", "F-CLT-06");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/session/check" => {
            std::thread::sleep(PAUSE * 30);
            ok(json!({"blockers": [
                {"code": "desktop_steam", "detail": "", "answers": ["confirm_desktop_steam"]},
            ]}))
        }
        _ => plain(false)(r),
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.app.act(Action::Confirm);
    until("the check", || host.count("/api/v1/session/check") == 1);
    c.app.act(Action::Back);
    assert!(matches!(c.app.page, Page::Tiles(_)));
    for _ in 0..60 {
        c.now += 100;
        c.app.tick(c.now);
        std::thread::sleep(PAUSE);
    }
    assert!(
        c.app.overlay.is_none(),
        "no question of a flow that was left"
    );
    assert_eq!(host.count("/api/v1/session/start"), 0);
}

#[test]
fn test_a_failed_login_stream_is_still_finished_after_a_retry() {
    covers!("F-RMT-06", "F-CLT-05");
    use std::sync::atomic::{AtomicUsize, Ordering};
    let finished = AtomicUsize::new(0);
    let host = FakeHost::start(login_plain(move || {
        let blocked = json!({"blockers": [{"code": "no_login", "detail": "", "answers": []}]});
        match finished.fetch_add(1, Ordering::Relaxed) {
            // Before each of the two streams: no sign-in yet.
            0 | 1 => refuse(409, "blocked", blocked),
            2 => reply(202, json!({"job": "j1"})),
            _ => refuse(409, "not_running", json!({})),
        }
    }));
    // The first stream breaks; the ones after it end by the user.
    let home = Home::new(&format!(
        "if [ -e \"$dir/second\" ]; then\n{}else\n: > \"$dir/second\"\nexit 2\nfi\n",
        ends("user")
    ));
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 2
    });
    c.app.act(Action::Confirm);
    c.until("the failure", |a| {
        a.host()
            .local
            .get(&sid("stream-a"))
            .is_some_and(|l| l.failed)
    });
    c.app.act(Action::Confirm);
    c.until("the finish after the disconnect", |a| {
        a.host()
            .local
            .get(&sid("stream-a"))
            .is_some_and(|l| l.returned)
    });
    assert_eq!(host.count("/api/v1/session/stream"), 2);
    assert_eq!(host.count(FINISH), 3);
}

#[test]
fn test_the_detail_of_the_player_is_cleaned_and_bounded() {
    covers!("F-CLT-06");
    let detail = format!("\u{1b}[31mno\nroute{}", "x".repeat(500));
    let shown = |exit| {
        let status = Status::PlayFailed {
            exit,
            detail: detail.clone(),
        };
        status_text("en", &sid("stream-a"), &status).0
    };
    let second = shown(2).lines().nth(1).expect("the detail").to_owned();
    assert!(second.starts_with("[31mnoroute"), "{second}");
    assert_eq!(second.chars().count(), 200);
    assert_eq!(shown(3).lines().count(), 1, "another exit shows no detail");
}

/// A stream whose encryption was struck on the way says so in words of its
/// own, in both languages, without the player's detail.
#[test]
fn test_a_stream_without_its_encryption_says_so() {
    covers!("F-CLT-06");
    let shown = |lang| {
        let status = Status::PlayFailed {
            exit: 5,
            detail: "English for the log".to_owned(),
        };
        status_text(lang, &sid("stream-a"), &status).0
    };
    for (lang, word) in [("en", "encryption"), ("de", "Verschlüsselung")] {
        let text = shown(lang);
        assert!(text.contains(word), "{text}");
        assert!(!text.contains("for the log"), "{text}");
    }
}

#[test]
fn test_leaving_while_the_ticket_is_asked_leaves_nothing_behind() {
    covers!("R-CLT-05", "F-RMT-01");
    let host = FakeHost::start(|r: &Req| {
        if r.path == "/api/v1/session/stream" {
            std::thread::sleep(PAUSE * 30);
        }
        plain(true)(r)
    });
    let home = Home::new("echo ran > \"$dir/ran\"\nexec sleep 60\n");
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 2
    });
    c.app.act(Action::Confirm);
    until("the ticket request", || {
        host.count("/api/v1/session/stream") == 1
    });
    let began = std::time::Instant::now();
    c.app.shutdown();
    assert!(began.elapsed() >= PAUSE * 20, "waits for the flow");
    assert_eq!(home.read("ran"), "");
    let left = std::fs::read_dir(home.dirs().runtime).map_or(0, |d| d.count());
    assert_eq!(left, 0);
}

#[test]
fn test_a_held_login_stream_is_not_continued_before_the_ticket() {
    covers!("F-RMT-05", "F-RMT-06");
    // This device signed in as `tablet`; the host's name for a holder does
    // not say whether it is this one.
    for holder in ["steamdeck", "tablet", "tablet 2"] {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/session/stream" => refuse(409, "busy", json!({"in_use_by": holder})),
            FINISH => reply(202, json!({"job": "j1"})),
            _ => streamed_by(holder, r),
        });
        let home = Home::new("");
        let mut c = Client::new(&host, &home);
        c.open_first_tile();
        c.until("the running session", |a| {
            a.rows(&sid("stream-a")).len() > 2
        });
        c.app.act(Action::Confirm);
        c.until("the refusal", |a| {
            a.host()
                .local
                .get(&sid("stream-a"))
                .is_some_and(|l| l.failed)
        });
        let busy = format!("stream-a is in use by {holder}. Disconnect there first.");
        assert!(c.text().contains(&busy), "{}", c.text());
        assert_eq!(host.count(FINISH), 0, "{holder}");
    }
}

#[test]
fn test_quit_ends_a_watched_login_stream_without_waiting_for_the_host() {
    covers!("R-CLT-05", "F-RMT-06");
    use std::sync::atomic::{AtomicUsize, Ordering};
    let looked = AtomicUsize::new(0);
    let routes = login_plain(|| {
        refuse(
            409,
            "blocked",
            json!({"blockers": [{"code": "no_login", "detail": "", "answers": []}]}),
        )
    });
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        CHECK => {
            // Every look of the watcher hangs, as with a slow podman.
            if looked.fetch_add(1, Ordering::Relaxed) > 0 {
                std::thread::sleep(std::time::Duration::from_secs(12));
            }
            ok(check(false))
        }
        _ => routes(r),
    });
    let home = Home::new("echo $$ > \"$dir/pid\"\nexec sleep 60\n");
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 2
    });
    c.app.act(Action::Confirm);
    until("the watcher's look", || {
        host.count(CHECK) == 2 && !home.read("pid").is_empty()
    });
    let began = std::time::Instant::now();
    c.app.shutdown();
    assert!(began.elapsed() < std::time::Duration::from_secs(3));
    let stat = format!("/proc/{}/stat", home.read("pid").trim());
    let gone = std::fs::read_to_string(&stat).map_or(true, |s| s.contains(") Z "));
    assert!(gone, "podstage-play ended before the client did");
}

#[test]
fn test_a_stream_that_does_not_fit_leaves_the_session_shown_running() {
    covers!("F-CLT-05", "F-CLT-06");
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let running = Arc::new(AtomicBool::new(true));
    let flag = running.clone();
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/session/stream" => refuse(
            500,
            "internal",
            json!({"detail": "The running session streams HDR, and this client asks for SDR."}),
        ),
        _ => plain(flag.load(Ordering::Acquire))(r),
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 2
    });
    c.app.act(Action::Confirm);
    c.until("the offered restart", |a| a.overlay.is_some());
    c.app.act(Action::Back);
    c.until("the refusal", |a| {
        a.host()
            .local
            .get(&sid("stream-a"))
            .and_then(|l| l.status.as_ref())
            == Some(&Status::ResumeRefused)
    });
    c.until("the end of the flow", |a| {
        a.rows(&sid("stream-a")).first() != Some(&Row::Main(Do::Cancel))
    });
    // The tile and the page read the same state: running, not a failed start.
    assert_eq!(
        c.app.rows(&sid("stream-a")).first(),
        Some(&Row::Main(Do::Connect))
    );
    let line = "The running stream does not fit this client.";
    assert!(c.text().contains(line), "{}", c.text());
    // The line speaks of the running stream and goes with its session.
    running.store(false, Ordering::Release);
    c.until("the ended session", |a| {
        a.rows(&sid("stream-a")).first() == Some(&Row::Main(Do::Start))
    });
    assert_eq!(c.status(), None, "{}", c.text());
}

/// The question before a game ends: it says so, and a press too many ends
/// nothing.
#[test]
fn test_a_restart_is_asked_with_the_game_it_ends() {
    covers!("F-RMT-11", "F-CLT-06");
    use std::sync::atomic::{AtomicBool, Ordering};
    let stopped = AtomicBool::new(false);
    let host = FakeHost::start(move |r: &Req| {
        let gone = stopped.load(Ordering::Acquire);
        match r.path.as_str() {
            "/api/v1/session/stop" => stopped.store(true, Ordering::Release),
            "/api/v1/session/stream" if !gone => {
                let detail = "The running session streams HDR, and this client asks for SDR.";
                return refuse(500, "internal", json!({"detail": detail}));
            }
            "/api/v1/state" if !gone => {
                let mut entry = session("stream-a");
                entry["game"] = json!({"name": "Game A", "appid": null, "game": null});
                let own = sandbox("stream-a", true, json!([]));
                return ok(state(vec![entry], vec![own]));
            }
            _ => {}
        }
        plain(!gone)(r)
    });
    let home = Home::new(&ends("user"));
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 2
    });
    c.app.act(Action::Confirm);
    c.until("the question", |a| a.overlay.is_some());
    let (mut c, text) = drawn(c);
    assert!(text.contains("Restart the session?"), "{text}");
    assert!(text.contains("A restart ends Game A."), "{text}");
    // It starts on Cancel.
    c.app.act(Action::Confirm);
    c.until("the end of the flow", |a| {
        a.rows(&sid("stream-a")).first() != Some(&Row::Main(Do::Cancel))
    });
    assert_eq!(c.status(), Some(Status::ResumeRefused));
    assert_eq!(host.count("/api/v1/session/stop"), 0);

    c.app.act(Action::Confirm);
    c.until("the question again", |a| a.overlay.is_some());
    c.app.act(Action::Move(Dir::Up));
    c.app.act(Action::Confirm);
    assert!(c.app.overlay.is_none());
    until("the restarted stream", || {
        c.now += 100;
        c.app.tick(c.now);
        host.count("/api/v1/session/start") == 1 && host.count("/api/v1/session/stream") == 3
    });
    assert_eq!(host.count("/api/v1/session/stop"), 1);
}

/// A resume the host refuses at the handshake counted as a stream until
/// then, with the client's window hidden: the question brings it back.
#[test]
fn test_a_resume_refused_at_the_handshake_asks_in_a_shown_window() {
    covers!("F-RMT-11", "F-CLT-06");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/state" => {
            let mut entry = session("stream-a");
            entry["stream"] = json!({"state": "grace", "device": "tablet", "since": 1,
                                     "mode": null, "codec": "hevc"});
            let own = sandbox("stream-a", true, json!([]));
            ok(state(vec![entry], vec![own]))
        }
        _ => plain(true)(r),
    });
    let detail = "stage RTSP handshake failed (500)";
    let home = Home::new(&format!(
        "echo '{{\"event\":\"ended\",\"reason\":\"error\",\"detail\":\"{detail}\"}}'\nexit 2\n"
    ));
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 2
    });
    c.app.act(Action::Confirm);
    c.until("the question", |a| a.overlay.is_some());
    assert!(!c.app.streaming());
    let (mut c, text) = drawn(c);
    assert!(text.contains("A restart ends an open game."), "{text}");
    c.app.act(Action::Back);
    c.until("the line", |a| {
        let local = a.host().local.get(&sid("stream-a"));
        local.is_some_and(|l| l.status == Some(Status::ResumeRefused))
    });
    assert_eq!(host.count("/api/v1/session/stop"), 0);
}

/// A firewall that keeps the stream out is named with the way to open it;
/// the system's error number alone tells a player nothing.
#[test]
fn test_a_firewall_that_keeps_the_stream_out_is_named() {
    covers!("F-CLT-06");
    let line = |error: &str| {
        let detail = format!("stage RTSP handshake failed ({error})");
        status_text(
            "en",
            &sid("stream-a"),
            &Status::PlayFailed { exit: 2, detail },
        )
        .0
    };
    for error in ["113", "110"] {
        let text = line(error);
        assert!(text.contains("firewall"), "{error}: {text}");
        assert!(text.contains(&format!("({error})")), "{error}: {text}");
    }
    // Nobody listens there, or the host refused: no firewall.
    for error in ["111", "500"] {
        assert!(!line(error).contains("firewall"), "{error}");
    }
}

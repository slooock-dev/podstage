//! The connect flow as the screens run it: cancel, retry, leaving.

mod support;

use podstage_remote::flow::Status;
use podstage_remote::screens::{Do, Page, Row, status_text};
use podstage_sdlui::Action;
use podstage_testkit::covers;
use serde_json::json;
use support::client::*;
use support::*;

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
        a.rows(&sid("stream-a")).len() > 3
    });
    c.app.act(Action::Confirm);
    c.until("the failure", |a| {
        a.local.get(&sid("stream-a")).is_some_and(|l| l.failed)
    });
    c.app.act(Action::Confirm);
    c.until("the finish after the disconnect", |a| {
        a.local.get(&sid("stream-a")).is_some_and(|l| l.returned)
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
        a.rows(&sid("stream-a")).len() > 3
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
            a.rows(&sid("stream-a")).len() > 3
        });
        c.app.act(Action::Confirm);
        c.until("the refusal", |a| {
            a.local.get(&sid("stream-a")).is_some_and(|l| l.failed)
        });
        let busy = format!("stream-a is in use by {holder}.");
        assert!(c.text().contains(&busy), "{}", c.text());
        assert_eq!(host.count(FINISH), 0, "{holder}");
    }
}

#[test]
fn test_quit_ends_a_watched_login_stream_without_waiting_for_the_host() {
    covers!("R-CLT-05", "F-RMT-06");
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listed = AtomicUsize::new(0);
    let routes = login_plain(|| {
        refuse(
            409,
            "blocked",
            json!({"blockers": [{"code": "no_login", "detail": "", "answers": []}]}),
        )
    });
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/sandboxes" => {
            // Every look of the watcher hangs, as with a slow podman.
            if listed.fetch_add(1, Ordering::Relaxed) > 0 {
                std::thread::sleep(std::time::Duration::from_secs(12));
            }
            ok(sandboxes("bootstrapped"))
        }
        _ => routes(r),
    });
    let home = Home::new("echo $$ > \"$dir/pid\"\nexec sleep 60\n");
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 3
    });
    c.app.act(Action::Confirm);
    until("the watcher's look", || {
        host.count("/api/v1/sandboxes") == 2 && !home.read("pid").is_empty()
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
        a.rows(&sid("stream-a")).len() > 3
    });
    c.app.act(Action::Confirm);
    c.until("the refusal", |a| {
        a.local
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

//! `settings.quit`: what refuses it, the sessions it stops first, and the
//! jobs lock it holds from its checks until the process ends.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use podstage_core::locks;
use podstage_core::run::Outcome;
use podstage_proto::api::JobState;
use podstage_service::jobs::Spec;
use podstage_service::routes::{Answer, Reply, Req};
use podstage_service::{ServeOpts, Shared};
use podstage_testkit::{World, covers, wait};
use serde_json::json;

use crate::common::jobs::{held, session, sid, wait_done};
use crate::common::local_session::wait_for;
use crate::common::manage::{CONFIG, job_of, programs, running, sample, serve, serve_with};
use crate::common::{Request, local, opts, unix};

const QUIT: &str = "/api/v1/service/quit";

#[test]
fn test_quit_stops_the_service() {
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let mut stopped = svc.shared().stop_signal();
    sample(&local(&svc, &Request::post(QUIT, "{}")), "Empty");
    assert!(*stopped.borrow_and_update());
}

#[test]
fn test_quit_refuses_a_job_and_a_session() {
    let world = World::new();
    running(&world, "podstage-session-stream-a", Some("stream-a"));
    programs(&world);
    let svc = serve(&world);
    let (id, release) = held(svc.jobs(), session("stream-b"));
    for body in ["{}", r#"{"stop_sessions":true}"#] {
        local(&svc, &Request::post(QUIT, body)).refused(409, "busy");
    }
    drop(release);
    wait_done(svc.jobs(), &id);
    let answer = local(&svc, &Request::post(QUIT, "{}"));
    answer.refused(409, "session_running");
    assert_eq!(answer.json()["error"]["sandboxes"], json!(["stream-a"]));
    local(&svc, &Request::post(QUIT, r#"{"x":true}"#)).refused(400, "bad_json");
    assert!(!*svc.shared().stop_signal().borrow());
}

#[test]
fn test_quit_stops_the_sessions_first() {
    covers!("F-API-07");
    let world = World::new();
    running(&world, "podstage-session-stream-a", Some("stream-a"));
    programs(&world);
    let svc = serve(&world);
    sample(
        &local(&svc, &Request::post(QUIT, r#"{"stop_sessions":true}"#)),
        "Empty",
    );
    assert!(*svc.shared().stop_signal().borrow());
    assert_ne!(
        world
            .run()
            .podman()
            .state_of("podstage-session-stream-a")
            .as_deref(),
        Some("running")
    );
}

#[test]
fn test_quit_says_no_answer_when_the_sessions_cannot_be_listed() {
    for body in ["{}", r#"{"stop_sessions":true}"#] {
        let world = World::new();
        world.run().on("podman", ["ps"]).no_answer();
        programs(&world);
        let svc = serve(&world);
        local(&svc, &Request::post(QUIT, body)).refused(409, "no_answer");
        assert!(!*svc.shared().stop_signal().borrow(), "{body}");
    }
}

#[test]
fn test_quit_without_a_jobs_lock_looks_at_the_jobs_of_the_service() {
    // A jobs lock that cannot be opened: jobs then run unheld, so no hold
    // could keep one out. The look at the service's own jobs still tells,
    // and refusing would leave the service without a way to quit.
    covers!("R-SVC-02", "F-API-07");
    let world = World::new();
    programs(&world);
    std::fs::create_dir_all(world.paths().data_dir.join("runtime/jobs.lock")).unwrap();
    let svc = serve(&world);
    let (id, release) = held(svc.jobs(), session("stream-b"));
    local(&svc, &Request::post(QUIT, "{}")).refused(409, "busy");
    assert!(!*svc.shared().stop_signal().borrow());
    drop(release);
    wait_done(svc.jobs(), &id);
    let mut stopped = svc.shared().stop_signal();
    sample(&local(&svc, &Request::post(QUIT, "{}")), "Empty");
    assert!(*stopped.borrow_and_update());
}

/// Set by the work of [`start_marks`]: a job of it began.
static MARKED_RAN: AtomicBool = AtomicBool::new(false);

/// `play.start` on `stream-b`: a job whose work only says that it began.
fn start_marks(shared: &Shared, req: Req) -> Answer {
    let spec = Spec::for_route(&req.route, Some(sid("stream-b")))?;
    let id = shared.jobs.start(
        spec,
        || Ok(()),
        |_| {
            MARKED_RAN.store(true, Ordering::SeqCst);
            Ok(json!({}))
        },
    )?;
    Reply::started(id)
}

/// A world with the session of `stream-a` running whose `podman stop`
/// blocks until the test sends on the returned channel; the first
/// receiver says the stop began.
fn blocking_stop(world: &World) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    running(world, "podstage-session-stream-a", Some("stream-a"));
    let (entered_tx, entered) = mpsc::channel::<()>();
    let (release, release_rx) = mpsc::channel::<()>();
    let (entered_tx, release_rx) = (Mutex::new(entered_tx), Mutex::new(release_rx));
    world
        .run()
        .on("podman", ["stop", "-t"])
        .answer_with(move |_| {
            let _ = entered_tx.lock().unwrap().send(());
            let _ = release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10));
            Outcome::Ran {
                status: 0,
                out: String::new(),
                err: String::new(),
                truncated: false,
            }
        });
    programs(world);
    (entered, release)
}

/// A quit with `stop_sessions` whose stop blocks; a `play.start` during
/// the stop is refused `busy` and its work never begins. `no_lock` makes
/// the jobs lock a folder: no hold then keeps a job out, only the closed
/// board does.
fn start_during_the_quit_is_refused(no_lock: bool) {
    let world = World::new();
    if no_lock {
        std::fs::create_dir_all(world.paths().data_dir.join("runtime/jobs.lock")).unwrap();
    }
    let (entered, release) = blocking_stop(&world);
    let serve_opts = ServeOpts {
        stand_ins: vec![("play.start", start_marks as _)],
        ..opts()
    };
    let svc = serve_with(&world, CONFIG, None, serve_opts);
    let socket = svc.socket().to_owned();
    let quit = std::thread::spawn(move || {
        unix(&socket, &Request::post(QUIT, r#"{"stop_sessions":true}"#))
    });
    entered
        .recv_timeout(Duration::from_secs(10))
        .expect("the stop of the session runs");
    if !no_lock {
        assert!(locks::jobs_busy(&world.ctx()), "no hold during the stop");
    }
    local(
        &svc,
        &Request::post("/api/v1/session/start", r#"{"sandbox":"stream-b"}"#),
    )
    .refused(409, "busy");
    release.send(()).unwrap();
    sample(&quit.join().unwrap(), "Empty");
    assert!(*svc.shared().stop_signal().borrow());
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !MARKED_RAN.load(Ordering::SeqCst),
        "a job began during the quit"
    );
    assert!(svc.jobs().running().is_empty());
    if !no_lock {
        assert!(
            locks::jobs_busy(&world.ctx()),
            "the hold ends before the process"
        );
    }
}

#[test]
fn test_quit_keeps_jobs_out_until_the_stop() {
    covers!("R-SVC-02", "F-API-07");
    start_during_the_quit_is_refused(false);
}

#[test]
fn test_quit_without_a_jobs_lock_keeps_jobs_out_too() {
    // No hold keeps a job out without the jobs lock: a job begun during
    // the stop would run unheld and be cut when the process ends.
    covers!("R-SVC-02", "F-API-07");
    start_during_the_quit_is_refused(true);
}

/// Set once the checks of [`start_checks_slowly`] run; they end when
/// [`CHECKS_RELEASE`] is set.
static CHECKS_ENTERED: AtomicBool = AtomicBool::new(false);
static CHECKS_RELEASE: AtomicBool = AtomicBool::new(false);

/// `play.start` on `stream-b`: a job whose checks wait for the test.
fn start_checks_slowly(shared: &Shared, req: Req) -> Answer {
    let spec = Spec::for_route(&req.route, Some(sid("stream-b")))?;
    let id = shared.jobs.start(
        spec,
        || {
            CHECKS_ENTERED.store(true, Ordering::SeqCst);
            // Bounded only against a test that failed before its release.
            let end = wait::deadline();
            while !CHECKS_RELEASE.load(Ordering::SeqCst) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        },
        |_| Ok(json!({})),
    )?;
    Reply::started(id)
}

#[test]
fn test_quit_refuses_a_job_whose_checks_run() {
    covers!("R-SVC-02", "F-API-07");
    let world = World::new();
    programs(&world);
    let serve_opts = ServeOpts {
        stand_ins: vec![("play.start", start_checks_slowly as _)],
        ..opts()
    };
    let svc = serve_with(&world, CONFIG, None, serve_opts);
    let socket = svc.socket().to_owned();
    let start = std::thread::spawn(move || {
        unix(
            &socket,
            &Request::post("/api/v1/session/start", r#"{"sandbox":"stream-b"}"#),
        )
    });
    wait_for("the start's checks", || {
        CHECKS_ENTERED.load(Ordering::SeqCst)
    });
    assert!(
        svc.jobs().running().is_empty(),
        "listed before its checks passed"
    );
    let answer = local(&svc, &Request::post(QUIT, "{}"));
    answer.refused(409, "busy");
    assert!(
        answer.json()["error"]["job"].is_string(),
        "{}",
        answer.json()
    );
    assert!(
        !locks::jobs_busy(&world.ctx()),
        "the refused quit kept its hold"
    );
    CHECKS_RELEASE.store(true, Ordering::SeqCst);
    let job = job_of(&start.join().unwrap());
    wait_done(svc.jobs(), &job);
    assert!(!*svc.shared().stop_signal().borrow());
}

#[test]
fn test_a_quit_that_panics_leaves_jobs_open() {
    // The listing panics inside the quit: the answer is internal, the
    // service lives on, and a job starts afterwards.
    covers!("R-SVC-02");
    let world = World::new();
    world
        .run()
        .on("podman", ["ps"])
        .answer_with(|_| panic!("the listing breaks"));
    programs(&world);
    let svc = serve(&world);
    local(&svc, &Request::post(QUIT, "{}")).refused(500, "internal");
    assert!(!*svc.shared().stop_signal().borrow());
    let (id, release) = held(svc.jobs(), session("stream-b"));
    drop(release);
    assert_eq!(wait_done(svc.jobs(), &id).state, JobState::Done);
}

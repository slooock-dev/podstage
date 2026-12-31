//! The job runner: lanes, the start's checks, the end of a job, what is
//! kept and the spec a route gives its job.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::jobs::{held, route, session, sid, spec, wait_done};
use podstage_core::error::Error;
use podstage_core::locks;
use podstage_core::run::{Caller, Progress as _};
use podstage_proto::api::{self, JobKind, JobState, ROUTES};
use podstage_proto::{Blocker, Code};
use podstage_service::jobs::{Jobs, Lane, Spec};
use podstage_testkit::{World, covers, wait};
use serde_json::json;

/// The reader that sees a job unreduced.
const LOCAL: Option<&Caller> = Some(&Caller::Local);

#[test]
fn test_one_job_per_lane_and_two_session_lanes_in_parallel() {
    covers!("T-API-16");
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    let (a, release_a) = held(&jobs, session("stream-a"));
    let (b, release_b) = held(&jobs, session("stream-b"));
    assert_ne!(a, b);
    let e = jobs
        .start(session("stream-a"), || Ok(()), |_| Ok(json!({})))
        .unwrap_err();
    assert_eq!(e.code, Code::Busy);
    assert_eq!(e.extra["job"], json!(a));
    let api: podstage_proto::ApiError = e.into();
    assert_eq!(api.extra.job.as_deref(), Some(a.as_str()));
    // The other lanes are free.
    let (m, release_m) = held(&jobs, spec("sandboxes.delete", Some("stream-c")));
    let (c, release_c) = held(&jobs, spec("setup.doctor_run", None));
    let e = jobs
        .start(
            spec("setup.image_build", None),
            || Ok(()),
            |_| Ok(json!({})),
        )
        .unwrap_err();
    assert_eq!(e.extra["job"], json!(m));
    let running = jobs.running();
    assert_eq!(running.len(), 4);
    let lanes: Vec<&str> = running.iter().map(|j| j.lane.as_str()).collect();
    for lane in [
        "session:stream-a",
        "session:stream-b",
        "maintenance",
        "checks",
    ] {
        assert!(lanes.contains(&lane), "{lanes:?}");
    }
    for tx in [release_a, release_b, release_m, release_c] {
        tx.send(()).unwrap();
    }
    for id in [&a, &b, &m, &c] {
        assert_eq!(wait_done(&jobs, id).state, JobState::Done);
    }
    // A finished job frees its lane.
    let (again, release) = held(&jobs, session("stream-a"));
    assert_ne!(again, a);
    drop(release);
    wait_done(&jobs, &again);
}

#[test]
fn test_session_lane_refusal_comes_before_any_gate() {
    covers!("R-SRV-10");
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    let (a, release) = held(&jobs, session("stream-a"));
    let probed = AtomicUsize::new(0);
    let e = jobs
        .start(
            session("stream-a"),
            || {
                probed.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |_| Ok(json!({})),
        )
        .unwrap_err();
    assert_eq!(e.code, Code::Busy);
    assert_eq!(e.extra["job"], json!(a));
    assert_eq!(probed.load(Ordering::SeqCst), 0);
    // A gate that holds refuses without a job; the lane stays free.
    let blocked = Error::new(Code::Blocked, "a gate holds").blockers(vec![Blocker::new(
        Code::HostLock,
        "locked",
        vec![],
    )]);
    let e = jobs
        .start(session("stream-b"), || Err(blocked), |_| Ok(json!({})))
        .unwrap_err();
    assert_eq!(e.code, Code::Blocked);
    let (b, release_b) = held(&jobs, session("stream-b"));
    drop(release);
    drop(release_b);
    wait_done(&jobs, &a);
    wait_done(&jobs, &b);
}

/// A panic in the start's checks frees the lane. While the checks run,
/// the id a `busy` answer names is known to `get`, but not listed in
/// `State.jobs`; after the panic it is gone.
#[test]
fn test_a_panicking_check_frees_the_lane() {
    podstage_service::logger::Logger::install();
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    let mut named = None;
    let e = jobs
        .start(
            session("stream-a"),
            || {
                let busy = jobs
                    .start(session("stream-a"), || Ok(()), |_| Ok(json!({})))
                    .unwrap_err();
                assert_eq!(busy.code, Code::Busy);
                let id = busy.extra["job"].as_str().unwrap().to_owned();
                let job = jobs
                    .read(&id, LOCAL)
                    .unwrap()
                    .expect("the named id is known");
                assert_eq!(job.state, JobState::Running);
                assert!(jobs.running().is_empty());
                named = Some(id);
                panic!("a defect in a gate");
            },
            |_| Ok(json!({})),
        )
        .unwrap_err();
    assert_eq!(e.code, Code::Internal);
    let named = named.expect("the check ran");
    assert!(jobs.read(&named, LOCAL).unwrap().is_none());
    let (id, release) = held(&jobs, session("stream-a"));
    assert_ne!(id, named);
    drop(release);
    assert_eq!(wait_done(&jobs, &id).state, JobState::Done);
}

#[test]
fn test_a_panicking_job_ends_failed_and_frees_the_lane() {
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    let id = jobs
        .start(
            session("stream-a"),
            || Ok(()),
            |_| -> Result<serde_json::Value, Error> { panic!("a defect in a job") },
        )
        .unwrap();
    let job = wait_done(&jobs, &id);
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.code, Some(Code::Internal));
    assert!(jobs.running().is_empty());
    let (again, release) = held(&jobs, session("stream-a"));
    drop(release);
    assert_eq!(wait_done(&jobs, &again).state, JobState::Done);
}

/// Every route with a lane builds its job's spec from the table: kind
/// the route id, lane the route's, local only the route's caller. A
/// sandbox is given exactly where the route is about one: a session lane
/// or a `{sid}` in its path.
#[test]
fn test_a_job_spec_comes_from_its_route() {
    let mut seen = 0;
    for r in ROUTES.iter().filter(|r| r.lane.is_some()) {
        let about = r.lane == Some(api::Lane::Session) || r.path.contains("/{sid}");
        let sandbox = about.then(|| sid("stream-a"));
        let spec = Spec::for_route(r, sandbox.clone()).unwrap();
        assert_eq!(spec.kind().as_str(), r.id);
        let lane = match r.lane {
            Some(api::Lane::Session) => Lane::Session(sid("stream-a")),
            Some(api::Lane::Maintenance) => Lane::Maintenance,
            _ => Lane::Checks,
        };
        assert_eq!(spec.lane(), &lane, "{}", r.id);
        assert_eq!(
            spec.local_only(),
            r.caller == api::Caller::Local,
            "{}",
            r.id
        );
        // The other way round is a defect of the handler.
        let wrong = if about { None } else { Some(sid("stream-a")) };
        let e = Spec::for_route(r, wrong).unwrap_err();
        assert_eq!(e.code, Code::Internal, "{}", r.id);
        seen += 1;
    }
    assert_eq!(seen, JobKind::ALL.len());
    // A route without a lane starts no job.
    let e = Spec::for_route(route("play.state"), None).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    // A lane route whose id names no job kind.
    let mut odd = *route("setup.doctor_run");
    odd.id = "setup.doctor_again";
    assert_eq!(
        Spec::for_route(&odd, None).unwrap_err().code,
        Code::Internal
    );
}

#[test]
fn test_last_20_jobs_kept() {
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    let mut ids = Vec::new();
    for _ in 0..25 {
        let id = jobs
            .start(
                spec("setup.doctor_run", None),
                || Ok(()),
                |_| Ok(json!({"ok": true})),
            )
            .unwrap();
        let result = wait_done(&jobs, &id).result.map(serde_json::Value::Object);
        assert_eq!(result, Some(json!({"ok": true})));
        ids.push(id);
    }
    for id in &ids[..5] {
        assert!(jobs.read(id, LOCAL).unwrap().is_none(), "{id} is dropped");
    }
    for id in &ids[5..] {
        assert!(jobs.read(id, LOCAL).unwrap().is_some(), "{id} is kept");
    }
    assert!(jobs.running().is_empty());
}

#[test]
fn test_job_ids_never_repeat_across_a_restart() {
    let world = World::new();
    let first = Jobs::new(world.ctx());
    let a = first
        .start(spec("setup.doctor_run", None), || Ok(()), |_| Ok(json!({})))
        .unwrap();
    wait_done(&first, &a);
    drop(first);
    let second = Jobs::new(world.ctx());
    let b = second
        .start(spec("setup.doctor_run", None), || Ok(()), |_| Ok(json!({})))
        .unwrap();
    wait_done(&second, &b);
    assert_ne!(a, b);
    assert!(second.read(&a, LOCAL).unwrap().is_none());
    // An id is a valid path capture.
    for id in [&a, &b] {
        assert!(
            id.len() <= 64
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
            "{id}"
        );
    }
}

#[test]
fn test_failed_job_carries_the_action_code() {
    covers!("T-API-18");
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    let id = jobs
        .start(
            session("stream-a"),
            || Ok(()),
            |_| -> Result<serde_json::Value, Error> {
                Err(Error::new(Code::ConfigInvalid, "podstage.toml: bad key")
                    .with("path", "/somewhere"))
            },
        )
        .unwrap();
    let job = wait_done(&jobs, &id);
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.code, Some(Code::ConfigInvalid));
    assert_eq!(job.error.as_deref(), Some("podstage.toml: bad key"));
    assert_eq!(job.result, None);
    assert!(job.finished.is_some());
    // Extras of the code travel in `extra`; others stay behind.
    let id = jobs
        .start(
            session("stream-a"),
            || Ok(()),
            |_| -> Result<serde_json::Value, Error> {
                Err(Error::new(Code::Busy, "lane")
                    .with("job", "x-1")
                    .with("lock", "global"))
            },
        )
        .unwrap();
    let job = wait_done(&jobs, &id);
    assert_eq!(job.code, Some(Code::Busy));
    assert_eq!(job.extra.job.as_deref(), Some("x-1"));
    // A blocked start keeps its blockers.
    let id = jobs
        .start(
            session("stream-a"),
            || Ok(()),
            |_| -> Result<serde_json::Value, Error> {
                Err(
                    Error::new(Code::Blocked, "gates").blockers(vec![Blocker::new(
                        Code::HostLock,
                        "locked",
                        vec![],
                    )]),
                )
            },
        )
        .unwrap();
    let job = wait_done(&jobs, &id);
    assert_eq!(job.state, JobState::Blocked);
    assert_eq!(job.blockers.len(), 1);
    assert_eq!(job.blockers[0].code, Code::HostLock);
}

#[test]
fn test_job_progress_and_log_lines() {
    podstage_service::logger::Logger::install();
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    let id = jobs
        .start(
            session("stream-a"),
            || Ok(()),
            |job| {
                job.step("pulling");
                log::warn!("a line of this job's thread");
                for i in 0..600 {
                    job.step(&format!("line {i}"));
                }
                Ok(json!({}))
            },
        )
        .unwrap();
    let job = wait_done(&jobs, &id);
    assert_eq!(job.log.len(), 500);
    assert_eq!(job.log.last().map(String::as_str), Some("line 599"));
    assert_eq!(job.progress.unwrap().text, "line 599");
    let id = jobs
        .start(
            session("stream-a"),
            || Ok(()),
            |_| {
                log::warn!("a line of this job's thread");
                Ok(json!({}))
            },
        )
        .unwrap();
    let job = wait_done(&jobs, &id);
    assert!(
        job.log
            .iter()
            .any(|l| l.contains("a line of this job's thread")),
        "{:?}",
        job.log
    );
}

/// The jobs lock itself (F-LCK-02) is the core's; this pins that a
/// running job holds it and lets go at its end.
#[test]
fn test_a_running_job_holds_the_jobs_lock() {
    let world = World::new();
    let ctx = world.ctx();
    let jobs = Jobs::new(ctx.clone());
    assert!(!locks::jobs_busy(&ctx));
    let (id, release) = held(&jobs, session("stream-a"));
    wait::until("the job takes the lock", || locks::jobs_busy(&ctx));
    drop(release);
    wait_done(&jobs, &id);
    assert!(!locks::jobs_busy(&ctx));
}

/// A start answers once its job's thread holds the jobs lock: a probe of
/// another process right after the answer (a restart, an uninstall) sees
/// the job, and so does a second start. No wait in between: answered
/// earlier, the probe would read no job in most rounds.
#[test]
fn test_a_start_answers_once_its_job_holds_the_jobs_lock() {
    covers!("F-LCK-02", "R-SVC-02");
    let world = World::new();
    let ctx = world.ctx();
    let jobs = Jobs::new(ctx.clone());
    for round in 0..200 {
        let (id, release) = held(&jobs, session("stream-a"));
        assert!(
            locks::jobs_busy(&ctx),
            "round {round}: no lock at the answer"
        );
        assert_eq!(jobs.holder().as_deref(), Some(id.as_str()));
        let second = jobs
            .start(session("stream-a"), || Ok(()), |_| Ok(json!({})))
            .unwrap_err();
        assert_eq!(second.code, Code::Busy, "round {round}");
        drop(release);
        wait_done(&jobs, &id);
    }
}

#[test]
fn test_a_job_running_at_stop_is_named() {
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    assert!(jobs.abandoned().is_empty());
    let (id, release) = held(&jobs, session("stream-a"));
    assert_eq!(
        jobs.abandoned(),
        [format!(
            "job {id} (play.start, lane session:stream-a) abandoned at stop"
        )]
    );
    drop(release);
    wait_done(&jobs, &id);
    assert!(jobs.abandoned().is_empty());
}

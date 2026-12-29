//! Jobs and the state over the API: `jobs.get`, who reads a job's result,
//! and the cached state.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::jobs::{held, session, spec, wait_done};
use common::{Request, local, send, start, token};
use podstage_core::error::Error;
use podstage_core::podman::image;
use podstage_core::run::{Caller, Progress as _};
use podstage_proto::api::{ROUTES, State};
use podstage_proto::contract::{Contract, check_sample};
use podstage_proto::{Blocker, Code};
use podstage_service::jobs::Jobs;
use podstage_service::snapshot::{self, Builder, Snapshot};
use podstage_testkit::{World, covers, wait};
use serde_json::json;

fn counting() -> (Builder, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let inner = snapshot::default_builder();
    let builder: Builder = Arc::new(move |ctx, jobs, image| {
        seen.fetch_add(1, Ordering::SeqCst);
        inner(ctx, jobs, image)
    });
    (builder, calls)
}

#[test]
fn test_state_is_cached_for_one_second() {
    covers!("T-API-14", "F-API-03");
    let world = World::new();
    world.run().podman();
    let ctx = world.ctx();
    let jobs = Jobs::new(ctx.clone());
    let (builder, calls) = counting();
    let snap = Snapshot::new(builder, Arc::new(image::Cache::new(image::FACTS_AGE)));
    let first: Arc<State> = snap.for_reader(&ctx, &jobs, Some(&Caller::Local)).unwrap();
    let second = snap.for_reader(&ctx, &jobs, Some(&Caller::Local)).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    world.advance(Duration::from_millis(999));
    snap.for_reader(&ctx, &jobs, Some(&Caller::Local)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    world.advance(Duration::from_millis(1));
    snap.for_reader(&ctx, &jobs, Some(&Caller::Local)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // A config write is seen at once.
    world.config("schema = 1\n\n[host]\nmax_sessions = 2\n");
    let state = snap.for_reader(&ctx, &jobs, Some(&Caller::Local)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(state.limits.max_sessions, 2);
    // So is a job that starts.
    let (id, release) = held(&jobs, session("stream-a"));
    let state = snap.for_reader(&ctx, &jobs, Some(&Caller::Local)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(state.jobs.len(), 1);
    assert_eq!(state.jobs[0].id, id);
    drop(release);
    wait_done(&jobs, &id);
    // Many viewers at once share one build.
    world.advance(Duration::from_secs(1));
    let before = calls.load(Ordering::SeqCst);
    let shared = Arc::new(snap);
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (snap, ctx, jobs) = (shared.clone(), ctx.clone(), jobs.clone());
            std::thread::spawn(move || {
                snap.for_reader(&ctx, &jobs, Some(&Caller::Local))
                    .map(|_| ())
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap().unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), before + 1);
}

#[test]
fn test_jobs_are_read_over_the_api() {
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    let (id, release) = held(svc.jobs(), session("stream-a"));
    let contract = Contract::load(include_str!("../../../contracts/client-v2.json")).unwrap();
    let answer = send(
        &svc,
        &Request::get(&format!("/api/v1/jobs/{id}")).bearer(&token),
    );
    assert_eq!(answer.status, 200, "{answer:?}");
    let job = answer.json();
    check_sample(&contract, "Job", &job).unwrap();
    assert_eq!(job["state"], "running");
    assert_eq!(job["lane"], "session:stream-a");
    assert_eq!(job["kind"], "play.start");
    let state = local(&svc, &Request::get("/api/v1/state")).json();
    check_sample(&contract, "State", &state).unwrap();
    assert_eq!(state["jobs"][0]["id"], json!(id));
    drop(release);
    wait_done(svc.jobs(), &id);
    let job = local(&svc, &Request::get(&format!("/api/v1/jobs/{id}"))).json();
    check_sample(&contract, "Job", &job).unwrap();
    assert_eq!(job["state"], "done");
    assert_eq!(
        local(&svc, &Request::get("/api/v1/state")).json()["jobs"],
        json!([])
    );
    local(&svc, &Request::get("/api/v1/jobs/0000-1")).refused(404, "not_found");
    assert!(ROUTES.iter().any(|r| r.id == "jobs.get"));
    svc.stop().unwrap();
}

/// A job of a local-only route shows a device its id, kind, state and
/// code only; the socket caller reads all of it. A device route's job
/// shows a device everything.
#[test]
fn test_a_local_job_shows_a_device_no_more_than_its_state() {
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    let contract = Contract::load(include_str!("../../../contracts/client-v2.json")).unwrap();
    let local_done = svc
        .jobs()
        .start(
            spec("sandboxes.host_login_prepare", Some("stream-a")),
            || Ok(()),
            |_| Ok(json!({"kept": "for the socket"})),
        )
        .unwrap();
    wait_done(svc.jobs(), &local_done);
    // One failed with the extras of busy, one blocked with blockers; each
    // has a progress text and a log line.
    let mut failed = Vec::new();
    for error in [
        Error::new(Code::Busy, "Steam of stream-a still runs").with("job", "x-1"),
        Error::new(Code::Blocked, "a gate holds").blockers(vec![Blocker::new(
            Code::HostLock,
            "locked",
            vec![],
        )]),
    ] {
        let id = svc
            .jobs()
            .start(
                spec("sandboxes.host_login_finish", Some("stream-a")),
                || Ok(()),
                move |job| -> Result<serde_json::Value, Error> {
                    job.step("waiting for Steam");
                    Err(error)
                },
            )
            .unwrap();
        wait_done(svc.jobs(), &id);
        failed.push(id);
    }
    let device_job = svc
        .jobs()
        .start(
            session("stream-b"),
            || Ok(()),
            |_| Ok(json!({"seen": true})),
        )
        .unwrap();
    wait_done(svc.jobs(), &device_job);
    let read = |id: &str| Request::get(&format!("/api/v1/jobs/{id}"));
    let job = send(&svc, &read(&local_done).bearer(&token)).json();
    check_sample(&contract, "Job", &job).unwrap();
    assert_eq!(job["state"], "done");
    assert_eq!(job["result"], json!(null));
    let job = local(&svc, &read(&local_done)).json();
    assert_eq!(job["result"], json!({"kept": "for the socket"}));
    // Failed and blocked: the code, nothing of what it says.
    for (id, state, code) in [
        (&failed[0], "failed", "busy"),
        (&failed[1], "blocked", "blocked"),
    ] {
        let job = send(&svc, &read(id).bearer(&token)).json();
        check_sample(&contract, "Job", &job).unwrap();
        assert_eq!(job["id"], json!(id));
        assert_eq!(job["kind"], "sandboxes.host_login_finish");
        assert_eq!(job["state"], state);
        assert_eq!(job["code"], code);
        for (field, none) in [
            ("result", json!(null)),
            ("error", json!(null)),
            ("progress", json!(null)),
            ("extra", json!({})),
            ("blockers", json!([])),
            ("log", json!([])),
        ] {
            assert_eq!(job[field], none, "{field}: {job}");
        }
    }
    let job = local(&svc, &read(&failed[0])).json();
    assert_eq!(job["error"], "Steam of stream-a still runs");
    assert_eq!(job["extra"]["job"], "x-1");
    assert_eq!(job["progress"]["text"], "waiting for Steam");
    assert_eq!(job["log"], json!(["waiting for Steam"]));
    let job = local(&svc, &read(&failed[1])).json();
    assert_eq!(job["blockers"][0]["code"], "host_lock");
    let job = send(&svc, &read(&device_job).bearer(&token)).json();
    assert_eq!(job["result"], json!({"seen": true}));
    svc.stop().unwrap();
}

/// `State.jobs` follows the rule of `jobs.get`: a running job of a
/// local-only route shows a device no progress; the socket caller sees
/// it. A device route's job shows a device its progress.
#[test]
fn test_the_state_shows_a_device_no_progress_of_a_local_job() {
    let world = World::new();
    let svc = start(&world);
    let token = token(&world);
    let contract = Contract::load(include_str!("../../../contracts/client-v2.json")).unwrap();
    let mut releases = Vec::new();
    let mut ids = Vec::new();
    for spec in [
        spec("sandboxes.host_login_prepare", Some("stream-a")),
        session("stream-b"),
    ] {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let id = svc
            .jobs()
            .start(
                spec,
                || Ok(()),
                move |job| {
                    job.step("waiting for Steam");
                    let _ = rx.recv();
                    Ok(json!({}))
                },
            )
            .unwrap();
        wait::until("the job's progress", || {
            svc.jobs()
                .read(&id, Some(&Caller::Local))
                .unwrap()
                .progress
                .is_some()
        });
        releases.push(tx);
        ids.push(id);
    }
    let progress = |state: &serde_json::Value, id: &str| {
        state["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["id"] == id)
            .unwrap_or_else(|| panic!("{id} not in {state}"))["progress"]
            .clone()
    };
    let device = send(&svc, &Request::get("/api/v1/state").bearer(&token)).json();
    check_sample(&contract, "State", &device).unwrap();
    assert_eq!(progress(&device, &ids[0]), json!(null));
    assert_eq!(progress(&device, &ids[1])["text"], "waiting for Steam");
    let socket = local(&svc, &Request::get("/api/v1/state")).json();
    assert_eq!(progress(&socket, &ids[0])["text"], "waiting for Steam");
    assert_eq!(progress(&socket, &ids[1])["text"], "waiting for Steam");
    drop(releases);
    for id in &ids {
        wait_done(svc.jobs(), id);
    }
    svc.stop().unwrap();
}

//! The service's side of a restart for a newer build: it records the build
//! it serves at its start (the record itself is the core's, `served`), and
//! a stop ends it while a job waits for a jobs lock held from outside.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::locks;
use podstage_core::run::Caller;
use podstage_core::served::{self, Served};
use podstage_proto::api::JobState;
use podstage_service::ServeOpts;
use podstage_testkit::{World, covers};
use serde_json::json;

use crate::common;
use crate::common::jobs::session;
use crate::common::start_with;

const CGROUP_IN: &str =
    "0::/user.slice/user-1000.slice/user@1000.service/app.slice/podstage.service\n";

fn launcher(world: &World) -> PathBuf {
    let launcher = world.root().join("bin/podstage");
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    fs::write(&launcher, "build one").unwrap();
    launcher
}

#[test]
fn test_serve_records_its_build_at_the_start() {
    covers!("F-SVC-03");
    // Only a process of the unit's cgroup records: the fake proc tree
    // puts this process in it, a real one would not.
    let world = World::new();
    world.config("schema = 1\n");
    let launcher = launcher(&world);
    let proc = world.root().join("proc");
    let pid = std::process::id();
    let dir = proc.join(pid.to_string());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("cgroup"), CGROUP_IN).unwrap();
    let svc = start_with(
        &world,
        ServeOpts {
            launcher: Some(launcher.clone()),
            proc_root: Some(proc.clone()),
            ..common::opts()
        },
    );
    let record: Served =
        serde_json::from_slice(&fs::read(served::path(&world.paths())).unwrap()).unwrap();
    assert_eq!(record.pid, Some(pid));
    assert_eq!(record.identity, served::identity(&launcher));
    drop(svc);

    // A process outside the cgroup writes nothing.
    let other = World::new();
    other.config("schema = 1\n");
    let svc = start_with(
        &other,
        ServeOpts {
            launcher: Some(launcher),
            proc_root: Some(proc.join("none")),
            ..common::opts()
        },
    );
    assert!(!served::path(&other.paths()).exists());
    drop(svc);
}

/// The restart and the uninstall's stop hold the jobs lock from another
/// process while they stop the service; a job started meanwhile waits for
/// it. `Running::stop` is what `run` does on SIGTERM: it ends within its
/// stop grace with that job still waiting, and the job never begins (the
/// process exits with its thread).
#[test]
fn test_the_service_stops_while_a_job_waits_for_the_jobs_lock() {
    covers!("R-SVC-02", "R-SRV-08");
    let world = World::new();
    world.config("schema = 1\n");
    let svc = start_with(&world, common::opts());
    let ctx = world.ctx();
    let hold = locks::jobs_hold(&ctx).unwrap().expect("no job runs");
    let began = Arc::new(AtomicBool::new(false));
    let id = {
        let began = began.clone();
        svc.shared()
            .jobs
            .start(
                session("stream-a"),
                || Ok(()),
                move |_| {
                    began.store(true, Ordering::SeqCst);
                    Ok(json!({}))
                },
            )
            .unwrap()
    };
    // Time for the job's thread to reach the lock and wait there.
    thread::sleep(Duration::from_millis(200));
    let job = svc
        .shared()
        .jobs
        .read(&id, Some(&Caller::Local))
        .unwrap()
        .unwrap();
    assert_eq!(job.state, JobState::Running);
    assert!(!began.load(Ordering::SeqCst), "the job ran under the hold");
    let started = Instant::now();
    svc.stop().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the stop took {:?}",
        started.elapsed()
    );
    assert!(!began.load(Ordering::SeqCst), "the job ran under the hold");
    drop(hold);
}

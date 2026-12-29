//! Job helpers shared by the job tests.

use std::sync::mpsc;

use podstage_core::run::Caller;
use podstage_proto::Sid;
use podstage_proto::api::{Job, JobState, ROUTES, Route};
use podstage_service::jobs::{Jobs, Spec};
use podstage_testkit::wait;
use serde_json::json;

pub fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

pub fn route(id: &str) -> &'static Route {
    ROUTES
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("no route {id}"))
}

/// The spec of route `id` for `sandbox`.
pub fn spec(id: &str, sandbox: Option<&str>) -> Spec {
    Spec::for_route(route(id), sandbox.map(sid)).unwrap()
}

/// `play.start` on `name`: a device route in the session lane.
pub fn session(name: &str) -> Spec {
    spec("play.start", Some(name))
}

/// A job that runs until `release` is dropped or sent to.
pub fn held(jobs: &Jobs, spec: Spec) -> (String, mpsc::Sender<()>) {
    let (tx, rx) = mpsc::channel::<()>();
    let id = jobs
        .start(
            spec,
            || Ok(()),
            move |_| {
                let _ = rx.recv();
                Ok(json!({}))
            },
        )
        .unwrap();
    (id, tx)
}

/// The job `id` once it ended.
pub fn wait_done(jobs: &Jobs, id: &str) -> Job {
    wait::until_some(&format!("the end of job {id}"), || {
        let job = jobs
            .read(id, Some(&Caller::Local))
            .expect("the job is kept");
        (job.state != JobState::Running).then_some(job)
    })
}

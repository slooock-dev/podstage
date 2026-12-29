//! What the service log holds of an `internal` end: the detail a caller
//! does not get. This binary installs its own logger to read the lines.

mod common;

use common::jobs::{session, wait_done};
use common::{Request, local, opts, start_with};
use podstage_core::error::Error;
use podstage_proto::Code;
use podstage_service::ServeOpts;
use podstage_service::routes::{Answer as Reply, Refusal, Req};
use podstage_service::{Shared, jobs::Jobs};
use podstage_testkit::{World, logs};

fn logged(needle: &str) -> Vec<String> {
    logs::lines()
        .iter()
        .filter(|l| l.contains(needle))
        .filter_map(|l| l.split_once(": ").map(|(_, text)| text.to_owned()))
        .collect()
}

/// A job that ends `internal` carries an empty error text for every
/// caller, the local one too; the log holds the detail with the job's id
/// and kind.
#[test]
fn test_an_internal_job_end_logs_its_detail_and_shows_none() {
    logs::capture();
    let world = World::new();
    let jobs = Jobs::new(world.ctx());
    let id = jobs
        .start(
            session("stream-a"),
            || Ok(()),
            |_| -> Result<serde_json::Value, Error> {
                Err(Error::new(Code::Internal, "/srv/podstage/a: denied"))
            },
        )
        .unwrap();
    let job = wait_done(&jobs, &id);
    assert_eq!(job.code, Some(Code::Internal));
    assert_eq!(job.error.as_deref(), Some(""));
    let read = jobs
        .read(&id, Some(&podstage_core::run::Caller::Local))
        .unwrap();
    assert_eq!(read.error.as_deref(), Some(""));
    assert!(!job.log.iter().any(|l| l.contains("/srv/podstage/a")));
    assert_eq!(
        logged("/srv/podstage/a: denied"),
        [format!(
            "job {id} (play.start) failed inside the service: /srv/podstage/a: denied"
        )]
    );
}

fn internal(_: &Shared, _: Req) -> Reply {
    Err(Refusal::new(Code::Internal, "/srv/podstage/b: denied"))
}

/// The log line of an `internal` refusal names the route id, never the
/// request path, which can carry an invite code.
#[test]
fn test_an_internal_refusal_logs_the_route_not_the_path() {
    logs::capture();
    let world = World::new();
    let svc = start_with(
        &world,
        ServeOpts {
            stand_ins: vec![("jobs.get", internal as _)],
            ..opts()
        },
    );
    let answer = local(&svc, &Request::get("/api/v1/jobs/code-4711"));
    answer.refused(500, "internal");
    assert_eq!(answer.json()["error"]["detail"], "");
    let lines = logged("/srv/podstage/b");
    assert_eq!(
        lines,
        ["internal on route jobs.get: /srv/podstage/b: denied"]
    );
    assert!(logged("code-4711").is_empty());
    svc.stop().unwrap();
}

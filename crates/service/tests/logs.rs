//! What the service log holds of an `internal` end: the detail a caller
//! does not get, read through the testkit's logger.

use podstage_core::auth::devices;
use podstage_core::error::Error;
use podstage_core::ops::play::reader::SEE_HOST;
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::DeviceRight;
use podstage_service::ServeOpts;
use podstage_service::routes::{Answer as Reply, Refusal, Req};
use podstage_service::{Shared, jobs::Jobs};
use podstage_testkit::{World, covers, logs};
use serde_json::json;

use crate::common::jobs::{session, wait_done};
use crate::common::{Request, local, opts, post, send, signed_in, start, start_with};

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
        .unwrap()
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

/// What a device that only plays does not read stands in the log, whole:
/// its answer says so.
#[test]
fn test_the_log_keeps_what_a_device_that_plays_does_not_read() {
    covers!("F-DEV-16");
    logs::capture();
    let world = World::new();
    world.config("schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 50000\n");
    let svc = start(&world);
    let tablet = signed_in(&world, "tablet", DeviceRight::Play);
    let me = Caller::Device(devices::verify(&world.ctx(), &tablet).unwrap().unwrap().id);
    let config = world.paths().config_file();
    let path = config.to_str().unwrap();
    let check = post("/api/v1/session/check", json!({"sandbox": "stream-a"})).bearer(&tablet);

    std::fs::write(&config, "schema = ").unwrap();
    let answer = send(&svc, &check);
    assert_eq!(answer.code(), "config_invalid", "{answer:?}");
    assert_eq!(answer.json()["error"]["detail"], SEE_HOST);
    let lines = logged(path);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let start = "config_invalid on route play.check, cut for a device that only plays: ";
    assert!(lines[0].starts_with(start), "{lines:?}");

    std::fs::remove_file(&config).unwrap();
    std::fs::create_dir(&config).unwrap();
    let answer = send(&svc, &check);
    answer.refused(500, "internal");
    assert_eq!(answer.json()["error"]["detail"], "");
    let lines = logged(path);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let start = format!("internal on route play.check: cannot read {path}: ");
    assert!(lines[1].starts_with(&start), "{lines:?}");
    assert!(logged(SEE_HOST).is_empty());
    svc.stop().unwrap();

    // A job of it that fails later.
    let secret = "/srv/podstage/c: gone";
    let jobs = Jobs::new(world.ctx());
    let work = |_: &podstage_service::jobs::JobCtx| -> Result<serde_json::Value, Error> {
        Err(Error::new(Code::SessionDied, "/srv/podstage/c: gone"))
    };
    let id = jobs
        .start(session("stream-a").by(&me), || Ok(()), work)
        .unwrap();
    assert_eq!(wait_done(&jobs, &id).code, Some(Code::SessionDied));
    assert_eq!(
        logged(secret),
        [format!(
            "job {id} (play.start) failed, session_died: {secret}"
        )]
    );
}

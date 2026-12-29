//! The answers of the Sandboxes page: sizes jobs.

use std::path::Path;

use podstage_proto::contract::check_sample;
use podstage_testkit::World;
use podstage_testkit::fixture_service::Running;
use serde_json::Value;

use super::{contract, json, request, request_with};

fn poll_job(socket: &Path, job: &str) -> Value {
    let (status, _, body) = request(socket, "GET", &format!("/api/v1/jobs/{job}"));
    assert_eq!(status, 200);
    json(&body)
}

fn start_sizes(socket: &Path, sid: &str) -> String {
    let (status, _, body) = request(socket, "POST", &format!("/api/v1/sandboxes/{sid}/sizes"));
    assert_eq!(status, 202, "{sid}");
    let c = contract();
    check_sample(&c, "JobStarted", &json(&body)).unwrap();
    json(&body)["job"].as_str().unwrap().to_owned()
}

#[test]
fn test_sizes_arrive_through_a_job() {
    let world = World::new();
    let c = contract();
    let socket = world.root().join("sizes.sock");
    let _service = Running::start(&socket, "three-sandboxes-one-running").unwrap();
    let sizes = |sid: &str| request(&socket, "GET", &format!("/api/v1/sandboxes/{sid}/sizes"));

    // Before a measurement, and for a sandbox the scenario does not hold.
    for sid in ["stream-a", "stream-z"] {
        let (status, _, body) = sizes(sid);
        assert_eq!(status, 404, "{sid}");
        assert_eq!(json(&body)["error"]["code"], "not_found");
    }
    let (status, _, body) = request(&socket, "POST", "/api/v1/sandboxes/stream-z/sizes");
    assert_eq!(status, 404);
    check_sample(&c, "ErrorBody", &json(&body)).unwrap();
    assert_eq!(json(&body)["error"]["code"], "not_found");
    // The request is an Empty.
    let (status, _, body) = request_with(
        &socket,
        "POST",
        "/api/v1/sandboxes/stream-a/sizes",
        r#"{"x":1}"#,
    );
    assert_eq!(status, 400);
    assert_eq!(json(&body)["error"]["code"], "bad_json");

    let start_job = {
        request(&socket, "POST", "/api/v1/session/start");
        let (_, _, body) = request(&socket, "POST", "/api/v1/session/start");
        json(&body)["job"].as_str().unwrap().to_owned()
    };
    // One job at a time: each runs one poll, then is done.
    let mut ids = vec![start_job];
    for sid in ["stream-a", "stream-b", "stream-c"] {
        let job = start_sizes(&socket, sid);
        ids.push(job.clone());
        let running = poll_job(&socket, &job);
        check_sample(&c, "Job", &running).unwrap();
        assert_eq!(running["state"], "running");
        assert_eq!(running["id"], job);
        assert_eq!(running["lane"], "maintenance");
        assert_eq!(running["kind"], "sandboxes.sizes_run");
        assert_eq!(running["sandbox"], sid);
        assert_eq!(
            sizes(sid).0,
            404,
            "{sid} is not read before the job is done"
        );
        for _ in 0..2 {
            let done = poll_job(&socket, &job);
            check_sample(&c, "Job", &done).unwrap();
            assert_eq!(done["state"], "done");
            check_sample(&c, "Sizes", &done["result"]).unwrap();
            let (status, _, body) = sizes(sid);
            assert_eq!(status, 200);
            assert_eq!(json(&body), done["result"]);
        }
    }
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 4, "the job ids differ: {ids:?}");
    // Figures differ per sandbox; one overlay is over 20 GiB.
    let [a, b, cc] = ["stream-a", "stream-b", "stream-c"].map(|sid| json(&sizes(sid).2));
    assert!(b["overlay"].as_u64().unwrap() > 20 << 30);
    assert!(a["overlay"].as_u64().unwrap() < 20 << 30);
    assert!(cc["overlay"].as_u64().unwrap() < 20 << 30);
    assert!(a["home"] != b["home"] && b["home"] != cc["home"] && a["home"] != cc["home"]);
}

#[test]
fn test_a_second_sizes_job_is_busy_and_a_rerun_gets_a_new_job() {
    let world = World::new();
    let c = contract();
    let socket = world.root().join("busy.sock");
    let _service = Running::start(&socket, "three-sandboxes-one-running").unwrap();
    let run = |sid: &str| request(&socket, "POST", &format!("/api/v1/sandboxes/{sid}/sizes"));
    let jobs_in_state = |socket: &Path| -> Vec<Value> {
        let state = json(&request(socket, "GET", "/api/v1/state").2);
        check_sample(&contract(), "State", &state).unwrap();
        state["jobs"].as_array().unwrap().clone()
    };

    assert!(jobs_in_state(&socket).is_empty());
    let first = start_sizes(&socket, "stream-a");
    // The running job is listed in the state, as the start job is.
    let listed = jobs_in_state(&socket);
    assert_eq!(listed.len(), 1);
    check_sample(&c, "JobSummary", &listed[0]).unwrap();
    assert_eq!(listed[0]["id"], first);
    assert_eq!(listed[0]["lane"], "maintenance");
    assert_eq!(listed[0]["state"], "running");
    // The lane is held, by that sandbox's job and by another's.
    for sid in ["stream-a", "stream-b"] {
        let (status, _, body) = run(sid);
        assert_eq!(status, 409, "{sid}");
        check_sample(&c, "ErrorBody", &json(&body)).unwrap();
        assert_eq!(json(&body)["error"]["code"], "busy");
        assert_eq!(json(&body)["error"]["job"], first);
    }
    // Polling the first answer running; the lane stays held until done.
    assert_eq!(poll_job(&socket, &first)["state"], "running");
    assert_eq!(run("stream-b").0, 409);
    assert_eq!(poll_job(&socket, &first)["state"], "done");
    assert!(jobs_in_state(&socket).is_empty());

    // The lane is free; a rerun is a new job with its own poll sequence and
    // the measurement of the first run stays readable meanwhile.
    let second = start_sizes(&socket, "stream-a");
    assert_ne!(second, first);
    assert_eq!(jobs_in_state(&socket)[0]["id"], second);
    assert_eq!(
        request(&socket, "GET", "/api/v1/sandboxes/stream-a/sizes").0,
        200
    );
    let running = poll_job(&socket, &second);
    assert_eq!(
        (running["state"].as_str(), running["id"].as_str()),
        (Some("running"), Some(second.as_str()))
    );
    let done = poll_job(&socket, &second);
    assert_eq!(
        (done["state"].as_str(), done["id"].as_str()),
        (Some("done"), Some(second.as_str()))
    );
    check_sample(&c, "Job", &done).unwrap();
    // A third run differs from both, and another sandbox's job from all.
    let third = start_sizes(&socket, "stream-a");
    assert!(third != first && third != second);
    poll_job(&socket, &third);
    poll_job(&socket, &third);
    let other = start_sizes(&socket, "stream-b");
    assert!(![&first, &second, &third].contains(&&other));
}

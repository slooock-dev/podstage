//! The fixture service: contract-shaped answers over a unix socket.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use podstage_proto::contract::{Contract, check_sample};
use podstage_testkit::World;
use podstage_testkit::fixture_service::{FILES, ROUTES, Running, SCENARIOS, parse_args, recorded};
use serde_json::Value;

#[path = "fixture_service/sandboxes.rs"]
mod sandboxes;

const CONTRACT: &str = include_str!("../../../contracts/client-v2.json");

fn contract() -> Contract {
    Contract::load(CONTRACT).unwrap()
}

fn request(socket: &Path, method: &str, path: &str) -> (u16, String, Vec<u8>) {
    request_with(socket, method, path, "{}")
}

fn request_with(socket: &Path, method: &str, path: &str, body: &str) -> (u16, String, Vec<u8>) {
    let mut s = UnixStream::connect(socket).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(raw[..split].to_vec()).unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head, raw[split + 4..].to_vec())
}

fn has_job_done(scenario: &str) -> bool {
    recorded(scenario, "job_done").is_some()
}

fn json(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap()
}

#[test]
fn test_fixture_answers_match_the_contract() {
    let c = contract();
    let mut checked = 0;
    for scenario in SCENARIOS {
        for f in FILES {
            let Some(text) = recorded(scenario, f.file) else {
                continue;
            };
            let value: Value = serde_json::from_str(text).unwrap();
            check_sample(&c, f.object, &value)
                .unwrap_or_else(|e| panic!("{scenario}/{}.json: {e}", f.file));
            checked += 1;
        }
    }
    // Every file on disk is embedded and checked, and the other way round.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut on_disk: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    on_disk.sort();
    let mut known: Vec<String> = SCENARIOS.iter().map(|s| (*s).to_owned()).collect();
    known.sort();
    assert_eq!(on_disk, known);
    let mut files = 0;
    for scenario in SCENARIOS {
        let mut names: Vec<String> = fs::read_dir(dir.join(scenario))
            .unwrap()
            .map(|e| {
                e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .trim_end_matches(".json")
                    .to_owned()
            })
            .collect();
        names.sort();
        files += names.len();
        for name in &names {
            assert!(
                recorded(scenario, name).is_some(),
                "{scenario}/{name}.json is not embedded"
            );
            assert!(
                FILES.iter().any(|f| f.file == name),
                "{scenario}/{name}.json has no contract object"
            );
        }
        // A scenario with a sandbox holds the whole start script.
        if has_job_done(scenario) {
            let done: Value =
                serde_json::from_str(recorded(scenario, "job_done").unwrap()).unwrap();
            check_sample(&c, "Started", &done["result"])
                .unwrap_or_else(|e| panic!("{scenario}: {e}"));
        }
        let has = |f: &str| names.iter().any(|n| n == f);
        let script = [
            "start_blocked",
            "start_accepted",
            "job_running",
            "job_done",
            "state_after_start",
        ];
        if *scenario == "empty" {
            assert!(
                has("start_unknown") && script.iter().all(|f| !has(f)),
                "{names:?}"
            );
        } else {
            assert!(
                !has("start_unknown") && script.iter().all(|f| has(f)),
                "{scenario}: {names:?}"
            );
        }
        // Every scenario lists its folders to adopt; each sandbox it holds has
        // the four files of a sizes measurement. A folder to check exists only
        // where one is listed.
        let sized: &[&str] = match *scenario {
            "empty" => &[],
            "one-sandbox" => &["a"],
            _ => &["a", "b", "c"],
        };
        let mut pinned = vec!["adoptable".to_owned()];
        if *scenario != "empty" {
            pinned.push("adoptable_check".to_owned());
        }
        for k in sized {
            for stem in ["sizes", "sizes_run", "sizes_job_running", "sizes_job_done"] {
                pinned.push(format!("{stem}_stream_{k}"));
            }
        }
        for f in &pinned {
            assert!(has(f), "{scenario} lacks {f}");
        }
        let new_files = names
            .iter()
            .filter(|n| n.starts_with("sizes") || n.starts_with("adopt"))
            .count();
        assert_eq!(new_files, pinned.len(), "{scenario}: {names:?}");
        // The done job of a measurement carries the Sizes the read answers.
        for k in sized {
            let read = |f: String| -> Value {
                serde_json::from_str(recorded(scenario, &f).unwrap()).unwrap()
            };
            let done = read(format!("sizes_job_done_stream_{k}"));
            assert_eq!(done["result"], read(format!("sizes_stream_{k}")));
            assert_eq!(done["lane"], "maintenance");
        }
    }
    assert_eq!(checked, files);
}

#[test]
fn test_fixture_answers_over_the_socket_carry_the_contract_shapes() {
    let world = World::new();
    let socket = world.root().join("api.sock");
    let c = contract();
    let service = Running::start(&socket, "three-sandboxes-one-running").unwrap();

    for (method, path, file) in ROUTES {
        if *method != "GET" || path.contains('{') {
            continue;
        }
        let (status, head, body) = request(&socket, method, path);
        assert_eq!(status, 200, "{path}");
        match file {
            Some(file) => {
                let object = FILES.iter().find(|f| f.file == *file).unwrap().object;
                check_sample(&c, object, &json(&body)).unwrap();
                assert!(head.contains("application/json"));
            }
            None => {
                assert!(head.contains("image/png"));
                assert!(body.starts_with(b"\x89PNG"));
            }
        }
    }
    let state = json(&request(&socket, "GET", "/api/v1/state?x=1").2);
    assert_eq!(state["sessions"][0]["sandbox"], "stream-b");
    let sandboxes = json(&request(&socket, "GET", "/api/v1/sandboxes").2);
    let names: Vec<_> = sandboxes["sandboxes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["stream-a", "stream-b", "stream-c"]);

    // The first start is blocked with one blocker, then every start is accepted.
    let (status, _, body) = request(&socket, "POST", "/api/v1/session/start");
    assert_eq!(status, 409);
    let body = json(&body);
    check_sample(&c, "ErrorBody", &body).unwrap();
    assert_eq!(body["error"]["code"], "blocked");
    assert_eq!(body["error"]["blockers"].as_array().unwrap().len(), 1);
    let (status, _, body) = request(&socket, "POST", "/api/v1/session/start");
    assert_eq!(status, 202);
    check_sample(&c, "JobStarted", &json(&body)).unwrap();
    let job = json(&body)["job"].as_str().unwrap().to_owned();
    let path = format!("/api/v1/jobs/{job}");
    // Before the job is done the state is the old one.
    assert_eq!(
        json(&request(&socket, "GET", "/api/v1/state").2)["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (status, _, body) = request(&socket, "GET", &path);
    assert_eq!(status, 200);
    check_sample(&c, "Job", &json(&body)).unwrap();
    assert_eq!(json(&body)["state"], "running");
    let mut done_body = Vec::new();
    for _ in 0..2 {
        let (status, _, body) = request(&socket, "GET", &path);
        assert_eq!(status, 200);
        done_body = body.clone();
        check_sample(&c, "Job", &json(&body)).unwrap();
        let done = json(&body);
        assert_eq!(done["state"], "done");
        check_sample(&c, "Started", &done["result"]).unwrap();
        assert_eq!(done["result"]["sandbox"], "stream-a");
    }
    let state = json(&request(&socket, "GET", "/api/v1/state").2);
    let running: Vec<_> = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sandbox"].as_str().unwrap())
        .collect();
    // Sorted by `since`: the session of the job comes after the older one.
    assert_eq!(running, ["stream-b", "stream-a"]);
    let since: Vec<_> = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["since"].as_i64().unwrap())
        .collect();
    assert!(since.windows(2).all(|w| w[0] <= w[1]), "{since:?}");
    assert_eq!(
        since[1],
        json(&done_body)["result"]["since"].as_i64().unwrap()
    );
    let sandboxes = json(&request(&socket, "GET", "/api/v1/sandboxes").2);
    let a = &sandboxes["sandboxes"][0];
    assert_eq!(
        (a["name"].as_str(), a["running"].as_bool()),
        (Some("stream-a"), Some(true))
    );
    let (status, _, body) = request(&socket, "GET", "/api/v1/jobs/job-99");
    assert_eq!(status, 404);
    assert_eq!(json(&body)["error"]["code"], "not_found");

    // Unknown route and wrong method answer with the contract's error body.
    let (status, _, body) = request(&socket, "GET", "/api/v1/nothing");
    assert_eq!(status, 404);
    check_sample(&c, "ErrorBody", &json(&body)).unwrap();
    assert_eq!(json(&body)["error"]["code"], "not_found");
    let (status, _, body) = request(&socket, "POST", "/api/v1/state");
    assert_eq!(status, 405);
    check_sample(&c, "ErrorBody", &json(&body)).unwrap();
    assert_eq!(json(&body)["error"]["allow"][0], "GET");
    let head = request(&socket, "POST", "/api/v1/state").1;
    assert!(head.contains("Allow: GET"), "{head}");

    service.finish().unwrap();
    assert!(!socket.exists(), "the socket is removed on exit");
}

#[test]
fn test_fixture_service_refuses_a_path_that_is_no_socket_and_a_live_one() {
    let world = World::new();
    let file = world.root().join("plain");
    fs::write(&file, "keep").unwrap();
    let err = Running::start(&file, "empty").err().unwrap();
    assert!(err.contains("no socket"), "{err}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep");

    let live = world.root().join("live.sock");
    let _other = UnixListener::bind(&live).unwrap();
    let err = Running::start(&live, "empty").err().unwrap();
    assert!(err.contains("in use"), "{err}");

    // A stale socket (nobody listens) is replaced.
    let stale = world.root().join("stale.sock");
    drop(UnixListener::bind(&stale).unwrap());
    assert!(
        fs::symlink_metadata(&stale)
            .unwrap()
            .file_type()
            .is_socket()
    );
    Running::start(&stale, "empty").unwrap().finish().unwrap();
    assert!(!stale.exists());

    assert!(
        Running::start(&world.root().join("x.sock"), "nope")
            .err()
            .unwrap()
            .contains("unknown scenario")
    );
}

#[test]
fn test_fixture_service_arguments() {
    let args = |a: &[&str]| parse_args(&a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    let (socket, scenario) = args(&["--scenario", "empty", "--socket", "/tmp/s"]).unwrap();
    assert_eq!(
        (socket.to_str().unwrap(), scenario.as_str()),
        ("/tmp/s", "empty")
    );
    assert!(args(&["--socket", "/tmp/s"]).is_err());
    assert!(args(&["--socket"]).is_err());
    assert!(args(&["--port", "1"]).is_err());
}

#[test]
fn test_fixture_service_binary_serves_and_removes_its_socket_on_sigterm() {
    let world = World::new();
    let socket = world.root().join("bin.sock");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fixture-service"))
        .args([
            "--socket",
            socket.to_str().unwrap(),
            "--scenario",
            "one-sandbox",
        ])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let up = (0..500).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        UnixStream::connect(&socket).is_ok()
    });
    assert!(up, "the service did not come up");
    let (status, _, body) = request(&socket, "GET", "/api/v1/hello");
    assert_eq!(status, 200);
    assert_eq!(json(&body)["api"], 2);
    let killed = Command::new("kill")
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(killed.success());
    assert!(child.wait().unwrap().success());
    assert!(!socket.exists());
}

#[test]
fn test_a_job_is_unknown_before_a_start_was_accepted_and_empty_refuses_every_start() {
    let world = World::new();
    let c = contract();
    let socket = world.root().join("one.sock");
    let service = Running::start(&socket, "one-sandbox").unwrap();
    assert_eq!(request(&socket, "GET", "/api/v1/jobs/job-1").0, 404);
    // The state stays until a job was polled to done.
    request(&socket, "POST", "/api/v1/session/start");
    request(&socket, "POST", "/api/v1/session/start");
    assert_eq!(
        json(&request(&socket, "GET", "/api/v1/state").2)["sessions"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    service.finish().unwrap();

    let socket = world.root().join("empty.sock");
    let _service = Running::start(&socket, "empty").unwrap();
    for _ in 0..2 {
        let (status, _, body) = request(&socket, "POST", "/api/v1/session/start");
        assert_eq!(status, 400);
        check_sample(&c, "ErrorBody", &json(&body)).unwrap();
        assert_eq!(json(&body)["error"]["code"], "invalid");
    }
    assert_eq!(request(&socket, "GET", "/api/v1/jobs/job-1").0, 404);
}

#[test]
fn test_oversized_headers_are_answered_431() {
    let world = World::new();
    let socket = world.root().join("h.sock");
    let _service = Running::start(&socket, "empty").unwrap();
    let raw = |extra: &str| {
        let mut s = UnixStream::connect(&socket).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(s, "GET /api/v1/hello HTTP/1.1\r\n{extra}\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let long = format!("X-Long: {}\r\n", "a".repeat(9000));
    assert!(raw(&long).starts_with("HTTP/1.1 431"));
    let many: String = (0..65).map(|i| format!("X-{i}: v\r\n")).collect();
    assert!(raw(&many).starts_with("HTTP/1.1 431"));
    let few: String = (0..64).map(|i| format!("X-{i}: v\r\n")).collect();
    assert!(raw(&few).starts_with("HTTP/1.1 200"));
}

//! The client against the service in process (`podstage-service` on a
//! testkit world, `support::service`) and against raw socket servers for
//! the framing cases: transport, error mapping and the job wait; starting
//! the service on demand is `ensure.rs`. These tests prove the client's
//! behaviour; the ids of the service's own rules are covered by the
//! service's tests, so none is named here.

mod support;

use std::io::Write;
use std::net::TcpListener;
use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use podstage_client::{Client, ClientError, Transport, normalize_host};
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::{self, Empty, Hello, Job, JobKind, JobStarted, JobState, Method, Route};
use podstage_service::jobs::Spec;
use podstage_testkit::wait;
use serde_json::json;
use support::{one_shot, read_head, relay, route, service, sid, start_request};

#[test]
fn test_unix_and_tcp_transport() {
    let s = service();
    let hello: Hello = s.client.open_hello().unwrap();
    assert_eq!((hello.api, hello.host.as_str()), (2, "podstage"));

    let relay = relay(s.running.socket());
    let tcp = Client::new(Transport::tcp(&relay.base, "tok-123").unwrap());
    let over_tcp: Hello = tcp.open_hello().unwrap();
    assert_eq!(over_tcp, hello);
    let state = tcp.play_state().unwrap();
    assert_eq!(state.sandboxes.len(), 1);
    // The query of a GET rides the target, the token the Authorization header.
    let png = tcp
        .play_preview(&api::PreviewQuery {
            sandbox: sid("stream-a"),
        })
        .unwrap();
    assert!(png.starts_with(b"\x89PNG"));

    let heads = relay.heads();
    assert_eq!(heads.len(), 3);
    for head in &heads {
        assert!(
            head.contains("Authorization: Bearer tok-123\r\n"),
            "no token in {head:?}"
        );
        assert!(head.contains("Connection: close\r\n"));
    }
    assert!(heads[0].starts_with("GET /api/v1/hello HTTP/1.1\r\n"));
    assert!(heads[2].starts_with("GET /api/v1/session/preview.png?sandbox=stream-a HTTP/1.1\r\n"));
    assert!(s.client.play_state().is_ok());
}

#[test]
fn test_error_body_becomes_api_error() {
    let s = service();
    let blocked = s.client.play_start(&start_request("stream-a")).unwrap_err();
    let ClientError::Api(refusal) = blocked else {
        panic!("not an api error: {blocked:?}");
    };
    assert_eq!(refusal.code, Code::Blocked);
    let blockers = refusal.blockers.unwrap();
    assert_eq!(blockers[0].code, Code::ResolutionNeeded);
    assert_eq!(blockers[0].choices.as_deref().unwrap().len(), 2);

    // The service's refusals, 404 and 405 alike, are api errors, not Protocol.
    let missing = s.client.jobs_get("job-9").unwrap_err();
    assert!(matches!(missing, ClientError::Api(e) if e.code == Code::NotFound));
    let err = s
        .client
        .call_with::<_, serde_json::Value>(route("sandboxes.sizes"), &["stream-a"], &Empty {})
        .unwrap_err();
    assert!(matches!(err, ClientError::Api(e) if e.code == Code::NotFound));
    // A method the path does not take.
    let wrong = Route {
        method: Method::Delete,
        ..*route("setup.doctor")
    };
    let err = s
        .client
        .call::<_, serde_json::Value>(&wrong, &Empty {})
        .unwrap_err();
    assert!(matches!(err, ClientError::Api(e) if e.code == Code::MethodNotAllowed));
}

#[test]
fn test_job_wait_polls_until_done() {
    let s = service();
    let jobs = s.running.jobs();
    // A session start held until the client has seen it running.
    let (release, held) = mpsc::channel::<()>();
    let spec = Spec::for_route(route("play.start"), Some(sid("stream-a"))).unwrap();
    let id = jobs
        .start(
            spec,
            || Ok(()),
            move |_| {
                let _ = held.recv();
                Ok(api::Started {
                    sandbox: sid("stream-a"),
                    container: "podstage-session-stream-a".to_owned(),
                    since: 1,
                })
            },
        )
        .unwrap();
    let mut steps = Vec::new();
    let done = s
        .client
        .wait_job(&id, &mut |job: &Job| {
            steps.push(job.state);
            if job.state == JobState::Running {
                // Ended before the next read, so that read is `done`.
                let _ = release.send(());
                wait::until_some("the end of the job", || {
                    let job = jobs.read(&id, Some(&Caller::Local)).unwrap()?;
                    (job.state != JobState::Running).then_some(())
                });
            }
        })
        .unwrap();
    assert_eq!(steps, [JobState::Running, JobState::Done]);
    let result: api::Started = done.decode().unwrap();
    assert_eq!(result.sandbox, sid("stream-a"));
    assert_eq!(done.id, id);

    // An unknown job is the service's refusal, not a wait forever.
    let err = s.client.wait_job("job-404", &mut |_: &Job| {}).unwrap_err();
    assert!(matches!(err, ClientError::Api(e) if e.code == Code::NotFound));
}

/// A typed answer written back as JSON.
fn back<T: serde::Serialize>(answer: &T) -> serde_json::Value {
    serde_json::to_value(answer).unwrap()
}

#[test]
fn test_list_and_path_routes_round_trip_through_the_client() {
    // Each typed answer, written back as JSON, is what the service sent:
    // no field is dropped or renamed on the way through the client.
    let s = service();
    let relay = relay(s.running.socket());
    let c = Client::new(Transport::tcp(&relay.base, "t").unwrap());
    let games: api::GameList = c.call(route("games.list"), &Empty {}).unwrap();
    assert_eq!(back(&games), relay.last_answer());
    let doctor: api::DoctorReport = c.call(route("setup.doctor"), &Empty {}).unwrap();
    assert_eq!(back(&doctor), relay.last_answer());
    assert_eq!(back(&c.sandboxes_list().unwrap()), relay.last_answer());
    let adoptable: api::AdoptableList = c.call(route("sandboxes.adoptable"), &Empty {}).unwrap();
    assert_eq!(back(&adoptable), relay.last_answer());
    // A path capture rides the path.
    let started: JobStarted = c
        .call_with(route("sandboxes.sizes_run"), &["stream-a"], &Empty {})
        .unwrap();
    assert_eq!(back(&started), relay.last_answer());
    let heads = relay.heads();
    assert!(
        heads[4].starts_with("POST /api/v1/sandboxes/stream-a/sizes HTTP/1.1\r\n"),
        "{heads:?}"
    );
    // The measurement ends before the world goes.
    s.client.wait_job(&started.job, &mut |_: &Job| {}).unwrap();
}

#[test]
fn test_failed_job_becomes_its_error() {
    let job: Job = serde_json::from_value(json!({
        "id": "job-2", "lane": "maintenance", "kind": "setup.fix", "sandbox": null,
        "state": "failed", "progress": null, "log": [], "result": null,
        "blockers": [], "error": "the fix did not apply", "code": "no_answer",
        "extra": {}, "started": 1, "finished": 2
    }))
    .unwrap();
    assert_eq!(job.kind, JobKind::SetupFix);
    let err = podstage_client::job_error(&job);
    assert_eq!(err.code, Code::NoAnswer);
    assert_eq!(err.detail, "the fix did not apply");
    assert!(err.blockers.is_none());
}

#[test]
fn test_service_down_is_its_own_error() {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::new(Transport::unix(dir.path().join("none.sock")));
    assert!(matches!(client.play_state(), Err(ClientError::Down(_))));
    // A listener that closes without answering is no answer either.
    let socket = dir.path().join("mute.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for conn in listener.incoming() {
            drop(conn);
        }
    });
    let client = Client::new(Transport::unix(&socket));
    assert!(matches!(client.play_state(), Err(ClientError::Down(_))));
    // A closed TCP port is down as well.
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", free.local_addr().unwrap());
    drop(free);
    let client = Client::new(Transport::tcp(&base, "t").unwrap());
    assert!(matches!(client.play_state(), Err(ClientError::Down(_))));
}

/// What the client makes of one answer a server sends and then holds open.
fn answer_of(answer: &'static [u8], tag: &str) -> ClientError {
    let dir = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let client = Client::new(Transport::unix(one_shot(dir.path(), answer)))
        .with_timeout(Duration::from_millis(300));
    let err = client.play_state().unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5), "{tag} hung");
    err
}

#[test]
fn test_unframed_answer_is_a_protocol_error() {
    let cases: [(&str, &'static [u8]); 7] = [
        (
            "chunked",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
        ),
        (
            "no length",
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{}",
        ),
        ("garbage", b"garbage\r\n\r\n"),
        (
            "two lengths",
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n{}",
        ),
        (
            "a sign in the length",
            b"HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\n{}",
        ),
        (
            "a length over the limit",
            b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n",
        ),
        // Not the contract's error body: a status without ErrorBody.
        (
            "error status, other body",
            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\n\r\n{}",
        ),
    ];
    for (tag, answer) in cases {
        let err = answer_of(answer, tag);
        assert!(matches!(err, ClientError::Protocol(_)), "{tag}: {err:?}");
    }
}

#[test]
fn test_an_empty_400_is_bad_request_and_other_empty_errors_name_their_status() {
    let err = answer_of(
        b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n",
        "empty 400",
    );
    assert!(
        matches!(&err, ClientError::Api(e) if e.code == Code::BadRequest),
        "{err:?}"
    );
    for (status, answer) in [
        (
            "414",
            &b"HTTP/1.1 414 URI Too Long\r\nContent-Length: 0\r\n\r\n"[..],
        ),
        (
            "431",
            &b"HTTP/1.1 431 Request Header Fields Too Large\r\nContent-Length: 0\r\n\r\n"[..],
        ),
    ] {
        let err = answer_of(answer, status);
        assert!(
            matches!(&err, ClientError::Protocol(text) if text.contains(status)),
            "{status}: {err:?}"
        );
    }
}

#[test]
fn test_header_count_is_limited_by_the_contract() {
    let mut answer = String::from("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n");
    for i in 0..65 {
        answer.push_str(&format!("X-Pad-{i}: 1\r\n"));
    }
    answer.push_str("\r\n{}");
    let answer: &'static [u8] = Box::leak(answer.into_bytes().into_boxed_slice());
    let err = answer_of(answer, "65 headers");
    assert!(matches!(err, ClientError::Protocol(_)), "{err:?}");
}

#[test]
fn test_cut_off_body_is_no_answer() {
    // The body ends before its length and the connection stays open: the
    // deadline ends the call, as Down, not as a hang or a Protocol error.
    let err = answer_of(
        b"HTTP/1.1 200 OK\r\nContent-Length: 40\r\n\r\n{}",
        "short body",
    );
    assert!(matches!(err, ClientError::Down(_)), "{err:?}");
}

#[test]
fn test_a_peer_that_drips_bytes_cannot_hold_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("drip.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { return };
            read_head(&mut conn);
            // A byte every 100 ms keeps each single read short of a timeout.
            for byte in b"HTTP/1.1 200 OK\r\nX-Slow: yes".iter().cycle() {
                if conn.write_all(&[*byte]).is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    });
    let client = Client::new(Transport::unix(&socket)).with_timeout(Duration::from_millis(400));
    let started = std::time::Instant::now();
    let err = client.play_state().unwrap_err();
    assert!(matches!(err, ClientError::Down(_)), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(2), "held the call");
}

#[test]
fn test_early_refusal_of_a_large_upload_reaches_the_caller() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("refuse.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { return };
            read_head(&mut conn);
            let body = br#"{"error":{"code":"too_large","detail":"over the limit"}}"#;
            let head = format!(
                "HTTP/1.1 413 Payload Too Large\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = conn.write_all(head.as_bytes());
            let _ = conn.write_all(body);
            // Closed with the upload unread: the client's write fails.
        }
    });
    let client = Client::new(Transport::unix(&socket));
    let big = json!({ "text": "x".repeat(32 * 1024 * 1024) });
    let err = client
        .call::<_, serde_json::Value>(route("settings.patch"), &big)
        .unwrap_err();
    assert!(
        matches!(&err, ClientError::Api(e) if e.code == Code::TooLarge),
        "{err:?}"
    );
}

#[test]
fn test_a_token_with_a_line_break_is_refused() {
    for token in ["abc\r\nX-Evil: 1", "a b", "tab\there", "", "caf\u{e9}"] {
        let err = Transport::tcp("127.0.0.1:1", token).unwrap_err();
        assert!(matches!(err, ClientError::Protocol(_)), "{token:?}");
    }
    assert!(Transport::tcp("127.0.0.1:1", "0123abcd-_.~").is_ok());
}

#[test]
fn test_debug_does_not_print_the_token() {
    let transport = Transport::tcp("127.0.0.1:47900", "secret-token-value").unwrap();
    assert!(!format!("{transport:?}").contains("secret-token-value"));
    let client = Client::new(transport);
    assert!(!format!("{client:?}").contains("secret-token-value"));
    assert!(format!("{client:?}").contains("127.0.0.1:47900"));
}

/// The client may not name the core's config (`cargo xtask layers`), so
/// its default port is typed twice: a drift would send a host address
/// without a port to a port the service does not listen on, silently.
#[test]
fn test_a_host_without_a_port_gets_the_web_services_default_port() {
    let port = podstage_core::config::WebConfig::default().port;
    assert_eq!(
        normalize_host("podstage").unwrap(),
        format!("http://podstage:{port}")
    );
}

#[test]
fn test_a_timeout_too_long_to_count_is_no_limit_and_no_panic() {
    let s = service();
    let client = Client::new(Transport::unix(s.running.socket())).with_timeout(Duration::MAX);
    assert!(client.play_state().is_ok());
}

#[test]
fn test_a_full_backlog_is_down_within_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("full.sock");
    let _listener = UnixListener::bind(&socket).unwrap();
    // Nobody accepts: connections queue until the backlog is full and the
    // next connect blocks. A connect that succeeds hands its stream back and
    // its thread ends; the one that blocks stays blocked for the rest of the
    // process.
    let mut queued = Vec::new();
    let mut blocked = false;
    for _ in 0..20_000 {
        let (tx, rx) = std::sync::mpsc::channel();
        let target = socket.clone();
        thread::spawn(move || {
            let _ = tx.send(std::os::unix::net::UnixStream::connect(target));
        });
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(stream)) => queued.push(stream),
            Ok(Err(e)) => panic!("connect failed before the backlog was full: {e}"),
            Err(_) => {
                blocked = true;
                break;
            }
        }
    }
    assert!(blocked, "the backlog never filled");
    let client = Client::new(Transport::unix(&socket)).with_timeout(Duration::from_millis(300));
    let started = std::time::Instant::now();
    let err = client.play_state().unwrap_err();
    assert!(matches!(err, ClientError::Down(_)), "{err:?}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "held the caller"
    );
}

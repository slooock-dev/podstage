//! A start ends at `hello`, a stop says `stop` to a proven streamer, the
//! label gate refuses before any run, a login provisions nothing, and the
//! link itself matches answers by id.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use podstage_core::session::hostlink::Link;
use podstage_core::session::state;
use podstage_core::session::{Kind, LAUNCHER_LABEL, lifecycle};
use podstage_proto::api::Surface;
use podstage_proto::host::{CONTRACT, Keys, Mode, Peer, PrepareRequest, ProbeCause, SOCKET};
use podstage_proto::{Blocker, Code, Sid};
use podstage_testkit::fake_streamer::{End, Options, Records, serve};
use podstage_testkit::{covers, wait};
use serde_json::{Value, json};

use super::scene::*;

pub fn blocker_codes(e: &podstage_core::error::Error) -> Vec<Code> {
    assert_eq!(e.code, Code::Blocked, "{e}");
    let found: Vec<Blocker> = serde_json::from_value(e.extra["blockers"].clone()).unwrap();
    found.iter().map(|b| b.code).collect()
}

/// The image without the contract label, or with `contract`.
pub fn image_with(s: &Scene, contract: Option<&str>) {
    s.pod.remove_image(IMAGE);
    let mut image = s
        .pod
        .image(IMAGE)
        .name(&s.ctx.paths.session_image())
        .label(LAUNCHER_LABEL, "1");
    if let Some(c) = contract {
        image = image.label(podstage_core::session::CONTRACT_LABEL, c);
    }
    image.add();
}

pub fn calls_of(s: &Scene, first: &str) -> Vec<Vec<String>> {
    s.podman_calls()
        .into_iter()
        .filter(|c| c[0] == first)
        .collect()
}

/// The streamer, its init and every look at it run as this process: the
/// peer pid the link reads is this process's, and podman names it as the
/// container's init.
fn proven(s: &Scene) {
    let me = std::process::id();
    s.init_pid.store(me, Ordering::SeqCst);
    s.procs.add_complete(me, "fake-streamer");
}

const SHARE_VAR: &str = "PS_TEST_STREAMER_SHARE";
const LOG_VAR: &str = "PS_TEST_STREAMER_LOG";

/// Not a test: the fake streamer in a process of its own, for
/// [`test_full_start_and_stop_against_the_fake_streamer`]. It writes what
/// it got to the log file once it ends.
#[test]
#[ignore = "helper process of test_full_start_and_stop_against_the_fake_streamer"]
fn fake_streamer_process() {
    let (Ok(share), Ok(log_file)) = (std::env::var(SHARE_VAR), std::env::var(LOG_VAR)) else {
        return;
    };
    let opts = Options::new(Path::new(&share), CONTRACT);
    let stop = Arc::new(AtomicBool::new(false));
    let records = Records::default();
    let end = serve(&opts, &stop, &records).unwrap();
    let report = json!({
        "requests": *records.log.lock().unwrap(),
        "peers": *records.peers.lock().unwrap(),
        "stopped": end == End::Stopped,
    });
    fs::write(log_file, report.to_string()).unwrap();
}

/// A child process killed with the test.
struct Helper(Child);

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn test_full_start_and_stop_against_the_fake_streamer() {
    covers!("F-SES-01", "F-SES-04", "R-RUN-01", "R-RUN-10");
    let s = scene(41000);
    s.plan(Plan::Nothing);
    let log = s.root().join("streamer.json");
    let helper: Arc<Mutex<Option<Helper>>> = Arc::default();
    {
        let (helper, log, procs) = (helper.clone(), log.clone(), s.procs.clone());
        let (init_pid, share) = (s.init_pid.clone(), s.ctx.paths.share_dir(&sid("stream-a")));
        s.runs_with(move |_| {
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "hostlink::start::fake_streamer_process",
                    "--include-ignored",
                ])
                .env(SHARE_VAR, &share)
                .env(LOG_VAR, &log)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let pid = child.id();
            *helper.lock().unwrap() = Some(Helper(child));
            init_pid.store(pid, Ordering::SeqCst);
            procs.add_complete(pid, "fake-streamer");
            let socket = share.join(SOCKET);
            wait::until("the streamer's socket", || socket.exists());
        });
    }
    let started = s.start("stream-a").unwrap();
    let id = container_id(1);
    assert_eq!(started.container, id);
    assert!(s.record("stream-a").is_some());

    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    let mut guard = helper.lock().unwrap();
    let child = &mut guard.as_mut().unwrap().0;
    let mut status = None;
    wait::until("the streamer's end", || {
        status = child.try_wait().unwrap();
        status.is_some()
    });
    assert!(status.unwrap().success());
    let report: Value = serde_json::from_str(&fs::read_to_string(&log).unwrap()).unwrap();
    // The start's hello, then the stop's hello and stop: never a launch.
    assert_eq!(report["requests"], json!(["hello", "hello", "stop"]));
    // Both connections came from this process, as the kernel names it in
    // the streamer's pid namespace.
    let me = std::process::id();
    assert_eq!(report["peers"], json!([me, me]));
    assert_eq!(report["stopped"], json!(true));
    let share = s.ctx.paths.share_dir(&sid("stream-a"));
    assert!(!share.join(SOCKET).exists());
    // The proof asked podman for the init, then podman stopped the
    // container by its id.
    let calls = s.podman_calls();
    let pid_at = calls
        .iter()
        .position(|c| {
            c.starts_with(&["container", "inspect", "--format", "{{.State.Pid}}"].map(String::from))
        })
        .unwrap();
    let stop_at = calls.iter().position(|c| c[0] == "stop").unwrap();
    assert!(pid_at < stop_at, "{calls:#?}");
    assert_eq!(calls[pid_at][4], id);
    assert_eq!(calls[stop_at], ["stop", "-t", "20", "--", id.as_str()]);
    assert!(s.record("stream-a").is_none());
}

#[test]
fn test_image_without_the_label_is_image_missing_before_any_run() {
    covers!("F-SES-06", "R-RUN-01");
    // "1": an image of the contract before.
    for label in [None, Some("1"), Some("")] {
        let s = scene(41100);
        image_with(&s, label);
        s.runs();
        let e = s.start("stream-a").unwrap_err();
        assert_eq!(blocker_codes(&e), [Code::ImageMissing], "{label:?}");
        assert!(calls_of(&s, "run").is_empty());
        assert!(s.record("stream-a").is_none());
        assert!(s.streamers.lock().unwrap().is_empty());
    }
}

#[test]
fn test_other_contract_in_hello_stops_the_container() {
    covers!("R-RUN-01", "R-RUN-04");
    let s = scene(41200);
    s.plan(Plan::Speaks(CONTRACT + 1));
    s.runs();
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::ImageMissing, "{e}");
    assert!(e.detail.contains(&format!("{}", CONTRACT + 1)), "{e}");
    let id = container_id(1);
    assert_eq!(
        calls_of(&s, "stop"),
        [["stop", "-t", "20", "--", id.as_str()]]
    );
    let name = s.ctx.paths.container_name(&sid("stream-a"));
    assert_eq!(s.pod.state_of(&name).as_deref(), Some("exited"));
    assert!(s.record("stream-a").is_none());
    assert_eq!(s.streamer_requests(0), ["hello"]);
}

#[test]
fn test_streamer_that_never_answers_fails_the_start_and_clears_its_state() {
    covers!("R-RUN-04", "R-RUN-07");
    for plan in [Plan::Nothing, Plan::Dies, Plan::Mute] {
        let s = scene(41300);
        s.plan(plan);
        s.runs();
        let before = s.ctx.clock.now();
        let e = s.start("stream-a").unwrap_err();
        assert_eq!(e.code, Code::SessionDied, "{plan:?}: {e}");
        let id = container_id(1);
        assert_eq!(
            calls_of(&s, "stop"),
            [["stop", "-t", "20", "--", id.as_str()]],
            "{plan:?}"
        );
        assert!(s.record("stream-a").is_none(), "{plan:?}");
        let waited = s.ctx.clock.now().duration_since(before).unwrap();
        if plan == Plan::Mute {
            // It took the connection and closed it without an answer.
            assert_eq!(s.streamer_requests(0), ["hello"]);
        } else {
            // The socket was looked for the whole wait.
            assert!(
                waited >= lifecycle::SETTLE + lifecycle::STREAMER_WAIT,
                "{waited:?}"
            );
        }
    }

    // A streamer that holds the connection and stays silent: the link
    // gives up after its answer wait.
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join(SOCKET)).unwrap();
    let held = thread::spawn(move || listener.accept().map(|(conn, _)| conn));
    let mut link = Link::connect(dir.path(), Duration::ZERO).unwrap();
    link.set_timeout(Duration::from_millis(200));
    let e = link.hello().unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    drop(held.join());
    // Nothing listens at all.
    let empty = tempfile::tempdir().unwrap();
    let e = Link::connect(empty.path(), Duration::from_millis(120))
        .err()
        .unwrap();
    assert_eq!(e.code, Code::NoAnswer);
}

#[test]
fn test_streamer_without_a_codec_fails_the_start_with_the_probe_cause() {
    covers!("F-SES-01", "R-RUN-04");
    let cases = [
        (
            ProbeCause::GpuDevice,
            "stream-a cannot stream: the GPU device could not be opened, another program may hold its memory.",
        ),
        (
            ProbeCause::NoEncoder,
            "stream-a cannot stream: the GPU offers no video encoder podstage uses.",
        ),
        (
            ProbeCause::Failed,
            "stream-a cannot stream: a GPU check of its streamer failed (Vulkan: Failed to initialize Vulkan: no suitable device).",
        ),
    ];
    for (cause, sentence) in cases {
        let s = scene(44700);
        s.plan(Plan::NoCodec(cause));
        s.runs();
        let e = s.start("stream-a").unwrap_err();
        assert_eq!(e.code, Code::GpuUnknown, "{cause:?}: {e}");
        assert_eq!(e.detail, sentence, "{cause:?}");
        assert_eq!(e.extra["probe_cause"], cause.as_str());
        assert_eq!(e.extra["sandbox"], "stream-a");
        // The session does not stay up: its container stopped, its state
        // gone, the streamer asked nothing but hello.
        let id = container_id(1);
        assert_eq!(
            calls_of(&s, "stop"),
            [["stop", "-t", "20", "--", id.as_str()]],
            "{cause:?}"
        );
        assert!(s.record("stream-a").is_none(), "{cause:?}");
        assert_eq!(s.streamer_requests(0), ["hello"]);
        // The next start runs a new container whose streamer probes anew.
        s.plan(Plan::Speaks(CONTRACT));
        let started = s.start("stream-a").unwrap();
        assert_eq!(started.container, container_id(2), "{cause:?}");
        assert!(s.record("stream-a").is_some(), "{cause:?}");
    }
}

#[test]
fn test_a_failed_hello_aborts_only_its_own_start() {
    covers!("R-RUN-04");
    let status = ["container", "inspect", "--format", "{{.State.Status}}"];
    // A stop or another start wrote the state during the settle: the
    // abort keeps what that one holds, the container included.
    let s = scene(44600);
    s.plan(Plan::Nothing);
    s.runs();
    let ctx = s.ctx.clone();
    let mine = container_id(1);
    s.w.run().on("podman", status).answer_with(move |cmd| {
        let args = args_of(cmd);
        if args.last() != Some(&mine) {
            return podstage_core::run::Outcome::Ran {
                status: 125,
                out: String::new(),
                err: "Error: no such container\n".to_owned(),
                truncated: false,
            };
        }
        let mut theirs = state::load(&ctx, &sid("stream-a")).unwrap().unwrap();
        theirs.owner = "other-owner".to_owned();
        state::save(&ctx, &sid("stream-a"), &theirs).unwrap();
        podstage_core::run::Outcome::Ran {
            status: 0,
            out: "running\n".to_owned(),
            err: String::new(),
            truncated: false,
        }
    });
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::SessionDied, "{e}");
    assert!(calls_of(&s, "stop").is_empty());
    assert_eq!(s.record("stream-a").unwrap().owner, "other-owner");
    let name = s.ctx.paths.container_name(&sid("stream-a"));
    assert_eq!(s.pod.state_of(&name).as_deref(), Some("running"));

    // podman silent on the stop: the own state stays for the reap.
    let s = scene(44600);
    s.plan(Plan::Nothing);
    s.runs();
    s.w.run().on("podman", ["stop", "-t"]).no_answer();
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::SessionDied, "{e}");
    assert_eq!(calls_of(&s, "stop").len(), 1);
    assert!(s.record("stream-a").is_some());
}

#[test]
fn test_start_calls_hello_and_never_prepare() {
    covers!("F-SES-01", "F-SES-04");
    let s = scene(41400);
    proven(&s);
    s.runs();
    let started = s.start("stream-a").unwrap();
    assert_eq!(s.streamer_requests(0), ["hello"]);
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "stop"]);
    let mut streamers = s.streamers.lock().unwrap();
    assert_eq!(streamers[0].wait(wait::LIVENESS), Some(End::Stopped));
    assert!(
        !s.ctx
            .paths
            .share_dir(&sid("stream-a"))
            .join(SOCKET)
            .exists()
    );
}

#[test]
fn test_stop_tells_only_a_proven_streamer_to_stop() {
    covers!("F-SES-04", "R-RUN-10");
    // podman names no init (pid 0), or the init lives in another pid
    // namespace than the listener's process: only hello goes out, and the
    // container is stopped by podman.
    for other_ns in [false, true] {
        let s = scene(41500);
        if other_ns {
            let me = std::process::id();
            s.init_pid.store(4242, Ordering::SeqCst);
            s.procs.add_complete(me, "fake-streamer");
            s.procs.add_complete(4242, "catatonit").ns(4_026_532_999);
        }
        s.runs();
        let started = s.start("stream-a").unwrap();
        assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
        assert_eq!(s.streamer_requests(0), ["hello", "hello"], "{other_ns}");
        let id = container_id(1);
        assert_eq!(
            calls_of(&s, "stop"),
            [["stop", "-t", "20", "--", id.as_str()]]
        );
        assert!(s.record("stream-a").is_none());
    }
}

#[test]
fn test_link_matches_answers_by_id_and_sends_only_hello_unproven() {
    covers!("F-SES-01");
    let s = scene(41600);
    proven(&s);
    s.runs();
    s.start("stream-a").unwrap();
    let share = s.ctx.paths.share_dir(&sid("stream-a"));
    let mut link = Link::connect(&share, Duration::ZERO).unwrap();
    assert_eq!(link.peer(), std::process::id());
    let hello = link.hello().unwrap();
    assert_eq!(hello.contract, CONTRACT);
    assert_eq!(hello.session, sid("stream-a"));
    // Before the proof nothing but hello goes out.
    let e = link.cancel(None).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    link.prove(&s.ctx, &container_id(1)).unwrap();
    assert!(link.proven());
    let session: Value =
        serde_json::from_slice(&fs::read(share.join("session.json")).unwrap()).unwrap();
    let answer = link.prepare(prepare_request()).unwrap();
    assert_eq!(json!(answer.rtsp_port), session["ports"]["rtsp"]);
    assert!(!answer.resumed);
    link.cancel(None).unwrap();
    assert_eq!(
        s.streamer_requests(0),
        ["hello", "hello", "prepare", "cancel"]
    );

    // A scripted streamer: an event and an answer to another id come
    // before the answer; both are skipped.
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join(SOCKET)).unwrap();
    let script = thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(conn.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let id = serde_json::from_str::<Value>(&line).unwrap()["id"]
            .as_u64()
            .unwrap();
        let mut w = conn;
        let stream = json!({"state": "idle", "device": null, "app_id": null, "since": 1, "mode": null, "codec": null});
        let mut event = json!({"event": "stream"});
        event
            .as_object_mut()
            .unwrap()
            .extend(stream.as_object().unwrap().clone());
        for v in [
            event,
            json!({"id": id + 7, "ok": true}),
            json!({"id": id, "ok": true, "contract": CONTRACT, "build": "scripted",
                   "session": "stream-b", "capabilities": {"codecs": 1, "hdr": false, "pyrowave": false}}),
        ] {
            writeln!(w, "{v}").unwrap();
        }
        w
    });
    let mut link = Link::connect(dir.path(), Duration::ZERO).unwrap();
    let hello = link.hello().unwrap();
    assert_eq!(hello.build, "scripted");
    assert_eq!(hello.session, Sid::parse("stream-b").unwrap());
    drop(script.join());
}

fn prepare_request() -> PrepareRequest {
    PrepareRequest {
        id: 0,
        device: Some("steamdeck".to_owned()),
        app_id: 1,
        mode: Mode {
            width: 1280,
            height: 800,
            fps: 60,
        },
        keys: Keys {
            key: "00112233445566778899aabbccddeeff".to_owned(),
            key_id: 7,
        },
        audio: podstage_proto::host::Audio {
            channels: 2,
            mask: 3,
        },
        hdr: false,
        bitrate_kbps: None,
        app: None,
        peer: Peer::Loopback,
    }
}

#[test]
fn test_login_kind_skips_provisioning() {
    covers!("F-SES-06", "R-RUN-02");
    let s = bare(41700);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    let game = format!(
        "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"native\"\n\
         target = \"{}\"\nprefix_mode = \"none\"\n",
        s.root().join("games/example/run.sh").display()
    );
    put(s.root().join("games/example/run.sh"), b"#!/bin/sh\n");
    s.config_with(
        "steam = true\nautostart_game = \"example-game\"",
        "steam = true",
        &game,
    );
    s.runs();

    // stream-b has no Steam login: a play start meets no_login, a login
    // does not.
    let e = s.start("stream-b").unwrap_err();
    assert!(blocker_codes(&e).contains(&Code::NoLogin), "{e}");

    let lines = Lines::default();
    let mut asked = req("stream-a");
    asked.surface = Some(Surface::Podstage);
    let started = lifecycle::login_on(
        &s.ctx,
        podstage_core::run::Caller::Local,
        &asked,
        &lines,
        &s.host,
    )
    .unwrap();
    let all = lines.all();
    assert!(
        !all.iter()
            .any(|l| l.contains("no desktop Steam found") || l.contains("games shared")),
        "no provisioning: {all:?}"
    );
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.kind, Kind::Login);
    assert_eq!(record.surface, podstage_core::config::Surface::Bigpicture);
    assert!(record.kept.is_empty());
    // No game: none listed, none autostarted, no shortcut, no mount.
    assert_eq!(s.games_json("stream-a")["games"], json!([]));
    let run = s.last_run();
    assert!(!run.iter().any(|a| a.contains("games/example")), "{run:?}");
    assert!(!env_of(&run).iter().any(|(_, v)| v.contains("example-game")));
    assert!(!shortcuts(&s.home("stream-a")));
    // A login stores no surface.
    let cfg = podstage_core::config::load(&s.ctx).unwrap();
    assert_eq!(
        cfg.sandboxes[0].surface,
        podstage_core::config::Surface::Bigpicture
    );
    // The state names it a login, of kind library.
    let state =
        podstage_core::ops::play::state(&s.ctx, podstage_core::run::Caller::Local, Vec::new())
            .unwrap();
    let session = &state.sessions[0];
    assert!(session.login);
    assert_eq!(
        session.kind,
        Some(podstage_proto::api::SessionKind::Library)
    );
    // It ends at hello as a play start does, and stops the same way.
    assert_eq!(s.streamer_requests(0), ["hello"]);
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    assert!(state::load(&s.ctx, &sid("stream-a")).unwrap().is_none());

    // The login of a sandbox without Steam meets steam_off.
    let s = scene(41800);
    s.runs();
    let e = lifecycle::login_on(
        &s.ctx,
        podstage_core::run::Caller::Local,
        &req("stream-a"),
        &Lines::default(),
        &s.host,
    )
    .unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::SteamOff]);
}

/// Whether a `shortcuts.vdf` lies below `home`.
fn shortcuts(home: &Path) -> bool {
    let mut stack: Vec<PathBuf> = vec![home.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| n == "shortcuts.vdf") {
                return true;
            }
        }
    }
    false
}

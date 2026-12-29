//! Starting the service on demand (`ensure_service`): the socket answers,
//! else the unit, else a detached `serve`; and a service that serves an
//! older build is restarted once. These tests prove the client's
//! behaviour; the restart's own rules (R-SVC-02) are covered by the core's
//! tests, so no id is named here.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use podstage_client::{ClientError, ensure_service_within};
use podstage_core::error::Result as CoreResult;
use podstage_core::run::{Cmd, Outcome, Runner, Stream};
use podstage_core::served;
use podstage_testkit::fixture_service::Running;
use podstage_testkit::{FakeRun, World};

/// A runner that records calls through a `FakeRun` and starts the fixture
/// service when the call named by `on` is made, as a started unit or a
/// spawned `podstage serve` would bind the socket.
struct StartsService {
    fake: FakeRun,
    socket: PathBuf,
    on: &'static str,
    started: Mutex<Option<Running>>,
    stay_down: AtomicBool,
}

impl StartsService {
    fn new(socket: PathBuf, on: &'static str) -> StartsService {
        StartsService {
            fake: FakeRun::new(),
            socket,
            on,
            started: Mutex::new(None),
            stay_down: AtomicBool::new(false),
        }
    }

    fn bind(&self) {
        if !self.stay_down.load(Ordering::SeqCst) {
            let running = Running::start(&self.socket, "one-sandbox").unwrap();
            *self.started.lock().unwrap() = Some(running);
        }
    }
}

impl Runner for StartsService {
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        let out = self.fake.run_lines(cmd, on_line);
        if self.on == "unit" && matches!(out, Outcome::Ran { status: 0, .. }) {
            self.bind();
        }
        out
    }

    fn spawn_detached(&self, cmd: &Cmd) -> CoreResult<u32> {
        let pid = self.fake.spawn_detached(cmd)?;
        if self.on == "spawn" {
            self.bind();
        }
        Ok(pid)
    }
}

fn argv(cmd: &Cmd) -> Vec<String> {
    std::iter::once(&cmd.program)
        .chain(cmd.args.iter())
        .map(|s| s.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn test_ensure_service_tries_unit_then_spawn() {
    let wait = Duration::from_millis(400);
    let binary = Path::new("/opt/podstage/bin/podstage");
    // Asked only when the socket answered at once; a service this call
    // started runs the unit's build.
    let asked = AtomicUsize::new(0);
    let fresh = || {
        asked.fetch_add(1, Ordering::SeqCst);
        false
    };

    // Already answering: nothing is started.
    let world = World::new();
    let paths = world.paths();
    let up = Running::start(&paths.api_socket(), "one-sandbox").unwrap();
    let run = StartsService::new(paths.api_socket(), "unit");
    ensure_service_within(&paths, &run, binary, &fresh, wait).unwrap();
    assert!(run.fake.calls().is_empty());
    assert_eq!(asked.swap(0, Ordering::SeqCst), 1);
    drop(up);

    // The unit starts and the socket answers: no spawn.
    let world = World::new();
    let paths = world.paths();
    let unit = paths.unit_name();
    let run = StartsService::new(paths.api_socket(), "unit");
    run.fake
        .on("systemctl", ["--user", "start", unit.as_str()])
        .ran(0, "", "");
    ensure_service_within(&paths, &run, binary, &fresh, wait).unwrap();
    let calls: Vec<_> = run.fake.calls().iter().map(argv).collect();
    assert_eq!(calls, [["systemctl", "--user", "start", unit.as_str()]]);

    // The unit fails: `podstage serve` is spawned from the given binary.
    let world = World::new();
    let paths = world.paths();
    let unit = paths.unit_name();
    let run = StartsService::new(paths.api_socket(), "spawn");
    run.fake
        .on("systemctl", ["--user", "start", unit.as_str()])
        .ran(5, "", "Unit not found.");
    run.fake.on(binary, ["serve"]).spawns(4242);
    ensure_service_within(&paths, &run, binary, &fresh, wait).unwrap();
    let calls: Vec<_> = run.fake.calls().iter().map(argv).collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1], [binary.to_str().unwrap(), "serve"]);

    // No systemctl at all: the same.
    let world = World::new();
    let paths = world.paths();
    let run = StartsService::new(paths.api_socket(), "spawn");
    run.fake.on("systemctl", [""; 0]).not_found();
    run.fake.on(binary, ["serve"]).spawns(1);
    ensure_service_within(&paths, &run, binary, &fresh, wait).unwrap();

    // The unit started (exit 0) but the socket never answers: Down after
    // the wait, and no second service is spawned beside the unit.
    let world = World::new();
    let paths = world.paths();
    let unit = paths.unit_name();
    let run = StartsService::new(paths.api_socket(), "unit");
    run.stay_down.store(true, Ordering::SeqCst);
    run.fake
        .on("systemctl", ["--user", "start", unit.as_str()])
        .ran(0, "", "");
    let err = ensure_service_within(&paths, &run, binary, &fresh, wait).unwrap_err();
    assert!(matches!(err, ClientError::Down(_)));
    assert_eq!(run.fake.calls().len(), 1);

    // systemctl gives no answer: the unit job is queued or activating. The
    // socket gets the wait and nothing is spawned, whether it comes up in
    // time or not.
    let world = World::new();
    let paths = world.paths();
    let unit = paths.unit_name();
    let run = StartsService::new(paths.api_socket(), "none");
    run.fake
        .on("systemctl", ["--user", "start", unit.as_str()])
        .no_answer();
    let socket = paths.api_socket();
    let late = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        Running::start(&socket, "one-sandbox").unwrap()
    });
    ensure_service_within(&paths, &run, binary, &fresh, Duration::from_secs(5)).unwrap();
    let _up = late.join().unwrap();
    assert_eq!(run.fake.calls().len(), 1);

    let world = World::new();
    let paths = world.paths();
    let unit = paths.unit_name();
    let run = StartsService::new(paths.api_socket(), "none");
    run.fake
        .on("systemctl", ["--user", "start", unit.as_str()])
        .no_answer();
    let err = ensure_service_within(&paths, &run, binary, &fresh, wait).unwrap_err();
    assert!(
        matches!(&err, ClientError::Down(why) if why.contains("systemctl")),
        "{err:?}"
    );
    assert_eq!(run.fake.calls().len(), 1);

    // The unit name and the socket come from the caller's paths: an instance
    // has its own.
    let world = World::new();
    let mut paths = world.paths();
    paths.instance = "dev".to_owned();
    let unit = paths.unit_name();
    assert_ne!(unit, World::new().paths().unit_name());
    let run = StartsService::new(paths.api_socket(), "unit");
    run.fake
        .on("systemctl", ["--user", "start", unit.as_str()])
        .ran(0, "", "");
    ensure_service_within(&paths, &run, binary, &fresh, wait).unwrap();
    let calls: Vec<_> = run.fake.calls().iter().map(argv).collect();
    assert_eq!(calls, [["systemctl", "--user", "start", unit.as_str()]]);

    // The spawn fails: Down at once, without the wait.
    let world = World::new();
    let paths = world.paths();
    let unit = paths.unit_name();
    let run = StartsService::new(paths.api_socket(), "none");
    run.fake
        .on("systemctl", ["--user", "start", unit.as_str()])
        .ran(1, "", "");
    run.fake.on(binary, ["serve"]).not_found();
    let started = std::time::Instant::now();
    let err =
        ensure_service_within(&paths, &run, binary, &fresh, Duration::from_secs(30)).unwrap_err();
    assert!(matches!(err, ClientError::Down(_)));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(run.fake.calls().len(), 2);

    // The spawn succeeds and the socket stays silent: Down after the wait.
    let world = World::new();
    let paths = world.paths();
    let unit = paths.unit_name();
    let run = StartsService::new(paths.api_socket(), "spawn");
    run.stay_down.store(true, Ordering::SeqCst);
    run.fake
        .on("systemctl", ["--user", "start", unit.as_str()])
        .ran(1, "", "");
    run.fake.on(binary, ["serve"]).spawns(7);
    let started = std::time::Instant::now();
    let err = ensure_service_within(&paths, &run, binary, &fresh, wait).unwrap_err();
    assert!(matches!(err, ClientError::Down(_)));
    assert!(started.elapsed() >= wait);
    assert_eq!(run.fake.calls().len(), 2);
    run.fake.assert_no_undeclared();
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

/// What `systemctl --user show` answers for the unit: its main process
/// `pid`, started from `exec`.
fn shows(exec: &Path, pid: u32) -> String {
    let exec = exec.display();
    format!("MainPID={pid}\nExecStart={{ path={exec} ; argv[]={exec} serve ; ignore_errors=no }}\n")
}

#[test]
fn test_ensure_service_restarts_a_stale_one_once() {
    let wait = Duration::from_millis(400);
    let world = World::new();
    let paths = world.paths();
    let binary = world.root().join("bin/podstage");
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(&binary, "build two").unwrap();
    // The unit's process 4242 serves an older build of the binary's file.
    let record = served::path(&paths);
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, r#"{"identity": "build one", "pid": 4242}"#).unwrap();
    // Asked outside the hold and under it, then the new process 4343,
    // whose record is not written yet.
    for _ in 0..2 {
        world
            .run()
            .on("systemctl", ["--user", "show"])
            .once()
            .ok(&shows(&binary, 4242));
    }
    world
        .run()
        .on("systemctl", ["--user", "show"])
        .ok(&shows(&binary, 4343));
    world.run().on("systemctl", ["--user", "restart"]).ok("");
    let up = Running::start(&paths.api_socket(), "one-sandbox").unwrap();
    let ctx = world.ctx();
    let restart = || served::restarted_for_client(&ctx, &binary);
    let restarts = || {
        world
            .run()
            .calls()
            .iter()
            .filter(|c| c.args.iter().any(|a| a == "restart"))
            .count()
    };
    // The socket answers at once: nothing is started, the unit restarts
    // once and the socket answers again.
    let run = FakeRun::new();
    ensure_service_within(&paths, &run, &binary, &restart, wait).unwrap();
    assert_eq!(restarts(), 1);
    // The next call finds a record that is not the running unit's: the
    // build it serves cannot be told, and it is left alone.
    ensure_service_within(&paths, &run, &binary, &restart, wait).unwrap();
    assert_eq!(restarts(), 1);
    assert!(run.calls().is_empty());

    // A restart after which the socket stays silent is Down after the
    // wait; nothing is started beside it.
    let up = Mutex::new(Some(up));
    let gone = || {
        drop(up.lock().unwrap().take());
        true
    };
    let err = ensure_service_within(&paths, &run, &binary, &gone, wait).unwrap_err();
    assert!(
        matches!(&err, ClientError::Down(why) if why.contains("restart")),
        "{err:?}"
    );
    assert!(run.calls().is_empty());
}

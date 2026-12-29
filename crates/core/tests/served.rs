//! The served-build record, and the restart of a service that serves an
//! older build: decided outside the service, held against jobs and
//! session locks. Every `systemctl` is the testkit's runner.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use podstage_core::locks;
use podstage_core::run::{Ctx, Outcome};
use podstage_core::served::{self, Restart, Served, Stale};
use podstage_proto::Sid;
use podstage_testkit::{World, covers};

const CGROUP_IN: &str =
    "0::/user.slice/user-1000.slice/user@1000.service/app.slice/podstage.service\n";
const CGROUP_OUT: &str =
    "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-term.scope\n";

/// The pid the fake user manager names as the unit's main process.
const MAIN: u32 = 4242;

struct Setup {
    world: World,
    launcher: PathBuf,
    proc: PathBuf,
}

fn setup() -> Setup {
    let world = World::new();
    let launcher = world.root().join("bin/podstage");
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    fs::write(&launcher, "build one").unwrap();
    let proc = world.root().join("proc");
    for (pid, cgroup) in [(100, CGROUP_IN), (200, CGROUP_OUT)] {
        let dir = proc.join(pid.to_string());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("cgroup"), cgroup).unwrap();
    }
    Setup {
        world,
        launcher,
        proc,
    }
}

/// What `systemctl --user show` answers for a unit whose main process is
/// `pid`, started from `exec`.
fn shows(w: &World, pid: u32, exec: &Path) {
    let exec = exec.display();
    w.run().on("systemctl", ["--user", "show"]).ok(&format!(
        "MainPID={pid}\nExecStart={{ path={exec} ; argv[]={exec} serve ; ignore_errors=no ; \
         start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }}\n"
    ));
}

fn write_record(w: &World, text: &str) {
    let path = served::path(&w.paths());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A record of another build of the launcher's file, by the main process.
fn stale_record(w: &World, pid: u32) {
    write_record(
        w,
        &format!(r#"{{"identity": "an older build", "pid": {pid}}}"#),
    );
}

/// A unit that serves an older build of `s.launcher`, and a restart that
/// succeeds.
fn stale(s: &Setup) {
    shows(&s.world, MAIN, &s.launcher);
    stale_record(&s.world, MAIN);
    s.world.run().on("systemctl", ["--user", "restart"]).ok("");
}

fn restarts(w: &World) -> usize {
    w.run()
        .calls()
        .iter()
        .filter(|c| c.args.iter().any(|a| a == "restart"))
        .count()
}

fn jobs_file(w: &World) -> PathBuf {
    w.paths().data_dir.join("runtime/jobs.lock")
}

/// A context for the locks of `w` only: its files, no fake runner (a
/// runner answer that holds the world's own context would never drop).
fn lock_ctx(w: &World) -> Ctx {
    Ctx::system(w.paths())
}

#[test]
fn test_served_record_is_written_by_the_units_own_process_only() {
    covers!("F-SVC-03", "T-SVC-03");
    let s = setup();
    let ctx = s.world.ctx();
    // A foreground serve (not in the unit's cgroup) records nothing.
    assert!(!served::record(&ctx, &s.launcher, 200, &s.proc));
    assert!(!served::path(&ctx.paths).exists());
    assert!(
        !served::record(&ctx, &s.launcher, 999, &s.proc),
        "no such process"
    );
    // The unit's process does, with its pid and the launcher's build.
    assert!(served::record(&ctx, &s.launcher, 100, &s.proc));
    let record: Served =
        serde_json::from_slice(&fs::read(served::path(&ctx.paths)).unwrap()).unwrap();
    assert_eq!(record.pid, Some(100));
    assert_eq!(record.identity, served::identity(&s.launcher));
    assert!(record.identity.is_some());
}

#[test]
fn test_each_instance_unit_has_its_own_record() {
    // The unit name carries the instance, so does its record: a second
    // instance on the same data folder never overwrites the first one's.
    covers!("F-SVC-03");
    let w = World::new();
    let plain = w.paths();
    let mut dev = w.paths();
    dev.instance = "dev".to_owned();
    let (a, b) = (served::path(&plain), served::path(&dev));
    assert_eq!(a.file_name().unwrap(), "served.json");
    assert_eq!(b.file_name().unwrap(), "served-dev.json");
    assert_eq!(a.parent(), b.parent());
}

#[test]
fn test_one_build_through_a_link() {
    covers!("F-SVC-03", "T-SVC-03");
    let s = setup();
    let link = s.world.root().join("podstage-link");
    std::os::unix::fs::symlink(&s.launcher, &link).unwrap();
    assert_eq!(served::identity(&link), served::identity(&s.launcher));
    assert_eq!(served::identity(Path::new("/nonexistent/podstage")), None);
    // An update in place changes the build; the path stays.
    let before = served::identity(&s.launcher);
    fs::write(&s.launcher, "build two, longer").unwrap();
    assert_ne!(served::identity(&s.launcher), before);
}

#[test]
fn test_a_failed_write_is_not_reported_as_written() {
    covers!("F-SVC-03");
    let s = setup();
    let ctx = s.world.ctx();
    // `runtime` is a file: the record cannot be written.
    fs::create_dir_all(&ctx.paths.data_dir).unwrap();
    fs::write(ctx.paths.data_dir.join("runtime"), "x").unwrap();
    assert!(!served::record(&ctx, &s.launcher, 100, &s.proc));
    assert!(!served::path(&ctx.paths).exists());
}

#[test]
fn test_restart_waits_for_sessions_and_jobs() {
    covers!("R-SVC-02", "T-SVC-03", "T-SVC-04");
    let s = setup();
    stale(&s);
    let ctx = s.world.ctx();
    let locks_of = lock_ctx(&s.world);
    assert_eq!(served::is_stale(&ctx, &s.launcher), Stale::Yes);

    // A start or stop of a sandbox holds its session lock: deferred. A
    // sandbox no config names is seen too, and so is the runtime session.
    for name in ["stream-a", "stream-c"] {
        let sid = Sid::parse(name).unwrap();
        let held = locks::sandbox(&locks_of, &sid, Duration::ZERO).unwrap();
        let answer = served::restart_if_stale(&ctx, &s.launcher).unwrap();
        assert!(matches!(answer, Restart::Deferred(_)), "{answer:?}");
        drop(held);
    }
    let held = locks::sandbox(&locks_of, &Sid::RUNTIME, Duration::ZERO).unwrap();
    let answer = served::restart_if_stale(&ctx, &s.launcher).unwrap();
    assert!(matches!(answer, Restart::Deferred(_)), "{answer:?}");
    drop(held);

    // A job of the service holds the jobs lock: deferred.
    let job = locks::jobs_shared(&locks_of);
    let answer = served::restart_if_stale(&ctx, &s.launcher).unwrap();
    assert!(matches!(answer, Restart::Deferred(_)), "{answer:?}");
    drop(job);
    assert_eq!(restarts(&s.world), 0);

    // Nothing runs: the restart, and a job that asks for the lock while
    // it runs waits until it answered.
    let s = setup();
    shows(&s.world, MAIN, &s.launcher);
    stale_record(&s.world, MAIN);
    let locks_of = lock_ctx(&s.world);
    let began = Arc::new(AtomicBool::new(false));
    let during = Arc::new(AtomicBool::new(true));
    let job: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
    {
        let (began, during, job) = (began.clone(), during.clone(), job.clone());
        s.world
            .run()
            .on("systemctl", ["--user", "restart"])
            .answer_with(move |_| {
                let (ctx, began_now) = (locks_of.clone(), began.clone());
                *job.lock().unwrap() = Some(thread::spawn(move || {
                    let _held = locks::jobs_shared(&ctx);
                    began_now.store(true, Ordering::SeqCst);
                }));
                thread::sleep(Duration::from_millis(300));
                during.store(began.load(Ordering::SeqCst), Ordering::SeqCst);
                Outcome::Ran {
                    status: 0,
                    out: String::new(),
                    err: String::new(),
                    truncated: false,
                }
            });
    }
    let ctx = s.world.ctx();
    assert_eq!(
        served::restart_if_stale(&ctx, &s.launcher).unwrap(),
        Restart::Restarted
    );
    assert_eq!(restarts(&s.world), 1);
    assert!(
        !during.load(Ordering::SeqCst),
        "a job began while the restart ran"
    );
    job.lock().unwrap().take().unwrap().join().unwrap();
    assert!(
        began.load(Ordering::SeqCst),
        "the job began after the restart"
    );
    let unit = ctx.paths.unit_name();
    assert!(
        s.world
            .run()
            .calls()
            .iter()
            .any(|c| c.display() == format!("systemctl --user restart {unit}"))
    );
}

/// One way to set a world up, named for the failure message.
type Arrange = Box<dyn Fn(&Setup)>;

#[test]
fn test_unknown_staleness_never_restarts() {
    covers!("R-SVC-02");
    let main = MAIN.to_string();
    let cases: Vec<(&str, Arrange)> = vec![
        (
            "no record",
            Box::new(|s| shows(&s.world, MAIN, &s.launcher)),
        ),
        (
            "a cut record",
            Box::new(|s| {
                shows(&s.world, MAIN, &s.launcher);
                write_record(&s.world, r#"{"identity": "an older"#);
            }),
        ),
        (
            "a folder in the record's place",
            Box::new(|s| {
                shows(&s.world, MAIN, &s.launcher);
                fs::create_dir_all(served::path(&s.world.paths())).unwrap();
            }),
        ),
        (
            "a record of another process",
            Box::new(|s| {
                shows(&s.world, MAIN, &s.launcher);
                stale_record(&s.world, 1111);
            }),
        ),
        (
            "a record without a build",
            Box::new(|s| {
                shows(&s.world, MAIN, &s.launcher);
                write_record(&s.world, &format!(r#"{{"identity": null, "pid": {MAIN}}}"#));
            }),
        ),
        (
            "a launcher that cannot be read",
            Box::new(|s| {
                shows(&s.world, MAIN, &s.launcher);
                stale_record(&s.world, MAIN);
                fs::remove_file(&s.launcher).unwrap();
            }),
        ),
        (
            "systemctl gives no answer",
            Box::new(|s| {
                stale_record(&s.world, MAIN);
                s.world
                    .run()
                    .on("systemctl", ["--user", "show"])
                    .no_answer();
            }),
        ),
        (
            "no systemctl",
            Box::new(|s| {
                stale_record(&s.world, MAIN);
                s.world.run().on("systemctl", [""; 0]).not_found();
            }),
        ),
        (
            "systemctl fails",
            Box::new(|s| {
                stale_record(&s.world, MAIN);
                s.world.run().on("systemctl", ["--user", "show"]).ran(
                    1,
                    "",
                    "Failed to connect to bus",
                );
            }),
        ),
        (
            "no main pid in the answer",
            Box::new(|s| {
                stale_record(&s.world, MAIN);
                s.world
                    .run()
                    .on("systemctl", ["--user", "show"])
                    .ok("ExecStart=\n");
            }),
        ),
        (
            "no start command in the answer",
            Box::new(move |s| {
                stale_record(&s.world, MAIN);
                s.world
                    .run()
                    .on("systemctl", ["--user", "show"])
                    .ok(&format!("MainPID={main}\n"));
            }),
        ),
    ];
    for (case, given) in cases {
        let s = setup();
        given(&s);
        s.world.run().on("systemctl", ["--user", "restart"]).ok("");
        let ctx = s.world.ctx();
        let stale = served::is_stale(&ctx, &s.launcher);
        assert!(matches!(stale, Stale::Unknown(_)), "{case}: {stale:?}");
        let answer = served::restart_if_stale(&ctx, &s.launcher).unwrap();
        assert!(matches!(answer, Restart::Unknown(_)), "{case}: {answer:?}");
        assert_eq!(restarts(&s.world), 0, "{case}");
        // Unknown takes no hold either: the jobs lock file was never made.
        assert!(!jobs_file(&s.world).exists(), "{case}");
    }
}

#[test]
fn test_fresh_service_is_left_alone() {
    covers!("R-SVC-02");
    // The unit's process serves the launcher's build, named through a link.
    let s = setup();
    let link = s.world.root().join("Applications/podstage");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&s.launcher, &link).unwrap();
    shows(&s.world, MAIN, &link);
    let identity = served::identity(&s.launcher).unwrap();
    write_record(
        &s.world,
        &serde_json::json!({"identity": identity, "pid": MAIN}).to_string(),
    );
    let ctx = s.world.ctx();
    assert_eq!(served::is_stale(&ctx, &s.launcher), Stale::No);
    assert_eq!(
        served::restart_if_stale(&ctx, &s.launcher).unwrap(),
        Restart::Fresh
    );

    // No unit process runs: its next start runs the launcher's build.
    let s = setup();
    shows(&s.world, 0, &s.launcher);
    stale_record(&s.world, MAIN);
    let ctx = s.world.ctx();
    assert_eq!(served::is_stale(&ctx, &s.launcher), Stale::No);

    // The unit starts another file: a restart would start that one again,
    // never this launcher's build, and each caller would restart it anew.
    let s = setup();
    let other = s.world.root().join("other/podstage");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "another install").unwrap();
    shows(&s.world, MAIN, &other);
    stale_record(&s.world, MAIN);
    let ctx = s.world.ctx();
    assert_eq!(served::is_stale(&ctx, &s.launcher), Stale::No);
    assert_eq!(
        served::restart_if_stale(&ctx, &s.launcher).unwrap(),
        Restart::Fresh
    );
    assert_eq!(restarts(&s.world), 0);
    assert!(!jobs_file(&s.world).exists());
}

#[test]
fn test_a_service_restarted_meanwhile_is_not_restarted_again() {
    // The re-check under the jobs lock: between the first look and the
    // hold another caller restarted the unit, and its new process wrote a
    // record of the launcher's build. Without the re-check this caller
    // would restart the fresh service once more.
    covers!("R-SVC-02");
    let s = setup();
    stale_record(&s.world, MAIN);
    s.world.run().on("systemctl", ["--user", "restart"]).ok("");
    let (paths, launcher) = (s.world.paths(), s.launcher.clone());
    let identity = served::identity(&s.launcher).unwrap();
    let shown = Arc::new(Mutex::new(0u32));
    let count = shown.clone();
    s.world
        .run()
        .on("systemctl", ["--user", "show"])
        .answer_with(move |_| {
            let mut n = count.lock().unwrap();
            *n += 1;
            let pid = if *n == 1 { MAIN } else { MAIN + 1 };
            if *n == 2 {
                let record = serde_json::json!({"identity": identity, "pid": pid});
                fs::write(served::path(&paths), record.to_string()).unwrap();
            }
            let exec = launcher.display();
            Outcome::Ran {
                status: 0,
                out: format!(
                    "MainPID={pid}\nExecStart={{ path={exec} ; argv[]={exec} serve ; \
                     ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; \
                     code=(null) ; status=0/0 }}\n"
                ),
                err: String::new(),
                truncated: false,
            }
        });
    let ctx = s.world.ctx();
    assert_eq!(
        served::restart_if_stale(&ctx, &s.launcher).unwrap(),
        Restart::Fresh
    );
    assert_eq!(*shown.lock().unwrap(), 2, "asked again under the hold");
    assert_eq!(restarts(&s.world), 0);
}

#[test]
fn test_the_service_never_restarts_itself() {
    covers!("R-SVC-02");
    // Asked by the unit's own process (a settings change through the API
    // syncs the unit): the restart would end the call that asked for it.
    let s = setup();
    let own = std::process::id();
    shows(&s.world, own, &s.launcher);
    stale_record(&s.world, own);
    s.world.run().on("systemctl", ["--user", "restart"]).ok("");
    let ctx = s.world.ctx();
    assert_eq!(served::is_stale(&ctx, &s.launcher), Stale::Yes);
    let answer = served::restart_if_stale(&ctx, &s.launcher).unwrap();
    assert!(matches!(answer, Restart::Deferred(_)), "{answer:?}");
    assert_eq!(restarts(&s.world), 0);
}

#[test]
fn test_a_failed_restart_is_its_error() {
    covers!("R-SVC-02");
    let s = setup();
    shows(&s.world, MAIN, &s.launcher);
    stale_record(&s.world, MAIN);
    s.world
        .run()
        .on("systemctl", ["--user", "restart"])
        .ran(1, "", "Job failed");
    let ctx = s.world.ctx();
    let err = served::restart_if_stale(&ctx, &s.launcher).unwrap_err();
    assert_eq!(err.code, podstage_proto::Code::UnitFailed, "{err}");
    // The hold went with the answer.
    assert!(!locks::jobs_busy(&lock_ctx(&s.world)));
}

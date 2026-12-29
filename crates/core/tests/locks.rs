//! Locks: flock on a fresh open per acquire, thread marks, wait budgets,
//! the 0.10 lock file. Tests that need a second process re-run this test
//! binary as a lock holder (`lock_helper_process`) or run `python3`, which
//! locks the way 0.10 does.

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::locks::{self, Mode};
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;

const ZERO: Duration = Duration::ZERO;
const HELPER_ENV: &str = "PODSTAGE_TEST_LOCK_HELPER";

fn ctx(root: &Path) -> Ctx {
    Ctx::system(Paths::under(root))
}

fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

fn runtime_dir(ctx: &Ctx) -> PathBuf {
    ctx.paths.data_dir.join("runtime")
}

/// Takes a lock in this process as the helper of another test; run only
/// that way, and a no-op without its variable. The spec lines: data root,
/// `hold` or `try`, the lock (`sandbox:<sid>`, `global:shared`,
/// `global:exclusive`), the ready file. `hold` keeps the lock until stdin
/// closes; `try` exits 0 when the lock was free and 3 when it was busy.
#[test]
#[ignore = "a helper process of the lock tests"]
fn lock_helper_process() {
    let Some(spec) = std::env::var_os(HELPER_ENV) else {
        return;
    };
    let spec = spec.into_string().unwrap();
    let lines: Vec<&str> = spec.lines().collect();
    let [root, action, lock, ready] = lines[..] else {
        panic!("bad helper spec {spec:?}");
    };
    let ctx = ctx(Path::new(root));
    let taken: Result<Box<dyn std::any::Any>, _> = match lock.split_once(':') {
        Some(("sandbox", name)) => locks::sandbox(&ctx, &sid(name), ZERO).map(|g| Box::new(g) as _),
        Some(("global", "shared")) => {
            locks::global(&ctx, Mode::Shared, ZERO).map(|g| Box::new(g) as _)
        }
        Some(("global", "exclusive")) => {
            locks::global(&ctx, Mode::Exclusive, ZERO).map(|g| Box::new(g) as _)
        }
        _ => panic!("bad lock {lock:?}"),
    };
    match (action, taken) {
        ("try", Ok(_)) => std::process::exit(0),
        ("try", Err(e)) if e.code == Code::Busy => std::process::exit(3),
        ("hold", Ok(guard)) => {
            fs::write(ready, "held").unwrap();
            let mut rest = String::new();
            let _ = std::io::stdin().read_line(&mut rest);
            drop(guard);
            std::process::exit(0);
        }
        (_, other) => panic!("helper {action} {lock}: {:?}", other.err()),
    }
}

/// A lock held by a second process running [`lock_helper_process`].
struct Holder {
    child: Child,
}

fn helper(root: &Path, action: &str, lock: &str, ready: &Path) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "lock_helper_process",
        "--include-ignored",
        "--nocapture",
        "--test-threads",
        "1",
    ])
    .env(
        HELPER_ENV,
        format!("{}\n{action}\n{lock}\n{}", root.display(), ready.display()),
    )
    .stdout(Stdio::null());
    cmd
}

impl Holder {
    fn start(root: &Path, lock: &str) -> Holder {
        let ready = root.join(format!("ready-{}", lock.replace(':', "-")));
        let _ = fs::remove_file(&ready);
        let child = helper(root, "hold", lock, &ready)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = podstage_testkit::wait::deadline();
        while !ready.exists() {
            assert!(Instant::now() < deadline, "helper never took {lock}");
            thread::sleep(Duration::from_millis(10));
        }
        Holder { child }
    }

    fn release(mut self) {
        drop(self.child.stdin.take());
        assert!(self.child.wait().unwrap().success());
    }
}

/// True when a second process found `lock` free.
fn free_in_another_process(root: &Path, lock: &str) -> bool {
    let status = helper(root, "try", lock, &root.join("unused"))
        .status()
        .unwrap();
    match status.code() {
        Some(0) => true,
        Some(3) => false,
        other => panic!("helper try {lock}: {other:?}"),
    }
}

#[test]
fn test_two_sids_lock_in_parallel() {
    covers!("F-LCK-01", "R-LCK-01");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let (a, b, c) = (sid("stream-a"), sid("stream-b"), sid("stream-c"));

    let holder = Holder::start(dir.path(), "sandbox:stream-b");
    let guard_a = locks::sandbox(&ctx, &a, ZERO).expect("stream-a beside a held stream-b");
    assert!(locks::sandbox_busy(&ctx, &a));
    assert!(locks::sandbox_busy(&ctx, &b));
    assert!(!locks::sandbox_busy(&ctx, &c));

    // A third sandbox in a second thread while both are held.
    thread::scope(|s| {
        s.spawn(|| {
            let _guard_c = locks::sandbox(&ctx, &c, ZERO).expect("stream-c in a second thread");
            assert!(locks::held_here(Some(&c)));
            assert!(!locks::held_here(Some(&a)));
            assert!(locks::sandbox_busy(&ctx, &c));
        });
    });

    let err = locks::sandbox(&ctx, &b, ZERO).unwrap_err();
    assert_eq!(err.code, Code::Busy);
    assert_eq!(err.extra["lock"], "sandbox");
    assert_eq!(err.extra["sandbox"], "stream-b");

    drop(guard_a);
    holder.release();
    for s in [&a, &b, &c] {
        assert!(!locks::sandbox_busy(&ctx, s), "{s}");
    }
}

#[test]
fn test_second_lock_of_a_sid_in_one_thread_is_refused() {
    covers!("R-LCK-01");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let (a, b) = (sid("stream-a"), sid("stream-b"));
    assert!(!locks::held_here(None));

    let guard = locks::sandbox(&ctx, &a, locks::SESSION_WAIT).unwrap();
    assert!(locks::held_here(Some(&a)));
    assert!(locks::held_here(None));
    assert!(!locks::held_here(Some(&b)));

    assert_eq!(locks::global_held_here(), Some(Mode::Shared));

    // Refused at once: the holder is this thread, waiting cannot help.
    // Waited, it would take the whole SESSION_WAIT of 500 ms.
    let t = Instant::now();
    let err = locks::sandbox(&ctx, &a, locks::SESSION_WAIT).unwrap_err();
    assert_eq!(err.code, Code::Busy);
    assert!(
        t.elapsed() < Duration::from_millis(400),
        "{:?}",
        t.elapsed()
    );
    let t = Instant::now();
    let err = locks::global(&ctx, Mode::Exclusive, locks::SESSION_WAIT).unwrap_err();
    assert_eq!(err.code, Code::Busy);
    assert!(
        t.elapsed() < Duration::from_millis(400),
        "{:?}",
        t.elapsed()
    );

    // Another sandbox and a shared global hold in the same thread are fine.
    let guard_b = locks::sandbox(&ctx, &b, ZERO).unwrap();
    let shared = locks::global(&ctx, Mode::Shared, ZERO).unwrap();
    drop(shared);
    drop(guard_b);
    assert!(!locks::held_here(Some(&b)));
    assert!(locks::held_here(Some(&a)));
    drop(guard);
    assert!(!locks::held_here(Some(&a)));
    assert!(!locks::held_here(None));
    assert_eq!(locks::global_held_here(), None);

    let _again = locks::sandbox(&ctx, &a, ZERO).expect("free again after the drop");
}

#[test]
fn test_global_exclusive_waits_for_shared_holders_and_blocks_new_ones() {
    covers!("F-LCK-01");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());

    // A session lock in another process holds the global lock shared.
    let holder = Holder::start(dir.path(), "sandbox:stream-a");
    let wait = Duration::from_millis(300);
    let t = Instant::now();
    let err = locks::global(&ctx, Mode::Exclusive, wait).unwrap_err();
    assert!(t.elapsed() >= wait, "{:?}", t.elapsed());
    assert_eq!(err.code, Code::Busy);
    assert_eq!(err.extra["lock"], "global");
    // Shared holders do not exclude each other.
    drop(locks::global(&ctx, Mode::Shared, ZERO).unwrap());
    drop(locks::sandbox(&ctx, &sid("stream-b"), ZERO).unwrap());

    // The exclusive request gets the lock once the holder lets go. `t`
    // comes first: the release is at least 300 ms after it.
    let t = Instant::now();
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        holder.release();
    });
    let exclusive = locks::global(&ctx, Mode::Exclusive, Duration::from_secs(10)).unwrap();
    assert!(
        t.elapsed() >= Duration::from_millis(300),
        "{:?}",
        t.elapsed()
    );
    releaser.join().unwrap();
    assert!(locks::held_here(None));
    assert_eq!(locks::global_held_here(), Some(Mode::Exclusive));

    // While it is held, no new session lock is admitted, here or elsewhere.
    thread::scope(|s| {
        s.spawn(|| {
            let err =
                locks::sandbox(&ctx, &sid("stream-b"), Duration::from_millis(200)).unwrap_err();
            assert_eq!(err.code, Code::Busy);
            assert_eq!(err.extra["lock"], "global");
            assert!(locks::global(&ctx, Mode::Shared, ZERO).is_err());
        });
    });
    assert!(!free_in_another_process(dir.path(), "sandbox:stream-b"));
    assert!(!free_in_another_process(dir.path(), "global:shared"));

    drop(exclusive);
    assert!(free_in_another_process(dir.path(), "sandbox:stream-b"));
    assert!(free_in_another_process(dir.path(), "global:exclusive"));
}

#[test]
fn test_lock_files_are_never_removed() {
    covers!("R-LCK-01", "F-LCK-02");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let a = sid("stream-a");
    let rt = runtime_dir(&ctx);

    // Probes create nothing when no lock file exists.
    assert!(!locks::sandbox_busy(&ctx, &a));
    assert!(!locks::jobs_busy(&ctx));
    assert!(!rt.exists());

    let file = dir.path().join("config").join("podstage.toml.lock");
    let take_all = || {
        drop(locks::global(&ctx, Mode::Shared, ZERO).unwrap());
        drop(locks::global(&ctx, Mode::Exclusive, ZERO).unwrap());
        drop(locks::sandbox(&ctx, &a, ZERO).unwrap());
        drop(locks::admission(&ctx, ZERO).unwrap());
        drop(locks::jobs_shared(&ctx));
        drop(locks::file_lock(&file, ZERO).unwrap());
    };
    let files = [
        rt.join("session.lock"),
        rt.join("locks").join("stream-a.lock"),
        rt.join("admission.lock"),
        rt.join("jobs.lock"),
        file.clone(),
    ];
    take_all();
    let inodes: Vec<u64> = files
        .iter()
        .map(|f| {
            fs::metadata(f)
                .unwrap_or_else(|e| panic!("{f:?}: {e}"))
                .ino()
        })
        .collect();
    take_all();
    assert!(!locks::sandbox_busy(&ctx, &a));
    assert!(!locks::jobs_busy(&ctx));
    for (f, ino) in files.iter().zip(inodes) {
        assert_eq!(fs::metadata(f).unwrap().ino(), ino, "{f:?} was replaced");
    }
}

#[test]
fn test_busy_after_wait() {
    covers!("F-LCK-03", "R-LCK-02");
    assert_eq!(locks::SESSION_WAIT, Duration::from_millis(500));
    assert_eq!(locks::POLL, Duration::from_millis(100));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config").join("podstage.toml.lock");

    let held = locks::file_lock(&path, ZERO).unwrap();
    assert_eq!(held.path(), path);
    // A file lock has no thread mark: the second open waits like any other.
    let wait = Duration::from_millis(300);
    let t = Instant::now();
    let err = locks::file_lock(&path, wait).unwrap_err();
    let took = t.elapsed();
    assert!(took >= wait && took < wait * 4, "{took:?}");
    assert_eq!(err.code, Code::Busy);
    assert_eq!(err.extra["lock"], "file");
    assert_eq!(err.extra["path"], path.to_str().unwrap());

    // No wait: refused before a single poll pause could pass.
    let t = Instant::now();
    assert_eq!(locks::file_lock(&path, ZERO).unwrap_err().code, Code::Busy);
    assert!(t.elapsed() < locks::POLL, "{:?}", t.elapsed());

    // Freed within the wait: taken.
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        drop(held);
    });
    locks::file_lock(&path, Duration::from_secs(5)).unwrap();
    releaser.join().unwrap();
}

#[test]
fn test_a_busy_probe_does_not_refuse_a_lock_taken_with_the_session_wait() {
    covers!("R-LCK-02");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let a = sid("stream-a");
    let stop = AtomicBool::new(false);
    thread::scope(|s| {
        s.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                locks::sandbox_busy(&ctx, &a);
                thread::sleep(Duration::from_millis(1));
            }
        });
        for _ in 0..20 {
            let guard = locks::sandbox(&ctx, &a, locks::SESSION_WAIT);
            assert!(guard.is_ok(), "{:?}", guard.err());
        }
        stop.store(true, Ordering::Relaxed);
    });
}

#[test]
fn test_a_released_lock_is_free_at_once_while_programs_start() {
    covers!("R-LCK-01");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let a = sid("stream-a");
    let file = dir.path().join("prefix.lock");
    let stop = AtomicBool::new(false);
    // Each started program holds copies of the open lock files until it
    // runs; a release by close alone would leave the lock held meanwhile.
    let refused = thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let _ = Command::new("true").status();
                }
            });
        }
        let refused = (0..1000)
            .filter(|_| {
                locks::sandbox(&ctx, &a, ZERO).is_err()
                    || locks::file_lock(&file, ZERO).is_err()
                    || locks::sandbox_busy(&ctx, &a)
            })
            .count();
        stop.store(true, Ordering::Relaxed);
        refused
    });
    assert_eq!(refused, 0);
}

#[test]
fn test_locks_nest_in_the_documented_order() {
    covers!("R-LCK-03");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let a = sid("stream-a");

    // Global (shared, through the session lock), session, admission,
    // prefix, config file.
    let session = locks::sandbox(&ctx, &a, locks::SESSION_WAIT).unwrap();
    let admission = locks::admission(&ctx, locks::SESSION_WAIT).unwrap();
    let prefix = locks::file_lock(&ctx.paths.locks_dir().join("prefix.lock"), ZERO).unwrap();
    let config = locks::file_lock(&ctx.paths.config_dir.join("podstage.toml.lock"), ZERO).unwrap();
    assert!(locks::held_here(None) && locks::held_here(Some(&a)));
    drop((config, prefix, admission, session));

    // Global exclusive is outermost: a session lock inside it would wait
    // for its own thread and is refused at once; the inner locks are free.
    let global = locks::global(&ctx, Mode::Exclusive, ZERO).unwrap();
    assert_eq!(locks::global_held_here(), Some(Mode::Exclusive));
    let t = Instant::now();
    assert_eq!(
        locks::sandbox(&ctx, &a, locks::SESSION_WAIT)
            .unwrap_err()
            .code,
        Code::Busy
    );
    assert!(
        t.elapsed() < Duration::from_millis(400),
        "{:?}",
        t.elapsed()
    );
    let admission = locks::admission(&ctx, ZERO).unwrap();
    let prefix = locks::file_lock(&ctx.paths.locks_dir().join("prefix.lock"), ZERO).unwrap();
    drop((prefix, admission, global));
    assert!(!locks::held_here(None));
}

#[test]
fn test_product_paths_take_locks_in_the_documented_order() {
    covers!("R-LCK-03");
    // Every wait for a ranked lock checks the order in a build with
    // failpoints, as every test binary of the workspace is: each test that
    // runs a start, a stop, a switch, a prefix delete, a settings switch or
    // a save command checks it. Here the check itself.
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let config = ctx.paths.config_dir.join("podstage.toml.lock");
    let wait = Duration::from_secs(1);
    // A switch: global exclusive, a prefix lock, the config file.
    let global = locks::global(&ctx, Mode::Exclusive, wait).unwrap();
    let prefix = podstage_core::prefix::lock::take(&ctx, &dir.path().join("prefix")).unwrap();
    let file = locks::file_lock_ranked(&config, wait, locks::Rank::ConfigFile).unwrap();
    drop((file, prefix, global));
    // A wait for the global lock under the config file's lock panics; a
    // try without a wait passes.
    let (c, cfg) = (ctx.clone(), config.clone());
    let caught = thread::spawn(move || {
        let _file = locks::file_lock_ranked(&cfg, wait, locks::Rank::ConfigFile).unwrap();
        drop(locks::global(&c, Mode::Shared, ZERO).unwrap());
        let _ = locks::global(&c, Mode::Shared, wait);
    })
    .join()
    .unwrap_err();
    let said = caught.downcast::<String>().unwrap();
    assert!(said.contains("lock order"), "{said}");
    // Nothing waits under the lease lock.
    let c = ctx.clone();
    let caught = thread::spawn(move || {
        let _lease = locks::file_lock_ranked(&cfg_lease(&c), wait, locks::Rank::Leaf).unwrap();
        let _ = locks::file_lock_ranked(&config, wait, locks::Rank::ConfigFile);
    })
    .join();
    assert!(caught.is_err());
    // The ranks a thread held are gone with its guards.
    let _again = locks::global(&ctx, Mode::Exclusive, wait).unwrap();
}

fn cfg_lease(ctx: &Ctx) -> PathBuf {
    runtime_dir(ctx).join("lease.lock")
}

#[test]
fn test_a_probe_that_cannot_tell_reads_busy() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let a = sid("stream-a");
    let rt = runtime_dir(&ctx);
    let sandbox_file = rt.join("locks").join("stream-a.lock");
    let jobs_file = rt.join("jobs.lock");

    // A missing lock file is free, also with its folder in place, and the
    // probe does not create it.
    fs::create_dir_all(rt.join("locks")).unwrap();
    assert!(!locks::sandbox_busy(&ctx, &a));
    assert!(!locks::jobs_busy(&ctx));
    assert!(!sandbox_file.exists() && !jobs_file.exists());

    // A lock path that cannot be opened is no proof that nobody holds it.
    fs::create_dir(&sandbox_file).unwrap();
    fs::create_dir(&jobs_file).unwrap();
    assert!(locks::sandbox_busy(&ctx, &a));
    assert!(locks::jobs_busy(&ctx));
}

#[test]
fn test_jobs_hold_shared_and_the_probe_sees_them() {
    covers!("F-LCK-02");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let first = locks::jobs_shared(&ctx);
    let second = locks::jobs_shared(&ctx);
    assert!(locks::jobs_busy(&ctx));
    drop(first);
    assert!(locks::jobs_busy(&ctx));
    drop(second);
    assert!(!locks::jobs_busy(&ctx));
}

/// Runs 0.10's way of taking the session lock: `fcntl.flock` on a file
/// opened with mode "a". `hold` prints `held` and keeps it until stdin
/// closes; `try` prints `got` or `busy`.
fn python_flock(path: &Path, action: &str) -> Child {
    const SCRIPT: &str = r#"
import fcntl, sys
f = open(sys.argv[1], 'a')
if sys.argv[2] == 'hold':
    fcntl.flock(f, fcntl.LOCK_EX)
    print('held', flush=True)
    sys.stdin.read()
else:
    try:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        print('got')
    except BlockingIOError:
        print('busy')
"#;
    Command::new("python3")
        .args(["-I", "-c", SCRIPT])
        .arg(path)
        .arg(action)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("python3 runs the 0.10 lock holder; it is part of the development image")
}

fn python_try(path: &Path) -> String {
    let out = python_flock(path, "try").wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn test_global_lock_excludes_a_holder_of_the_0_10_lock_file() {
    covers!("F-LCK-01", "R-LCK-01");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let a = sid("stream-a");
    let old = ctx.paths.data_dir.join("runtime").join("session.lock");
    fs::create_dir_all(old.parent().unwrap()).unwrap();

    // 0.10 holds its session lock: nothing of ours is admitted.
    let mut holder = python_flock(&old, "hold");
    let mut line = String::new();
    BufReader::new(holder.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "held");
    for mode in [Mode::Shared, Mode::Exclusive] {
        let err = locks::global(&ctx, mode, ZERO).unwrap_err();
        assert_eq!(err.code, Code::Busy);
    }
    assert_eq!(locks::sandbox(&ctx, &a, ZERO).unwrap_err().code, Code::Busy);
    drop(holder.stdin.take());
    assert!(holder.wait().unwrap().success());

    // A session lock of ours refuses 0.10's start and maintenance.
    let guard = locks::sandbox(&ctx, &a, ZERO).unwrap();
    assert_eq!(python_try(&old), "busy");
    drop(guard);
    let guard = locks::global(&ctx, Mode::Exclusive, ZERO).unwrap();
    assert_eq!(python_try(&old), "busy");
    drop(guard);
    assert_eq!(python_try(&old), "got");
}

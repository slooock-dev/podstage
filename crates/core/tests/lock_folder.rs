//! The probe of every session lock in the lock folder, and the jobs hold
//! the restart of the service and the uninstall's stop act under.

use std::fs;
use std::os::unix::fs::symlink;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use podstage_core::error::Error;
use podstage_core::locks;
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;

const ZERO: Duration = Duration::ZERO;

fn ctx(root: &Path) -> Ctx {
    Ctx::system(Paths::under(root))
}

fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

fn folder(ctx: &Ctx) -> PathBuf {
    ctx.paths.data_dir.join("runtime/locks")
}

fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

#[test]
fn test_every_lock_file_of_the_folder_is_probed() {
    covers!("F-LCK-02", "R-LCK-01");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    // No folder: no lock is held, and nothing is created.
    assert!(locks::held_sandboxes(&ctx).unwrap().is_empty());
    assert!(!folder(&ctx).exists());

    // Locks of sandboxes no config names, the runtime session's, and
    // names that are no lock a start takes.
    let b = locks::sandbox(&ctx, &sid("stream-b"), ZERO).unwrap();
    drop(locks::sandbox(&ctx, &sid("stream-a"), ZERO).unwrap());
    let runtime = locks::sandbox(&ctx, &Sid::RUNTIME, ZERO).unwrap();
    fs::write(folder(&ctx).join("notes.txt"), "").unwrap();
    fs::write(folder(&ctx).join("no sandbox.lock"), "").unwrap();
    let before = names(&folder(&ctx));
    assert_eq!(
        locks::held_sandboxes(&ctx).unwrap(),
        [Sid::RUNTIME, sid("stream-b")]
    );
    drop((b, runtime));
    assert!(locks::held_sandboxes(&ctx).unwrap().is_empty());
    assert_eq!(names(&folder(&ctx)), before, "the probe made a file");
}

#[test]
fn test_a_lock_file_that_cannot_be_probed_is_no_answer() {
    covers!("F-LCK-02");
    let no_answer = |ctx: &Ctx| -> Error { locks::held_sandboxes(ctx).unwrap_err() };
    // A link: a start locks its target, which a look at the link misses.
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    fs::create_dir_all(folder(&ctx)).unwrap();
    let target = dir.path().join("elsewhere.lock");
    fs::write(&target, "").unwrap();
    symlink(&target, folder(&ctx).join("stream-a.lock")).unwrap();
    let err = no_answer(&ctx);
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    assert!(err.detail.contains("stream-a.lock"), "{err}");

    // A folder in a lock file's place.
    let dir = tempfile::tempdir().unwrap();
    let ctx = self::ctx(dir.path());
    fs::create_dir_all(folder(&ctx).join("stream-a.lock")).unwrap();
    assert_eq!(no_answer(&ctx).code, Code::NoAnswer);

    // The folder holds more than the bound: no partial answer.
    let dir = tempfile::tempdir().unwrap();
    let ctx = self::ctx(dir.path());
    fs::create_dir_all(folder(&ctx)).unwrap();
    for n in 0..locks::LOCK_FOLDER_MAX {
        fs::write(folder(&ctx).join(format!("stream-{n}.lock")), "").unwrap();
    }
    assert!(locks::held_sandboxes(&ctx).unwrap().is_empty());
    fs::write(folder(&ctx).join("one-more.lock"), "").unwrap();
    let err = no_answer(&ctx);
    assert_eq!(err.code, Code::NoAnswer, "{err}");

    // A folder in the lock folder's place that cannot be listed.
    let dir = tempfile::tempdir().unwrap();
    let ctx = self::ctx(dir.path());
    fs::create_dir_all(folder(&ctx).parent().unwrap()).unwrap();
    fs::write(folder(&ctx), "a file").unwrap();
    assert_eq!(no_answer(&ctx).code, Code::NoAnswer);
}

#[test]
fn test_the_jobs_hold_keeps_jobs_out_until_its_act_returned() {
    covers!("F-LCK-02");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());

    // A job runs: nothing is probed, nothing done.
    let job = locks::jobs_shared(&ctx);
    let ran = AtomicBool::new(false);
    let held = locks::while_no_job(
        &ctx,
        || {
            ran.store(true, Ordering::SeqCst);
            Ok(())
        },
        || ran.store(true, Ordering::SeqCst),
    )
    .unwrap();
    assert!(held.is_none());
    assert!(!ran.load(Ordering::SeqCst));
    drop(job);

    // The probe refuses: its refusal, the act does not run, the hold goes.
    let err = locks::while_no_job(
        &ctx,
        || Err(Error::new(Code::SessionRunning, "a start")),
        || ran.store(true, Ordering::SeqCst),
    )
    .unwrap_err();
    assert_eq!(err.code, Code::SessionRunning);
    assert!(!ran.load(Ordering::SeqCst));
    assert!(!locks::jobs_busy(&ctx));

    // During the act a job that asks for the lock waits; it begins once
    // the act returned.
    let began = Arc::new(AtomicBool::new(false));
    let waiter = {
        let (ctx, began) = (ctx.clone(), began.clone());
        move || {
            let _held = locks::jobs_shared(&ctx);
            began.store(true, Ordering::SeqCst);
        }
    };
    let mut job = None;
    let done = locks::while_no_job(
        &ctx,
        || Ok(()),
        || {
            assert!(locks::jobs_busy(&ctx), "the act runs unheld");
            job = Some(thread::spawn(waiter));
            thread::sleep(Duration::from_millis(200));
            began.load(Ordering::SeqCst)
        },
    )
    .unwrap();
    assert_eq!(done, Some(false), "a job began during the act");
    job.unwrap().join().unwrap();
    assert!(began.load(Ordering::SeqCst));

    // An act that unwinds releases the hold too.
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        locks::while_no_job(&ctx, || Ok(()), || panic!("the act failed"))
    }));
    assert!(unwound.is_err());
    assert!(!locks::jobs_busy(&ctx));

    // A jobs lock that cannot be opened: no hold could keep a job out.
    let dir = tempfile::tempdir().unwrap();
    let ctx = self::ctx(dir.path());
    fs::create_dir_all(ctx.paths.data_dir.join("runtime/jobs.lock")).unwrap();
    let err = locks::while_no_job(&ctx, || Ok(()), || ()).unwrap_err();
    assert_eq!(err.code, Code::NoAnswer, "{err}");
}

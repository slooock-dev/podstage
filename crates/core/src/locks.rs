//! Cross-process locks: `flock(2)` on a fresh open per acquire.
//!
//! flock binds to the open file description, so a second acquire is
//! refused whether it comes from another process or another thread of this
//! one: no lock is reentrant. The kernel drops a lock when its holder
//! exits, crashed or not; nothing stale is left. Lock files are never
//! unlinked: unlinking a held one lets the next opener lock a fresh inode
//! beside it, and both hold "the" lock, silently.
//!
//! 0.10 takes its session lock the same way (`fcntl.flock`) on the path of
//! [`global`], so starts and maintenance of both versions exclude each
//! other.
//!
//! A program started by any thread holds a copy of every open file until
//! it has started (fork to exec). A lock is therefore released with an
//! explicit unlock, which ends it for all copies; a close alone would keep
//! it held for that time and refuse an acquire with no wait, silently.
//!
//! Order, outermost first ([`Rank`]): jobs, Steam's games, global, sandbox,
//! admission, auth store (`auth::requests::hold`), prefix, config file, save
//! vault ([`vault`]). A thread that needs several takes them in this order: a
//! switch and a prefix delete write the config under their prefix guard.
//! A prefix lock is only ever tried, never waited for; under a vault lock it is
//! only probed. The host login lease lock (`lease`, a [`file_lock_ranked`]
//! leaf) may be taken under any of them, and nothing is taken while it is held.
//! With the feature `failpoints` every wait for a ranked lock checks the order
//! ([`order`]): a wait under a lock ranked after it panics, so every test that
//! runs a product path checks it. A wait out of order deadlocks two threads
//! that nest the same two locks the other way round, each until its timeout,
//! and both answer busy, silently. Waits are real time, polled every [`POLL`],
//! and end in `Code::Busy` once the given duration has passed; a duration too
//! long to represent waits without end. The vault lock's wait runs on the
//! context's clock and ends in `Code::LockBusy`. [`jobs_shared`] alone blocks
//! with no bound: the jobs lock is held exclusive only by a [`jobs_busy`]
//! probe, for microseconds, by [`while_no_job`] for one stop or restart of the
//! service, which ends the process the waiting job runs in, and by the watcher
//! of an update ([`jobs_hold`]) for the minutes until its version stays or is
//! gone.
//!
//! A probe ([`sandbox_busy`], [`jobs_busy`]) that cannot tell reads as
//! busy: "unknown" read as "free" lets a live reservation look stale and
//! be cleared. [`held_sandboxes`] answers "unknown" as `Code::NoAnswer`.

use std::cell::Cell;
use std::fs::{self, File, TryLockError};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use podstage_proto::{Code, Sid};

use crate::error::{Error, Result};
use crate::run::Ctx;

mod probe;
mod steam;

pub use probe::held_sandboxes;
use probe::probe;
pub use steam::{steam_run, steam_run_busy, steam_way, steam_way_asked};

/// Poll interval of a waiting acquire.
pub const POLL: Duration = Duration::from_millis(100);

/// Most entries [`held_sandboxes`] reads from the lock folder; a folder
/// with more is no answer, not a partial one.
pub const LOCK_FOLDER_MAX: usize = 1024;

/// What a session start, stop or maintenance step waits for its lock. A
/// busy probe ([`sandbox_busy`]) holds a lock for microseconds and a reap
/// for one short inspect; taken with no wait, a start that meets a probe
/// (a state poll of the web UI) would be refused with no other starter.
pub const SESSION_WAIT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Shared,
    Exclusive,
}

/// The place of a lock in the order of the module doc, outermost first.
/// [`Rank::Leaf`] is the lease lock: nothing is waited for while it is
/// held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Jobs,
    Steam,
    Global,
    Sandbox,
    Admission,
    AuthStore,
    Prefix,
    ConfigFile,
    Vault,
    Leaf,
}

/// The lock order check of the feature `failpoints`: each thread keeps the
/// ranks it holds; a wait for a lock while one ranked after it is held
/// panics. A try without a wait is never checked: it cannot deadlock.
/// Without the feature [`order::Entered`] is empty and nothing is checked.
#[cfg(feature = "failpoints")]
pub mod order {
    use std::cell::RefCell;
    use std::time::Duration;

    use super::Rank;

    thread_local! {
        static HELD: RefCell<Vec<Rank>> = const { RefCell::new(Vec::new()) };
    }

    /// A rank this thread holds until the guard that keeps it drops.
    #[derive(Debug)]
    pub struct Entered(Rank);

    /// Panics when a wait (`wait` above zero) for `rank` comes while this
    /// thread holds a lock ranked after it.
    pub fn check(rank: Rank, wait: Duration) {
        if wait.is_zero() {
            return;
        }
        let inner = HELD.with(|h| h.borrow().iter().copied().filter(|r| *r > rank).max());
        if let Some(inner) = inner {
            panic!("lock order: a wait for the {rank:?} lock while {inner:?} is held");
        }
    }

    /// Records `rank` as held by this thread.
    pub fn enter(rank: Rank) -> Entered {
        HELD.with(|h| h.borrow_mut().push(rank));
        Entered(rank)
    }

    impl Drop for Entered {
        fn drop(&mut self) {
            let _ = HELD.try_with(|h| {
                let mut held = h.borrow_mut();
                if let Some(i) = held.iter().rposition(|r| *r == self.0) {
                    held.remove(i);
                }
            });
        }
    }
}

/// See the feature `failpoints` form: nothing is checked or kept.
#[cfg(not(feature = "failpoints"))]
pub mod order {
    use std::time::Duration;

    use super::Rank;

    #[derive(Debug)]
    pub struct Entered;

    #[inline(always)]
    pub fn check(_rank: Rank, _wait: Duration) {}

    #[inline(always)]
    pub fn enter(_rank: Rank) -> Entered {
        Entered
    }
}

/// A held lock, released on drop.
#[derive(Debug)]
pub struct FileGuard {
    file: File,
    path: PathBuf,
    _order: Option<order::Entered>,
}

impl FileGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for FileGuard {
    fn drop(&mut self) {
        // A failed unlock leaves the release to the close that follows.
        let _ = self.file.unlock();
    }
}

/// The global lock, marked on this thread while held. Not `Send`: the
/// mark belongs to the thread that took it.
#[derive(Debug)]
pub struct GlobalGuard {
    _file: FileGuard,
    mode: Mode,
    _thread: PhantomData<*const ()>,
}

impl Drop for GlobalGuard {
    fn drop(&mut self) {
        let mode = self.mode;
        marks(|m| match mode {
            Mode::Shared => m.shared = m.shared.saturating_sub(1),
            Mode::Exclusive => m.exclusive = m.exclusive.saturating_sub(1),
        });
    }
}

/// The session lock of one sandbox: the global lock shared plus the
/// sandbox's own lock exclusive. Released in reverse order on drop.
#[derive(Debug)]
pub struct SandboxGuard {
    _file: FileGuard,
    sid: Sid,
    _global: GlobalGuard,
}

impl Drop for SandboxGuard {
    fn drop(&mut self) {
        let sid = &self.sid;
        marks(|m| {
            if let Some(i) = m.sids.iter().position(|s| s == sid) {
                m.sids.swap_remove(i);
            }
        });
    }
}

/// A running job's shared hold on the jobs lock; see [`jobs_shared`].
#[derive(Debug)]
pub struct JobsGuard {
    _held: Option<FileGuard>,
}

/// The jobs lock held exclusive ([`jobs_hold`]): a job of any process that
/// asks for it meanwhile waits in [`jobs_shared`]. Released on drop.
#[derive(Debug)]
pub struct JobsHold {
    _file: FileGuard,
}

/// What this thread holds through [`global`] and [`sandbox`].
#[derive(Default)]
struct Marks {
    shared: u32,
    exclusive: u32,
    sids: Vec<Sid>,
}

thread_local! {
    static MARKS: Cell<Marks> = const {
        Cell::new(Marks { shared: 0, exclusive: 0, sids: Vec::new() })
    };
}

/// Runs `f` on this thread's marks. During thread teardown, when the marks
/// are gone, `f` sees empty ones and its changes are dropped.
fn marks<R>(f: impl FnOnce(&mut Marks) -> R) -> R {
    let mut taken = MARKS.try_with(Cell::take).unwrap_or_default();
    let result = f(&mut taken);
    let _ = MARKS.try_with(|cell| cell.set(taken));
    result
}

fn runtime(ctx: &Ctx) -> PathBuf {
    ctx.paths.data_dir.join("runtime")
}

fn global_path(ctx: &Ctx) -> PathBuf {
    runtime(ctx).join("session.lock")
}

fn sandbox_path(ctx: &Ctx, sid: &Sid) -> PathBuf {
    runtime(ctx).join("locks").join(format!("{sid}.lock"))
}

fn admission_path(ctx: &Ctx) -> PathBuf {
    runtime(ctx).join("admission.lock")
}

fn jobs_path(ctx: &Ctx) -> PathBuf {
    runtime(ctx).join("jobs.lock")
}

fn busy(lock: &str, detail: String) -> Error {
    Error::new(Code::Busy, detail).with("lock", lock)
}

/// A lock this thread holds already: refused at once, since waiting for
/// its own holder cannot end.
fn held_by_this_thread(lock: &str) -> Error {
    busy(
        lock,
        format!("this thread holds the {lock} lock already; locks are not reentrant"),
    )
}

/// Opens `path` afresh (parents and file created) and locks it, polling
/// until `wait` has passed. None when it stayed busy. A `rank` is checked
/// against the order and kept by the guard.
fn acquire(
    path: &Path,
    mode: Mode,
    wait: Duration,
    rank: Option<Rank>,
) -> Result<Option<FileGuard>> {
    if let Some(rank) = rank {
        order::check(rank, wait);
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| Error::io("create", dir, &e))?;
    }
    let file = File::options()
        .append(true)
        .create(true)
        .open(path)
        .map_err(|e| Error::io("open", path, &e))?;
    // A wait too long to represent is no deadline.
    let deadline = Instant::now().checked_add(wait);
    loop {
        let tried = match mode {
            Mode::Shared => file.try_lock_shared(),
            Mode::Exclusive => file.try_lock(),
        };
        match tried {
            Ok(()) => {
                return Ok(Some(FileGuard {
                    file,
                    path: path.to_path_buf(),
                    _order: rank.map(order::enter),
                }));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(Error::io("lock", path, &e)),
        }
        let pause = match deadline {
            None => POLL,
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    return Ok(None);
                }
                POLL.min(deadline - now)
            }
        };
        thread::sleep(pause);
    }
}

/// An exclusive lock on `path` outside the order (a setup or image lock).
/// No thread mark: a second call from the same thread waits out `wait`
/// like any other holder would.
pub fn file_lock(path: &Path, wait: Duration) -> Result<FileGuard> {
    file_lock_at(path, wait, None)
}

/// [`file_lock`] for a lock with a place in the order: the auth store's
/// `auth.lock` ([`Rank::AuthStore`]), the config file's `<file>.lock`
/// ([`Rank::ConfigFile`]), the lease lock ([`Rank::Leaf`]).
pub fn file_lock_ranked(path: &Path, wait: Duration, rank: Rank) -> Result<FileGuard> {
    file_lock_at(path, wait, Some(rank))
}

fn file_lock_at(path: &Path, wait: Duration, rank: Option<Rank>) -> Result<FileGuard> {
    acquire(path, Mode::Exclusive, wait, rank)?.ok_or_else(|| {
        busy(
            "file",
            format!("{} is locked by another process", path.display()),
        )
        .with("path", path.to_string_lossy().into_owned())
    })
}

/// The save vault lock, `<vault>/lock`, exclusive on `file`, which the
/// caller opened beneath the vault (read-only, no link followed: in a
/// session the file is bound read-only over itself). The wait polls on
/// `ctx`'s clock every [`POLL`]; once `wait` has passed the vault is busy
/// elsewhere: `Code::LockBusy`, and the caller changes nothing.
pub fn vault(ctx: &Ctx, file: File, path: &Path, wait: Duration) -> Result<FileGuard> {
    order::check(Rank::Vault, wait);
    let deadline = ctx.clock.monotonic().checked_add(wait);
    loop {
        match file.try_lock() {
            Ok(()) => {
                return Ok(FileGuard {
                    file,
                    path: path.to_path_buf(),
                    _order: Some(order::enter(Rank::Vault)),
                });
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(Error::io("lock", path, &e)),
        }
        let now = ctx.clock.monotonic();
        let pause = match deadline {
            None => POLL,
            Some(deadline) if now >= deadline => {
                return Err(Error::new(
                    Code::LockBusy,
                    format!(
                        "the save vault {} is busy elsewhere",
                        path.parent().unwrap_or(path).display()
                    ),
                )
                .with("lock", "vault")
                .with("path", path.to_string_lossy().into_owned()));
            }
            Some(deadline) => POLL.min(deadline - now),
        };
        ctx.clock.sleep(pause);
    }
}

/// The global lock, `data_dir/runtime/session.lock`. Shared: held by every
/// session lock ([`sandbox`]). Exclusive: no session starts or stops while
/// it is held; prefix moves and switches, prefix delete, the sandbox root
/// move and image prune take it.
pub fn global(ctx: &Ctx, mode: Mode, wait: Duration) -> Result<GlobalGuard> {
    let (shared, exclusive) = marks(|m| (m.shared, m.exclusive));
    let conflict = match mode {
        Mode::Shared => exclusive > 0,
        Mode::Exclusive => shared + exclusive > 0,
    };
    if conflict {
        return Err(held_by_this_thread("global"));
    }
    let file = acquire(&global_path(ctx), mode, wait, Some(Rank::Global))?.ok_or_else(|| {
        busy(
            "global",
            "another podstage process holds the session lock".into(),
        )
    })?;
    marks(|m| match mode {
        Mode::Shared => m.shared += 1,
        Mode::Exclusive => m.exclusive += 1,
    });
    Ok(GlobalGuard {
        _file: file,
        mode,
        _thread: PhantomData,
    })
}

/// The session lock of `sid`: the global lock shared, then
/// `data_dir/runtime/locks/<sid>.lock` exclusive, both within `wait`.
/// Start, login, stop and settle of `sid` take it, and rename, delete,
/// clear overlay and host login of `sid`. Two sandboxes lock in parallel.
pub fn sandbox(ctx: &Ctx, sid: &Sid, wait: Duration) -> Result<SandboxGuard> {
    if held_here(sid) {
        return Err(held_by_this_thread("sandbox").with("sandbox", sid.as_str()));
    }
    let deadline = Instant::now().checked_add(wait);
    let global = global(ctx, Mode::Shared, wait).map_err(|e| e.with("sandbox", sid.as_str()))?;
    // No deadline: `wait` again, as unrepresentable as before.
    let left = deadline.map_or(wait, |d| d.saturating_duration_since(Instant::now()));
    let file = acquire(
        &sandbox_path(ctx, sid),
        Mode::Exclusive,
        left,
        Some(Rank::Sandbox),
    )?
    .ok_or_else(|| {
        busy(
            "sandbox",
            format!("another podstage process is starting or stopping {sid}"),
        )
        .with("sandbox", sid.as_str())
    })?;
    marks(|m| m.sids.push(sid.clone()));
    Ok(SandboxGuard {
        _file: file,
        sid: sid.clone(),
        _global: global,
    })
}

/// The admission lock, `data_dir/runtime/admission.lock`, exclusive. Held
/// inside the start's session lock while a start lists the running
/// sessions and writes its reservation: up to the listing's podman calls
/// (`session::gates::ADMISSION_WAIT` gives the bound).
pub fn admission(ctx: &Ctx, wait: Duration) -> Result<FileGuard> {
    acquire(
        &admission_path(ctx),
        Mode::Exclusive,
        wait,
        Some(Rank::Admission),
    )?
    .ok_or_else(|| busy("admission", "another start is being admitted".into()))
}

/// True while this thread holds the session lock of `sid` (the global
/// lock, held through it: [`global_held_here`]). Code that may run inside
/// a start asks before it locks: a lock this thread holds is refused to
/// it.
pub fn held_here(sid: &Sid) -> bool {
    marks(|m| m.sids.contains(sid))
}

/// The mode in which this thread holds the global lock, directly or
/// through a session lock; None when it does not. A thread never holds
/// both modes: [`global`] refuses the second.
pub fn global_held_here() -> Option<Mode> {
    marks(|m| {
        if m.exclusive > 0 {
            Some(Mode::Exclusive)
        } else if m.shared > 0 {
            Some(Mode::Shared)
        } else {
            None
        }
    })
}

/// True while the session lock of `sid` is held, by this thread too, and
/// when its lock file exists but cannot be probed.
pub fn sandbox_busy(ctx: &Ctx, sid: &Sid) -> bool {
    // A shared probe: two probes at once do not see each other as busy.
    probe(&sandbox_path(ctx, sid), Mode::Shared)
}

/// A shared hold on `data_dir/runtime/jobs.lock` for one running job of
/// the service; jobs do not exclude each other. Blocks while it is held
/// exclusive (module doc). A lock file that cannot be opened or locked is
/// skipped with a log line: the job runs unheld.
pub fn jobs_shared(ctx: &Ctx) -> JobsGuard {
    order::check(Rank::Jobs, Duration::MAX);
    let path = jobs_path(ctx);
    let opened = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| File::options().append(true).create(true).open(&path));
    let held = opened.and_then(|file| file.lock_shared().map(|()| file));
    match held {
        Ok(file) => JobsGuard {
            _held: Some(FileGuard {
                file,
                path,
                _order: Some(order::enter(Rank::Jobs)),
            }),
        },
        Err(e) => {
            log::warn!("job runs without {}: {e}", path.display());
            JobsGuard { _held: None }
        }
    }
}

/// True while a job of any process holds the jobs lock, and when its lock
/// file exists but cannot be probed. A restart of the service waits while
/// this or a session lock is held.
pub fn jobs_busy(ctx: &Ctx) -> bool {
    probe(&jobs_path(ctx), Mode::Exclusive)
}

/// The jobs lock exclusive, with no wait. None while a job holds it, or
/// another hold. `Code::NoAnswer` when its file cannot be opened or
/// locked: a job then runs unheld ([`jobs_shared`]), and no hold would
/// keep it out.
pub fn jobs_hold(ctx: &Ctx) -> Result<Option<JobsHold>> {
    match acquire(
        &jobs_path(ctx),
        Mode::Exclusive,
        Duration::ZERO,
        Some(Rank::Jobs),
    ) {
        Ok(held) => Ok(held.map(|file| JobsHold { _file: file })),
        Err(e) => Err(Error::new(
            Code::NoAnswer,
            format!("whether a job runs cannot be told: {}", e.detail),
        )
        .with("lock", "jobs")),
    }
}

/// Runs `probe`, then `act`, while no job of any process runs and none
/// can begin: the jobs lock is taken exclusive with no wait
/// ([`jobs_hold`]) and held until `act` returned. The one way the restart
/// of a stale service (`served`) and the stop of the uninstall act: a job
/// that began between a probe and the stop would be cut in its middle.
///
/// `Ok(None)`: a job holds the jobs lock (or another hold does), nothing
/// was probed or done. `probe`'s refusal is the answer, and `act` does
/// not run. The hold is released on every way out, an unwinding `act`
/// included.
///
/// A job that asks for the lock meanwhile waits in [`jobs_shared`]. When
/// `act` stops the service it runs in, that job never begins: the stop
/// does not wait for job threads, the process ends with the thread still
/// waiting, and the kernel drops its request with its open file. The
/// hold itself belongs to the caller's process, outside the service, and
/// is released when `act` (the stop or restart command) answered.
pub fn while_no_job<T>(
    ctx: &Ctx,
    probe: impl FnOnce() -> Result<()>,
    act: impl FnOnce() -> T,
) -> Result<Option<T>> {
    let Some(_hold) = jobs_hold(ctx)? else {
        return Ok(None);
    };
    probe()?;
    Ok(Some(act()))
}

//! Start, watch and end one game.
//!
//! A game starts through its stub, so the runner holds the prefix lock and
//! runs the save hooks as for a Big Picture start. "Running" is the runner,
//! any process carrying the game's save marker (the runner sets it for the
//! game only), or a process that cannot be read in the game's tree. The
//! launcher is a child subreaper (`main`), so the game's tree is every
//! process below it: the runner's descendants, and the orphans the kernel
//! hands to the launcher when their parent ends. A process elsewhere in
//! the session never counts: one non-dumpable helper of Steam or the
//! desktop would otherwise keep every game "running" over a black stream.
//! A restarted launcher finds its predecessor's game in `playing.json`:
//! the game was reparented, so no child handle sees it, and its tree is
//! what lies below the adopted runner while that runs.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::fsx::{Folder, Opened, beneath};
use podstage_core::run::{Attached, Cmd, Runner};
use podstage_core::saves::liveness::{Marked, Root, marked};
use podstage_core::sys::{ProcRead, Procs, Signal};
use podstage_proto::GameId;
use podstage_proto::session_files::PlayingFile;
use podstage_proto::session_files::limits::PLAYING_FILE_BYTES;
use podstage_proto::session_files::paths::PLAYING;
use podstage_sdlui::tr;

use crate::games::Library;
use crate::plain;

const LOG_DIR: &str = ".cache/podstage";
const LOG: &str = "launcher.log";
/// The most read of the log: a game can grow it without limit.
pub const LOG_TAIL: u64 = 64 << 10;
/// The log is rotated to `launcher.log.1` before a start once it is this big.
const LOG_MAX: u64 = 1 << 20;
/// Opens each start's part of the log; never starts like a runner line.
const HEADER: &str = "--- launcher: start ";
const RUNNER_PREFIX: &str = "podstage: ";
const QUICK_EXIT: f64 = 10.0;
const POLL: Duration = Duration::from_millis(50);

/// The runner of a game.
#[derive(Debug, Clone)]
pub enum Proc {
    /// Started here: what it left once it ended.
    Own { ended: Arc<Mutex<Option<Finished>>> },
    /// Of an earlier launcher of this session: not our child, so its status
    /// is unknown and reads as 0.
    Adopted { pid: u32, start: u64 },
}

/// What an ended runner left.
#[derive(Debug)]
pub struct Finished {
    pub status: i32,
    /// The lines of this start's part of the log, its tail only.
    pub said: Vec<String>,
}

impl Proc {
    /// The exit status, None while it runs.
    pub fn poll(&self, procs: &dyn Procs) -> Option<i32> {
        match self {
            Proc::Own { ended, .. } => lock(ended).as_ref().map(|f| f.status),
            Proc::Adopted { pid, start } => match procs.start_time(*pid) {
                ProcRead::Found(now) if now == *start => None,
                ProcRead::Unknown => None,
                _ => Some(0),
            },
        }
    }

    /// The lines of this start, read when the runner ended; none for an
    /// adopted one, whose status says nothing to explain.
    pub fn said(&self) -> Vec<String> {
        match self {
            Proc::Own { ended, .. } => lock(ended)
                .as_ref()
                .map(|f| f.said.clone())
                .unwrap_or_default(),
            Proc::Adopted { .. } => Vec::new(),
        }
    }

    /// Where the game's tree hangs (the walk the save engine uses):
    /// below this launcher for a game started here, below the adopted
    /// runner while that is still the process it recorded for an adopted
    /// one. Once the adopted runner is gone or another process, the game's
    /// orphans went to the session's init, out of this launcher's sight.
    fn root(&self, procs: &dyn Procs) -> Root {
        match self {
            Proc::Own { .. } => Root::Pid(std::process::id()),
            Proc::Adopted { pid: runner, start } => match procs.start_time(*runner) {
                ProcRead::Found(t) if t == *start => Root::Pid(*runner),
                ProcRead::Unknown => Root::Unknown,
                _ => Root::Gone,
            },
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The log opened for appending, its header written, rotated when big. A
/// link, fifo or folder at its name is replaced, never followed.
fn open_log(home: &Path, id: &GameId) -> io::Result<fs::File> {
    let dir = beneath::open_dir(home, Path::new(LOG_DIR), true)?;
    let log = home.join(LOG_DIR).join(LOG);
    if let Ok(meta) = fs::symlink_metadata(&log) {
        if !meta.is_file() {
            fs::remove_file(&log)?;
        } else if meta.len() >= LOG_MAX {
            fs::rename(&log, log.with_extension("log.1"))?;
        }
    }
    let mut file = dir.open_append(LOG.as_ref(), 0o644)?;
    clean(&file, 0);
    writeln!(file, "{HEADER}{id}")?;
    Ok(file)
}

/// The log from `from` on as plain text; a failure leaves it as it is.
fn clean(log: &fs::File, from: u64) {
    if let Err(e) = plain::clean(log, from) {
        log::warn!("cannot clean {LOG}: {e}");
    }
}

/// The lines of the last start in the log's last [`LOG_TAIL`] bytes, header
/// excluded; none when the log is no regular file.
pub fn last_start(home: &Path) -> Vec<String> {
    let read = || -> io::Result<Vec<String>> {
        let Some(dir): Option<Folder> = beneath::find_dir(home, Path::new(LOG_DIR))? else {
            return Ok(Vec::new());
        };
        let Opened::Regular(mut file, meta) = dir.open_regular(LOG.as_ref())? else {
            return Ok(Vec::new());
        };
        let from = meta.len().saturating_sub(LOG_TAIL);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.take(LOG_TAIL).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<&str> = text.lines().collect();
        if let Some(at) = lines.iter().rposition(|l| l.starts_with(HEADER)) {
            lines.drain(..=at);
        } else if from > 0 && !lines.is_empty() {
            // The first one is cut.
            lines.remove(0);
        }
        Ok(lines.into_iter().map(str::to_owned).collect())
    };
    read().unwrap_or_default()
}

/// Runs the stub `stub` of game `id`, its output in the log, on a thread
/// that waits for its end and reads what it said. The runner outlives a
/// launcher that dies.
pub fn start(runner: Arc<dyn Runner>, home: &Path, id: &GameId, stub: &Path) -> io::Result<Proc> {
    if !stub.is_file() {
        return Err(io::Error::from(io::ErrorKind::NotFound));
    }
    let log = open_log(home, id)?;
    let from = log.metadata()?.len();
    // The shell appends to the file opened here, not to whatever its path
    // names by now.
    let cmd = Cmd::new("/bin/sh")
        .args(["-c", "exec \"$0\" </dev/null >>\"/proc/self/fd/$1\" 2>&1"])
        .arg(stub)
        .arg(log.as_raw_fd().to_string())
        .cwd(home);
    let ended = Arc::new(Mutex::new(None));
    let done = ended.clone();
    let home = home.to_path_buf();
    thread::Builder::new().name("game".into()).spawn(move || {
        let status = match runner.run_attached(&cmd, Some(log.as_fd())) {
            Attached::Exited(code) => code,
            Attached::NotStarted(e) | Attached::Unwaited(e) => {
                log::warn!("the game could not be run: {e}");
                127
            }
        };
        clean(&log, from);
        let said = last_start(&home);
        *lock(&done) = Some(Finished { status, said });
    })?;
    Ok(Proc::Own { ended })
}

/// What may still run of the game, the runner `own` left out.
struct Left {
    /// Marker processes, which may be signalled.
    pids: Vec<u32>,
    /// Processes that cannot be told: no answer is never gone.
    unknown: bool,
}

impl Left {
    fn none(&self) -> bool {
        self.pids.is_empty() && !self.unknown
    }
}

fn left(procs: &dyn Procs, id: &GameId, proc: &Proc, own: Option<u32>) -> Left {
    let Marked {
        mut pids,
        unreadable,
        unlisted,
    } = marked(procs, id.as_str());
    let other = |p: u32| p != 1 && p != std::process::id() && Some(p) != own;
    pids.retain(|p| other(*p));
    let root = proc.root(procs);
    let unknown = unlisted
        || unreadable
            .into_iter()
            .any(|p| other(p) && root.may_hold(procs, p));
    Left { pids, unknown }
}

/// The orphans the launcher takes as a child subreaper, reaped once they
/// ended: [`crate::start::Flow`] sweeps every flow tick.
pub use podstage_core::sys::Reaper;

/// The runner lives (it posts after the game) or a marker process may.
pub fn running(procs: &dyn Procs, id: &GameId, proc: &Proc) -> bool {
    proc.poll(procs).is_none() || !left(procs, id, proc, None).none()
}

/// How long End game waits at each step.
#[derive(Debug, Clone, Copy)]
pub struct Times {
    /// SIGTERM to SIGKILL.
    pub grace: Duration,
    /// After SIGKILL.
    pub kill_wait: Duration,
    /// For the runner's save post.
    pub post_wait: Duration,
}

impl Default for Times {
    fn default() -> Times {
        Times {
            grace: Duration::from_secs(10),
            kill_wait: Duration::from_secs(2),
            post_wait: Duration::from_secs(60),
        }
    }
}

fn wait_until(deadline: Instant, mut done: impl FnMut() -> bool) {
    while !done() && Instant::now() < deadline {
        thread::sleep(POLL);
    }
}

/// The runner's pid as `playing.json` of game `id` names it.
fn runner_pid(home: &Path, id: &GameId) -> Option<u32> {
    let record = playing(home)?;
    (record.id == *id).then_some(record.pid)
}

fn playing(home: &Path) -> Option<PlayingFile> {
    let bytes = beneath::read(home, Path::new(PLAYING), PLAYING_FILE_BYTES).ok()??;
    serde_json::from_slice(&bytes).ok()
}

/// End game: SIGTERM to every marker process, SIGKILL after the grace to
/// what is left, then wait for the runner. True when nothing is left.
///
/// The runner is never signalled: it runs the save post after the game, and
/// a post killed halfway leaves both sides changed, so the next one records
/// a false conflict. A runner still posting after the wait is left alone.
///
/// Blocks up to 72 s with the default times: call it off the UI thread.
pub fn end(procs: &dyn Procs, home: &Path, id: &GameId, proc: &Proc, times: Times) -> bool {
    let own = match proc {
        Proc::Adopted { pid, .. } => Some(*pid),
        Proc::Own { .. } => runner_pid(home, id),
    };
    let left = || left(procs, id, proc, own);
    for (signal, wait) in [(Signal::Term, times.grace), (Signal::Kill, times.kill_wait)] {
        let targets = left().pids;
        if targets.is_empty() {
            break;
        }
        for pid in targets {
            if let Err(e) = procs.signal(pid, signal) {
                log::warn!("{} to {pid}: {e}", signal.name());
            }
        }
        wait_until(Instant::now() + wait, || left().pids.is_empty());
    }
    wait_until(Instant::now() + times.post_wait, || {
        proc.poll(procs).is_some()
    });
    left().none() && proc.poll(procs).is_some()
}

/// The last `n` non-empty lines of `said`.
pub fn tail(said: &[String], n: usize) -> Vec<String> {
    let mut lines: Vec<String> = said
        .iter()
        .filter(|l| !l.trim().is_empty())
        .cloned()
        .collect();
    lines.split_off(lines.len().saturating_sub(n))
}

/// The line shown when a game ended, `""` for a normal end. A quick 75
/// (prefix lock held) or 2 (not startable) is the runner's refusal: its last
/// line of this start. Later the status is the game's own.
pub fn exit_line(lang: &str, status: i32, seconds: f64, name: &str, said: &[String]) -> String {
    use podstage_core::runner::{LOCK_BUSY, NOT_STARTABLE};
    if seconds < QUICK_EXIT && (status == LOCK_BUSY || status == NOT_STARTABLE) {
        if let Some(line) = said
            .iter()
            .rev()
            .find_map(|l| l.strip_prefix(RUNNER_PREFIX))
        {
            return line.trim().to_owned();
        }
        return if status == LOCK_BUSY {
            tr(lang, "{name} runs elsewhere", &[("name", name)])
        } else {
            tr(lang, "{name} could not start", &[("name", name)])
        };
    }
    if seconds < QUICK_EXIT {
        let n = format!("{}", seconds.round() as i64);
        return tr(
            lang,
            "{name} ended after {n} s",
            &[("name", name), ("n", &n)],
        );
    }
    String::new()
}

/// The record and runner of `playing.json` when it is this session's
/// (`started`) and the runner still lives. Anything else is stale: taking a
/// dead game for live keeps the launcher hidden over a black stream.
pub fn adopt(lib: &Library, home: &Path, procs: &dyn Procs) -> Option<(PlayingFile, Proc)> {
    let record = playing(home)?;
    if lib.started == 0 || record.started != lib.started {
        return None;
    }
    let proc = Proc::Adopted {
        pid: record.pid,
        start: record.pid_start?,
    };
    proc.poll(procs).is_none().then_some((record, proc))
}

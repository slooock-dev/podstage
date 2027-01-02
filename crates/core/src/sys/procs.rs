//! The process table of `/proc` and the ports held on the host behind the
//! [`Procs`] seam, the signals and the reaping the core does, and the
//! child-subreaper flag.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::io::Errno;

use super::ports::{self, Port};
use crate::error::{Error, Result};

/// One read from `/proc/<pid>`. `Gone`: the process does not exist (any
/// more). `Unknown`: it may exist but the file could not be read or made
/// sense of, as for another user's environment. A caller must never treat
/// `Unknown` as `Gone`: a process it cannot see may still use a prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcRead<T> {
    Found(T),
    Gone,
    Unknown,
}

impl<T> ProcRead<T> {
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> ProcRead<U> {
        match self {
            ProcRead::Found(v) => ProcRead::Found(f(v)),
            ProcRead::Gone => ProcRead::Gone,
            ProcRead::Unknown => ProcRead::Unknown,
        }
    }
}

/// Fields of `/proc/<pid>/stat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcStat {
    /// Field 2, the process name (`comm`): the bytes between the first `(`
    /// and the last `)`. Any bytes; the kernel cuts it at 15. Unlike the
    /// command line, a program cannot rewrite it by overwriting its
    /// arguments.
    pub name: Vec<u8>,
    /// Field 3: `R`, `S`, `D`, `Z`, `X`, ...
    pub state: u8,
    /// Field 4.
    pub ppid: u32,
    /// Field 5, the process group.
    pub group: i32,
    /// Field 6, the session.
    pub session: i32,
    /// Field 22, clock ticks since boot, equal in every pid namespace. A
    /// pid plus its start time names one process; a reused pid has another.
    pub start_time: u64,
}

/// The host's processes, for the scans that must see desktop programs,
/// and the ports they hold.
pub trait Procs: Send + Sync {
    /// Every pid listed, ascending. An error when `/proc` cannot be listed.
    fn pids(&self) -> Result<Vec<u32>>;
    fn stat(&self, pid: u32) -> ProcRead<ProcStat>;
    /// The arguments, split at NUL; an empty argument stays.
    fn cmdline(&self, pid: u32) -> ProcRead<Vec<Vec<u8>>>;
    /// `KEY=VALUE` entries split at the first `=`; an entry without one is
    /// left out. `Unknown` for another user's process.
    fn environ(&self, pid: u32) -> ProcRead<Vec<(Vec<u8>, Vec<u8>)>>;
    /// The inode of the pid namespace (`ns/pid` reads `pid:[<inode>]`).
    fn pid_ns(&self, pid: u32) -> ProcRead<u64>;
    /// The pid in the innermost namespace of the process (the last
    /// `NSpid` field of `status`): what code inside a container sees.
    fn inner_pid(&self, pid: u32) -> ProcRead<u32>;
    /// The owner of `/proc/<pid>`: the user the process runs as.
    fn uid(&self, pid: u32) -> ProcRead<u32>;
    /// The user this process runs as.
    fn own_uid(&self) -> u32;

    /// The machine's name, "" when it cannot be read or a table has none.
    fn hostname(&self) -> String {
        String::new()
    }

    fn ppid(&self, pid: u32) -> ProcRead<u32> {
        self.stat(pid).map(|s| s.ppid)
    }

    fn start_time(&self, pid: u32) -> ProcRead<u64> {
        self.stat(pid).map(|s| s.start_time)
    }

    /// Sends `sig` to `pid`. Only [`SystemProcs`] reaches real processes;
    /// any other table refuses (`Unsupported`) unless it answers itself, so
    /// a test table never signals a process of the machine.
    fn signal(&self, pid: u32, sig: Signal) -> io::Result<()> {
        let _ = (pid, sig);
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Collects the exit of `pid`, a child of this process, without
    /// waiting: true when it was reaped, false while it runs on or its
    /// spawner still has to collect it ([`spawn_own`]).
    /// `Unsupported` unless an implementation can reap.
    fn reap(&self, pid: u32) -> io::Result<bool> {
        let _ = pid;
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Whether `port` is held on this host. Only [`SystemProcs`] binds a
    /// socket (as pasta binds a published port); any other table answers
    /// free unless it answers itself, so a test table never binds a port of the
    /// machine: a default port such a bind found taken by a sibling test
    /// or a live install would turn the check's answer, silently.
    fn port_held(&self, port: Port) -> Result<bool> {
        let _ = port;
        Ok(false)
    }

    /// Whether only outgoing connections are on `port`, those of TCP closed
    /// ones: nobody listens there, and it comes free by itself soon. False
    /// when that is not known.
    fn port_outgoing(&self, port: Port) -> bool {
        let _ = port;
        false
    }
}

/// Makes this process a child subreaper (`PR_SET_CHILD_SUBREAPER`): an
/// orphan below it is handed to it rather than to the namespace's init,
/// so its descendants stay its children in `/proc`. Such a process must
/// reap them ([`Procs::reap`]), or every one that ends stays a zombie.
pub fn become_child_subreaper() -> io::Result<()> {
    rustix::process::set_child_subreaper(Some(rustix::process::getpid())).map_err(io::Error::from)
}

/// How often [`adopt_orphans`] sweeps.
pub const ORPHAN_SWEEP: Duration = Duration::from_secs(1);

/// Makes this process a child subreaper and reaps the orphans it takes, a
/// [`Reaper`] sweep every [`ORPHAN_SWEEP`] on a thread of its own, for
/// the rest of the process. For a process whose own waits are blocking
/// (the game runner): a sweep beside them, never inside.
pub fn adopt_orphans() -> io::Result<()> {
    become_child_subreaper()?;
    std::thread::Builder::new()
        .name("orphans".to_owned())
        .spawn(|| {
            let procs = SystemProcs::new();
            let mut reaper = Reaper::default();
            loop {
                reaper.sweep(&procs);
                std::thread::sleep(ORPHAN_SWEEP);
            }
        })
        .map(drop)
}

/// The children [`spawn_own`] started that their spawner has yet to
/// collect: [`SystemProcs`] leaves them unreaped.
///
/// Global because the kernel's child table is: a sweep reaps any child of
/// the process, whatever value spawned it, so a list per runner or per
/// table would miss the spawns of another. [`spawn_own`] and [`OwnChild`]
/// write it, [`SystemProcs`] reads it before it reaps. A child spawned
/// past it in a sweeping process can lose its status to the sweep: its
/// wait fails with `ECHILD`, only when that wait is late.
static OWN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn own_children() -> MutexGuard<'static, Vec<u32>> {
    OWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps a child's status for its spawner while it lives; dropped after
/// the wait, or the pid may be left a zombie until the next sweep.
#[derive(Debug)]
pub struct OwnChild(u32);

impl Drop for OwnChild {
    fn drop(&mut self) {
        let mut own = own_children();
        if let Some(at) = own.iter().position(|pid| *pid == self.0) {
            own.swap_remove(at);
        }
    }
}

/// Spawns a child that the caller waits for. A process that reaps orphans
/// ([`Reaper`]) spawns each such child here: a sweep cannot tell it from an
/// orphan, and takes its status from the wait when that wait is scheduled
/// late, which then fails with `ECHILD`.
pub fn spawn_own(command: &mut Command) -> io::Result<(Child, OwnChild)> {
    // Held over the spawn: a child that ends at once is listed before any
    // reap can look for it.
    let mut own = own_children();
    let child = command.spawn()?;
    own.push(child.id());
    let kept = OwnChild(child.id());
    Ok((child, kept))
}

/// The orphans a child subreaper takes, reaped once they ended. Only a
/// zombie child it saw at the previous sweep too (same pid and start
/// time) is reaped, each by its pid: a `waitpid` on any child would take
/// the status from the wait of the process's own spawns. Without the sweep
/// every orphan that ends stays a zombie while the process lives.
#[derive(Debug, Default)]
pub struct Reaper {
    seen: Vec<(u32, u64)>,
}

impl Reaper {
    /// One sweep over the process table.
    pub fn sweep(&mut self, procs: &dyn Procs) {
        let me = std::process::id();
        let Ok(pids) = procs.pids() else {
            return;
        };
        let mut zombies = Vec::new();
        for pid in pids {
            let ProcRead::Found(stat) = procs.stat(pid) else {
                continue;
            };
            if stat.ppid != me || stat.state != b'Z' {
                continue;
            }
            let key = (pid, stat.start_time);
            if !self.seen.contains(&key) {
                zombies.push(key);
            } else if let Err(e) = procs.reap(pid) {
                log::warn!("cannot reap the ended process {pid}: {e}");
            }
        }
        self.seen = zombies;
    }
}

/// The signals the core sends: the final reconcile ends a game with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
}

impl Signal {
    /// `SIGTERM`, `SIGKILL`: the name a log line shows.
    pub fn name(self) -> &'static str {
        match self {
            Signal::Term => "SIGTERM",
            Signal::Kill => "SIGKILL",
        }
    }
}

/// [`Procs`] over a `/proc` tree; [`SystemProcs::at`] takes a fixture.
pub struct SystemProcs {
    root: PathBuf,
}

impl SystemProcs {
    pub fn new() -> SystemProcs {
        SystemProcs::at(Path::new("/proc"))
    }

    pub fn at(root: &Path) -> SystemProcs {
        SystemProcs {
            root: root.to_path_buf(),
        }
    }

    fn read(&self, pid: u32, name: &str) -> ProcRead<Vec<u8>> {
        match fs::read(self.root.join(pid.to_string()).join(name)) {
            Ok(bytes) => ProcRead::Found(bytes),
            Err(e) => unreadable(&e),
        }
    }
}

impl Default for SystemProcs {
    fn default() -> SystemProcs {
        SystemProcs::new()
    }
}

/// `Gone` for a missing entry (`ENOENT`, or `ESRCH` from a process that
/// exits while it is read), `Unknown` for every other failure.
fn unreadable<T>(e: &io::Error) -> ProcRead<T> {
    match Errno::from_io_error(e) {
        Some(Errno::NOENT | Errno::SRCH) => ProcRead::Gone,
        _ => ProcRead::Unknown,
    }
}

/// The fields of a `stat` line. Read as bytes, after the last `)`: the
/// name before it may hold spaces, parentheses and any byte (prctl).
/// Decoded as text, a name that is no UTF-8 fails the read and ends a
/// parent walk early.
fn parse_stat(bytes: &[u8]) -> Option<ProcStat> {
    let close = bytes.iter().rposition(|b| *b == b')')?;
    let open = bytes
        .iter()
        .position(|b| *b == b'(')
        .filter(|o| *o < close)?;
    let name = &bytes[open + 1..close];
    let mut fields = bytes[close + 1..]
        .split(|b| b.is_ascii_whitespace())
        .filter(|f| !f.is_empty());
    let state = *fields.next()?.first()?;
    let ppid = number(fields.next()?)?;
    let group = number(fields.next()?)?;
    let session = number(fields.next()?)?;
    let start_time = number(fields.nth(15)?)?;
    Some(ProcStat {
        name: name.to_vec(),
        state,
        ppid,
        group,
        session,
        start_time,
    })
}

fn number<T: std::str::FromStr>(field: &[u8]) -> Option<T> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

/// Splits at NUL; the NUL that ends the last entry adds no entry.
fn split_nul(bytes: &[u8]) -> Vec<Vec<u8>> {
    let bytes = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes.split(|b| *b == 0).map(<[u8]>::to_vec).collect()
}

fn found_or_unknown<T>(value: Option<T>) -> ProcRead<T> {
    value.map_or(ProcRead::Unknown, ProcRead::Found)
}

impl Procs for SystemProcs {
    fn hostname(&self) -> String {
        fs::read_to_string(self.root.join("sys/kernel/hostname")).unwrap_or_default()
    }

    fn pids(&self) -> Result<Vec<u32>> {
        let entries = fs::read_dir(&self.root).map_err(|e| Error::io("list", &self.root, &e))?;
        let mut pids: Vec<u32> = entries
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect();
        pids.sort_unstable();
        Ok(pids)
    }

    fn stat(&self, pid: u32) -> ProcRead<ProcStat> {
        match self.read(pid, "stat") {
            ProcRead::Found(bytes) => found_or_unknown(parse_stat(&bytes)),
            ProcRead::Gone => ProcRead::Gone,
            ProcRead::Unknown => ProcRead::Unknown,
        }
    }

    fn cmdline(&self, pid: u32) -> ProcRead<Vec<Vec<u8>>> {
        self.read(pid, "cmdline").map(|b| split_nul(&b))
    }

    fn environ(&self, pid: u32) -> ProcRead<Vec<(Vec<u8>, Vec<u8>)>> {
        self.read(pid, "environ").map(|b| {
            split_nul(&b)
                .into_iter()
                .filter_map(|entry| {
                    let eq = entry.iter().position(|c| *c == b'=')?;
                    Some((entry[..eq].to_vec(), entry[eq + 1..].to_vec()))
                })
                .collect()
        })
    }

    fn pid_ns(&self, pid: u32) -> ProcRead<u64> {
        let link = self.root.join(pid.to_string()).join("ns").join("pid");
        match fs::read_link(&link) {
            Ok(target) => found_or_unknown(
                target
                    .to_str()
                    .and_then(|t| t.strip_prefix("pid:[")?.strip_suffix(']'))
                    .and_then(|n| n.parse().ok()),
            ),
            Err(e) => unreadable(&e),
        }
    }

    fn inner_pid(&self, pid: u32) -> ProcRead<u32> {
        match self.read(pid, "status") {
            ProcRead::Found(bytes) => found_or_unknown(
                bytes
                    .split(|b| *b == b'\n')
                    .find_map(|line| line.strip_prefix(b"NSpid:"))
                    .and_then(|rest| {
                        rest.split(|b| b.is_ascii_whitespace())
                            .rfind(|f| !f.is_empty())
                    })
                    .and_then(number),
            ),
            ProcRead::Gone => ProcRead::Gone,
            ProcRead::Unknown => ProcRead::Unknown,
        }
    }

    fn uid(&self, pid: u32) -> ProcRead<u32> {
        match fs::metadata(self.root.join(pid.to_string())) {
            Ok(meta) => ProcRead::Found(meta.uid()),
            Err(e) => unreadable(&e),
        }
    }

    fn own_uid(&self) -> u32 {
        rustix::process::getuid().as_raw()
    }

    /// `kill(2)`; pid 0 (no process) is `InvalidInput`.
    fn signal(&self, pid: u32, sig: Signal) -> io::Result<()> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let sig = match sig {
            Signal::Term => rustix::process::Signal::TERM,
            Signal::Kill => rustix::process::Signal::KILL,
        };
        rustix::process::kill_process(pid, sig).map_err(io::Error::from)
    }

    /// `waitpid(2)` with `WNOHANG` on `pid` alone; pid 0 is `InvalidInput`.
    fn reap(&self, pid: u32) -> io::Result<bool> {
        let own = own_children();
        if own.contains(&pid) {
            return Ok(false);
        }
        let pid = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let done = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::NOHANG)
            .map_err(io::Error::from)?;
        Ok(done.is_some())
    }

    /// A real bind, whatever `/proc` root the table reads.
    fn port_held(&self, port: Port) -> Result<bool> {
        ports::held(port)
    }

    fn port_outgoing(&self, port: Port) -> bool {
        ports::outgoing(&self.root.join("net"), port)
    }
}

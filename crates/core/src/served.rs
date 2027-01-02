//! The build the service serves (F-SVC-03), and the restart of a service
//! that serves an older one (R-SVC-02).
//!
//! `serve` records its build at its start ([`record`]), and only when it
//! runs in the unit's own cgroup: a foreground `serve` would describe a
//! build the unit does not run. A write that fails leaves the previous
//! record, with its pid, in place.
//!
//! Whoever starts or finds the service (the client's `ensure_service`,
//! `setup::unit::sync`) compares that record with the launcher's build
//! ([`is_stale`]) and restarts the unit from outside ([`restart_if_stale`]).
//! Nothing in the service restarts it: a restart asked from inside ends the
//! call that asked for it, so the unit's own process is refused one.
//!
//! Unknown never restarts. A record that is missing, cut or of another
//! process than the unit's main one, a launcher that cannot be read and a
//! user manager that does not answer all read as "cannot be told", and
//! the service keeps running whatever build it has. Read as "stale" they
//! would restart a service on every call whose record failed to write.
//!
//! A restart is deferred while a job of the service runs or a session
//! lock is held: it would cut the job, or the start or stop under way, in
//! its middle, silently. The jobs lock is held from the probe of the
//! session locks until `systemctl --user restart` answered
//! ([`locks::while_no_job`]), so no job begins between the two. Sessions
//! that run keep running: their containers live in their own scope.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsx;
use crate::locks;
use crate::paths::Paths;
use crate::run::{Cmd, Ctx, Outcome};

/// The record of the build the unit serves, in `data_dir/runtime/`; an
/// instance's unit has `served-<instance>.json` ([`path`]).
pub const SERVED_FILE: &str = "served.json";

/// What the question to the user manager may take.
const SHOW_TIMEOUT: Duration = Duration::from_secs(10);

/// What a restart may take: the stop (the service ends within its stop
/// grace) and the start. The jobs lock is held for as long.
const RESTART_TIMEOUT: Duration = Duration::from_secs(30);

/// The build the running unit serves and the process that recorded it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Served {
    pub identity: Option<String>,
    pub pid: Option<u32>,
}

/// The record of this instance's unit. Suffixed like the unit name: a
/// shared record would be overwritten by the other unit's start, the first
/// unit's build then reads as unknown and it is never restarted, silently.
pub fn path(paths: &Paths) -> PathBuf {
    let file = match paths.instance.as_str() {
        "" => SERVED_FILE.to_owned(),
        instance => format!("served-{instance}.json"),
    };
    paths.data_dir.join("runtime").join(file)
}

/// The build `launcher` is, as one string: its resolved path, inode, size
/// and mtime. A link and its target are one build. A rebuild in place keeps
/// the path and the version, so only the stat tells builds apart. None when
/// the file cannot be read.
pub fn identity(launcher: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let path = fsx::canonicalize_lax(launcher);
    let meta = fs::metadata(&path).ok()?;
    Some(format!(
        "{}:{}:{}:{}",
        path.display(),
        meta.ino(),
        meta.size(),
        meta.mtime() as i128 * 1_000_000_000 + i128::from(meta.mtime_nsec())
    ))
}

/// `pid` runs in the cgroup of this unit: a line of `<proc>/<pid>/cgroup`
/// ends in `/<unit>`.
pub fn in_unit(proc_root: &Path, pid: u32, unit: &str) -> bool {
    fs::read_to_string(proc_root.join(pid.to_string()).join("cgroup"))
        .is_ok_and(|text| text.lines().any(|line| line.ends_with(&format!("/{unit}"))))
}

fn write(ctx: &Ctx, served: &Served) -> bool {
    let path = path(&ctx.paths);
    let written = serde_json::to_vec(served)
        .map_err(|e| Error::new(Code::Internal, e.to_string()))
        .and_then(|bytes| fsx::write_atomic(&path, &bytes));
    if let Err(e) = &written {
        // The previous record stays; [`is_stale`] reads it as unknown.
        log::warn!("cannot record the served build: {}", e.detail);
    }
    written.is_ok()
}

/// Called by `serve` at its start: records the build this process runs,
/// for `pid`. Only the unit's own process writes; a foreground `serve`
/// would describe a build the unit does not run. True when the record was
/// written, false in a foreground process and when the write failed.
pub fn record(ctx: &Ctx, launcher: &Path, pid: u32, proc_root: &Path) -> bool {
    if !in_unit(proc_root, pid, &ctx.paths.unit_name()) {
        return false;
    }
    write(
        ctx,
        &Served {
            identity: identity(launcher),
            pid: Some(pid),
        },
    )
}

/// Whether the unit serves an older build than `launcher` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stale {
    /// Nothing a restart would change: no unit process runs, the unit
    /// starts another file than `launcher`, or it serves its build.
    No,
    /// The unit's main process serves another build of `launcher`'s file.
    Yes,
    /// It cannot be told, for the reason given. Never restarts.
    Unknown(String),
}

/// What [`restart_if_stale`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restart {
    /// Nothing to restart ([`Stale::No`]).
    Fresh,
    /// Staleness cannot be told ([`Stale::Unknown`]); nothing restarted.
    Unknown(String),
    /// Stale, and not restarted now, for the reason given: a job runs, a
    /// session lock is held or cannot be probed, or the caller is the
    /// unit's own process. The next caller asks again.
    Deferred(String),
    /// `systemctl --user restart` succeeded.
    Restarted,
}

/// What the user manager says of the unit.
struct UnitNow {
    /// 0 while no process of the unit runs.
    main_pid: u32,
    /// The file `ExecStart=` starts; None when the answer names none.
    exec: Option<PathBuf>,
}

/// `systemctl --user show` of the unit's main pid and start command.
fn unit_now(ctx: &Ctx) -> std::result::Result<UnitNow, String> {
    let cmd = Cmd::new("systemctl")
        .args([
            "--user",
            "show",
            "--property=MainPID",
            "--property=ExecStart",
        ])
        .arg(ctx.paths.unit_name())
        .timeout(SHOW_TIMEOUT);
    let out = match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => out,
        Outcome::Ran { status, err, .. } => {
            return Err(format!(
                "{} failed (exit {status}): {}",
                cmd.display(),
                err.trim()
            ));
        }
        Outcome::NoAnswer => return Err(format!("{} gave no answer", cmd.display())),
        Outcome::NotFound => return Err("systemctl is not installed".to_owned()),
    };
    let value = |key: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
    };
    let main_pid = value("MainPID")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .ok_or_else(|| format!("{} named no main pid", cmd.display()))?;
    Ok(UnitNow {
        main_pid,
        exec: value("ExecStart").and_then(exec_path),
    })
}

/// Whether this process is the unit's main one and the unit, drop-ins
/// included, starts `launcher`. False when the user manager does not say.
pub(crate) fn runs_here(ctx: &Ctx, launcher: &Path) -> bool {
    let same = |exec: PathBuf| fsx::canonicalize_lax(&exec) == fsx::canonicalize_lax(launcher);
    match unit_now(ctx) {
        Ok(unit) => unit.main_pid == std::process::id() && unit.exec.is_some_and(same),
        Err(why) => {
            log::info!("whether the unit runs this process: {why}");
            false
        }
    }
}

/// The file of an `ExecStart=` value as `systemctl show` prints it:
/// `{ path=<file> ; argv[]=... }`. A path holding ` ; ` is cut there.
fn exec_path(value: &str) -> Option<PathBuf> {
    let rest = value.split("path=").nth(1)?;
    let file = rest.split(" ;").next()?.trim();
    (!file.is_empty()).then(|| PathBuf::from(file))
}

/// The record, or why it cannot be read.
fn read_record(paths: &Paths) -> std::result::Result<Served, String> {
    let path = path(paths);
    let bytes = fs::read(&path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => "no record of the served build".to_owned(),
        _ => format!("cannot read {}: {e}", path.display()),
    })?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{} does not parse: {e}", path.display()))
}

/// [`Stale`] of the unit against `launcher`, and the unit's main pid.
fn look(ctx: &Ctx, launcher: &Path) -> (Stale, u32) {
    let unit = match unit_now(ctx) {
        Ok(unit) => unit,
        Err(why) => return (Stale::Unknown(why), 0),
    };
    let main = unit.main_pid;
    if main == 0 {
        return (Stale::No, 0);
    }
    let Some(exec) = unit.exec else {
        return (
            Stale::Unknown("the user manager named no start command".to_owned()),
            main,
        );
    };
    if fsx::canonicalize_lax(&exec) != fsx::canonicalize_lax(launcher) {
        // A restart starts that file again: never this launcher's build.
        return (Stale::No, main);
    }
    let Some(now) = identity(launcher) else {
        return (
            Stale::Unknown(format!("{} cannot be read", launcher.display())),
            main,
        );
    };
    let record = match read_record(&ctx.paths) {
        Ok(record) => record,
        Err(why) => return (Stale::Unknown(why), main),
    };
    if record.pid != Some(main) {
        return (
            Stale::Unknown("the record is not the running unit's".to_owned()),
            main,
        );
    }
    match record.identity {
        None => (Stale::Unknown("the record names no build".to_owned()), main),
        Some(served) if served == now => (Stale::No, main),
        Some(_) => (Stale::Yes, main),
    }
}

/// Whether the unit's running process serves an older build of
/// `launcher`'s file: the user manager names its main process and start
/// command, the record is that process's, and its build differs from what
/// `launcher` holds now. Asks `systemctl` once and reads the record;
/// changes nothing.
pub fn is_stale(ctx: &Ctx, launcher: &Path) -> Stale {
    look(ctx, launcher).0
}

/// Restarts the unit when it serves an older build of `launcher`'s file
/// ([`is_stale`]). Unknown staleness never restarts. A stale one is
/// deferred when the caller is the unit's own process; otherwise the jobs
/// lock is taken exclusive with no wait (held: deferred), every session
/// lock is probed (held or unprobed: deferred), staleness is asked again
/// (another caller may have restarted it), and `systemctl --user restart`
/// runs while the jobs lock is held. A restart that fails is
/// `Code::UnitFailed`, one `systemctl` gave no answer to `Code::NoAnswer`.
pub fn restart_if_stale(ctx: &Ctx, launcher: &Path) -> Result<Restart> {
    let main = match look(ctx, launcher) {
        (Stale::No, _) => return Ok(Restart::Fresh),
        (Stale::Unknown(why), _) => return Ok(Restart::Unknown(why)),
        (Stale::Yes, main) => main,
    };
    if main == std::process::id() {
        return Ok(Restart::Deferred(
            "asked by the service itself; a restart would end the call".to_owned(),
        ));
    }
    let probe = || match locks::held_sandboxes(ctx)?.as_slice() {
        [] => Ok(()),
        held => Err(Error::new(
            Code::SessionRunning,
            format!(
                "a session is starting or stopping ({})",
                held.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    };
    let act = || match is_stale(ctx, launcher) {
        Stale::Yes => restart(ctx),
        Stale::No => Ok(Restart::Fresh),
        Stale::Unknown(why) => Ok(Restart::Unknown(why)),
    };
    match locks::while_no_job(ctx, probe, act) {
        Ok(Some(done)) => done,
        Ok(None) => Ok(Restart::Deferred("a job of the service runs".to_owned())),
        Err(e) => Ok(Restart::Deferred(e.detail)),
    }
}

/// The answer `client::ensure_service` wants from its restart closure:
/// true when [`restart_if_stale`] restarted the unit or failed trying, so
/// the socket gets its wait to answer again; false for fresh, unknown or
/// deferred. Every production caller of `ensure_service` passes this, so
/// the mapping lives once (the client may not call the core's served
/// record itself, its layering pin says so). Blocks: runs `systemctl`.
pub fn restarted_for_client(ctx: &Ctx, launcher: &Path) -> bool {
    match restart_if_stale(ctx, launcher) {
        Ok(Restart::Restarted) => true,
        Err(e) => {
            log::warn!("restarting a stale service: {}", e.detail);
            true
        }
        Ok(Restart::Fresh | Restart::Unknown(_) | Restart::Deferred(_)) => false,
    }
}

fn restart(ctx: &Ctx) -> Result<Restart> {
    let cmd = Cmd::new("systemctl")
        .args(["--user", "restart"])
        .arg(ctx.paths.unit_name())
        .timeout(RESTART_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Ok(Restart::Restarted),
        Outcome::Ran { status, err, .. } => Err(Error::new(
            Code::UnitFailed,
            format!("{} failed (exit {status}): {}", cmd.display(), err.trim()),
        )),
        Outcome::NoAnswer => Err(Error::new(
            Code::NoAnswer,
            format!(
                "{} gave no answer; whether the service restarted cannot be told",
                cmd.display()
            ),
        )),
        Outcome::NotFound => Err(Error::new(Code::UnitFailed, "systemctl is not installed")),
    }
}

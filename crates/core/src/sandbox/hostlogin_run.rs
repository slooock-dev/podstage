//! The host login as one job, for a local caller of the service
//! (design section 0, F-SBX-09): the prepare of [`hostlogin`], the
//! sandbox's Steam started as a transient unit of the user manager, the
//! wait for it to end, and the finish on every way out.
//!
//! The Steam runs as `systemd-run --user --collect --wait`, so it opens on
//! the desktop in the user manager's display environment and not in the
//! service's. While it runs, a second thread reads the lease every
//! [`POLL`]: a lease records its Steam's sighting only on a read, and one
//! never read runs out after `lease::WAIT` while the person still types,
//! after which the finish answers `lease_ended` (silently: the login
//! itself worked).
//!
//! The finish runs after the unit ended, also when it failed to start or
//! the job thread unwinds (`Finish`). A service that stops during the
//! wait ends no Steam: it keeps running in its unit and its lease follows
//! the rules of `hostlogin::sweep_leases`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use podstage_proto::api::{HostLoginDone, HostLoginFinish, HostLoginLaunch, HostLoginPrepare};
use podstage_proto::{Blocker, Code, Sid};

use crate::error::{Error, Result};
use crate::lease::{self, State};
use crate::run::{Caller, Cmd, Ctx, Outcome, Progress};
use crate::steam::procs;

use super::hostlogin;

/// How long the job waits for the Steam of the login to end. Past it the
/// finish answers `sandbox_steam_open` and the lease gates until that
/// Steam closes.
pub const WAIT: Duration = Duration::from_secs(12 * 3600);

/// How often the lease is read while the Steam runs, in real time: the
/// read is what records its sighting.
pub const POLL: Duration = Duration::from_secs(2);

/// How often, and how far apart, a finish after Steam's exit is tried
/// again while its helpers are still on their way out.
const SETTLE_TRIES: u32 = 5;
const SETTLE_PAUSE: Duration = Duration::from_secs(2);

/// The status systemd gives a unit whose program could not be executed.
const EXIT_EXEC: i32 = 203;

/// What asking the user manager for its environment may take.
const ENV_TIMEOUT: Duration = Duration::from_secs(10);

/// `Code::NoDisplay` unless the user manager holds a display
/// (`WAYLAND_DISPLAY` or `DISPLAY`, not empty), where a unit's Steam would
/// open; also when the manager cannot be asked. `Code::NoAnswer` when it
/// gives no answer.
pub fn display(ctx: &Ctx) -> Result<()> {
    let cmd = Cmd::new("systemctl")
        .args(["--user", "show-environment"])
        .timeout(ENV_TIMEOUT);
    let no_display = |why: &str| {
        Error::new(
            Code::NoDisplay,
            format!("the host login needs a desktop session: {why}"),
        )
    };
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => {
            let shown = out.lines().any(|line| {
                ["WAYLAND_DISPLAY=", "DISPLAY="]
                    .iter()
                    .any(|key| line.strip_prefix(key).is_some_and(|v| !v.is_empty()))
            });
            if shown {
                Ok(())
            } else {
                Err(no_display(
                    "the user manager holds neither WAYLAND_DISPLAY nor DISPLAY",
                ))
            }
        }
        Outcome::Ran { status, err, .. } => Err(no_display(&format!(
            "systemctl --user show-environment failed (exit {status}): {}",
            err.trim()
        ))),
        Outcome::NotFound => Err(no_display("systemctl is not installed")),
        Outcome::NoAnswer => Err(Error::new(
            Code::NoAnswer,
            "the user manager gave no answer about its environment",
        )),
    }
}

/// The refusals of [`run`] before a job starts: no display ([`display`]),
/// then the refusals and blockers of `hostlogin::check` for a local caller
/// with no answers.
pub fn check(ctx: &Ctx, sid: &Sid) -> Result<Vec<Blocker>> {
    display(ctx)?;
    hostlogin::check(ctx, sid, &Caller::Local, &HostLoginPrepare::default())
}

/// The host login of `sid`: [`display`], `hostlogin::prepare` (no
/// answers), the Steam it answers as the unit
/// `podstage-login-<sid>`, the wait for it to end (at most [`WAIT`]), then
/// `hostlogin::finish`, which runs on every way out once the prepare took
/// the lease. Answers the finish's result; `Code::UnitFailed` (after the
/// finish) when `systemd-run` is missing or the unit did not start. After
/// [`WAIT`] the finish answers `Code::SandboxSteamOpen` while that Steam
/// runs, `Code::LeaseEnded` when it was never seen.
pub fn run(ctx: &Ctx, sid: &Sid, progress: &dyn Progress) -> Result<HostLoginDone> {
    display(ctx)?;
    let req = HostLoginPrepare::default();
    let launch = hostlogin::prepare(ctx, sid, &Caller::Local, &req, progress)?;
    let mut finish = Finish {
        ctx,
        sid,
        lease: Some(launch.lease.clone()),
        progress,
    };
    let ran = steam(ctx, sid, &launch, progress);
    let done = finish.now(matches!(ran, Ok(true)));
    match (ran, done) {
        (Ok(_), done) => done,
        (Err(e), Ok(_)) => Err(e),
        // The finish's reason goes with the start's: a lease it could not
        // end gates the sandbox's starts until its wait is over, and
        // nothing else would say why.
        (Err(mut e), Err(f)) => {
            log::warn!("host login of {sid}: the finish after a failed start failed: {f}");
            e.detail = format!(
                "{}; the finish failed too ({}): {}",
                e.detail,
                f.code.as_str(),
                f.detail
            );
            Err(e)
        }
    }
}

/// Starts the Steam of `launch` as a unit and waits for its end. True once
/// it ran and ended (its exit status is a line), false after [`WAIT`].
fn steam(ctx: &Ctx, sid: &Sid, launch: &HostLoginLaunch, progress: &dyn Progress) -> Result<bool> {
    let Some(home) = launch.env.get("HOME").map(PathBuf::from) else {
        return Err(Error::new(
            Code::Internal,
            "the host login's environment has no HOME",
        ));
    };
    let mut cmd = Cmd::new("systemd-run").args([
        "--user".to_owned(),
        "--collect".to_owned(),
        "--wait".to_owned(),
        "--quiet".to_owned(),
        format!("--unit={}", ctx.paths.host_login_unit_name(sid)),
        format!("--description=podstage host login of {sid}"),
    ]);
    for (key, value) in &launch.env {
        cmd = cmd.arg(format!("--setenv={key}={value}"));
    }
    cmd = cmd.arg("--").args(&launch.argv).timeout(WAIT);
    progress.step("Steam opens on the desktop; sign in, then close Steam");
    let outcome = thread::scope(|s| {
        let (stop, stopped) = mpsc::channel::<()>();
        s.spawn(|| watch(ctx, sid, &home, stopped));
        let outcome = ctx.run.run(&cmd);
        drop(stop);
        outcome
    });
    // With `--wait` systemd-run exits with the status of the unit's
    // process and prints only its own failures (`--quiet`); Steam's output
    // goes to the journal.
    match outcome {
        Outcome::Ran { status: 0, .. } => Ok(true),
        Outcome::Ran { status, err, .. } if !err.trim().is_empty() => Err(unit_failed(format!(
            "systemd-run failed (exit {status}): {}",
            err.trim()
        ))),
        Outcome::Ran {
            status: EXIT_EXEC, ..
        } => Err(unit_failed(format!(
            "{} could not be executed (exit {EXIT_EXEC})",
            launch.argv.join(" ")
        ))),
        Outcome::Ran { status, .. } => {
            progress.step(&format!("Steam exited with status {status}"));
            Ok(true)
        }
        Outcome::NotFound => Err(unit_failed("systemd-run is not installed".to_owned())),
        Outcome::NoAnswer => {
            progress.step(&format!(
                "Steam still runs after {} hours; the login stays open until it closes",
                WAIT.as_secs() / 3600
            ));
            Ok(false)
        }
    }
}

/// Reads the lease of `sid` every [`POLL`] until `stopped` ends or the
/// lease no longer waits for its Steam: the read records its sighting.
fn watch(ctx: &Ctx, sid: &Sid, home: &Path, stopped: Receiver<()>) {
    loop {
        match stopped.recv_timeout(POLL) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
        match lease::read(ctx, sid, procs::sandbox_steam_open(ctx, home)) {
            Ok(State::Waiting { .. }) => {}
            Ok(State::Seen { .. } | State::Ended { .. } | State::None) => return,
            Err(e) => log::debug!("host login of {sid}: lease not read: {}", e.detail),
        }
    }
}

fn unit_failed(detail: String) -> Error {
    Error::new(
        Code::UnitFailed,
        format!("the Steam of the host login did not start: {detail}"),
    )
}

/// The finish of a host login whose prepare took `lease`: run by
/// [`Finish::now`], or when the job thread unwinds before that.
struct Finish<'a> {
    ctx: &'a Ctx,
    sid: &'a Sid,
    lease: Option<String>,
    progress: &'a dyn Progress,
}

impl Finish<'_> {
    /// `hostlogin::finish` of the lease. After a Steam that ran and ended
    /// (`exited`), `Code::SandboxSteamOpen` is tried again for a while: its
    /// helpers may still be on their way out.
    fn now(&mut self, exited: bool) -> Result<HostLoginDone> {
        let req = HostLoginFinish {
            lease: self.lease.take().unwrap_or_default(),
        };
        let mut tries = if exited { SETTLE_TRIES } else { 0 };
        loop {
            match hostlogin::finish(self.ctx, self.sid, &req, self.progress) {
                Err(e) if e.code == Code::SandboxSteamOpen && tries > 0 => {
                    tries -= 1;
                    self.ctx.clock.sleep(SETTLE_PAUSE);
                }
                done => return done,
            }
        }
    }
}

impl Drop for Finish<'_> {
    fn drop(&mut self) {
        if self.lease.is_some()
            && let Err(e) = self.now(false)
        {
            log::warn!("host login of {}: finish after an abort: {e}", self.sid);
        }
    }
}

//! The runtime session (`Sid::RUNTIME`, container
//! `podstage-session-_runtime`): `runtime start --home DIR --mode
//! healthcheck|shell` from the local CLI, live without a stream (design
//! 6.11). It runs no streamer, so it skips the contract label gate and
//! sends no `hello`; it starts only while no session runs, and no session
//! starts while it runs (`other_session`).
//!
//! `healthcheck` runs in the foreground under the session lock: its lines
//! go to the caller's progress, its status is the result. podman kills
//! it after [`HEALTHCHECK_LIMIT`] (`--timeout`, held by conmon, also when
//! this process is gone); the runner gives up after [`HEALTHCHECK_WAIT`]
//! and the container is stopped by its id. Without the limit a hung check
//! keeps `other_session` on every later start. `shell` runs attached
//! (R-RUN-08): the session lock is held until the container runs, the
//! shell ends, or [`ATTACHED_WAIT`] passes, then released while the shell
//! goes on, and the state is removed with the start's owner once it ends.
//! A signal to the caller's process group (an interrupt at the terminal)
//! reaches podman too: the run is in that group.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use podstage_proto::api::{Origin, StartRequest};
use podstage_proto::{Code, Sid};

use crate::config::{self, Surface};
use crate::error::{Error, Result};
use crate::locks;
use crate::podman::argv::{self, HEALTHCHECK_LIMIT, Host, Mode, Parts, RunSpec};
use crate::podman::calls::{self, Inspect, Stopped};
use crate::podman::cgroup;
use crate::run::{Attached, Caller, Cmd, Ctx, Outcome, Progress, Stream};
use crate::session::files;

use super::super::state::{self, Record};
use super::super::{Kind, gates, way};
use super::{begin, listed, new_owner};

/// How long an attached start holds the session lock at most while its
/// container does not run yet (R-RUN-08).
pub const ATTACHED_WAIT: Duration = Duration::from_secs(60);
/// One look of that wait per this.
const ATTACHED_POLL: Duration = Duration::from_millis(100);
/// What one look waits for podman's answer.
const ATTACHED_INSPECT: Duration = Duration::from_secs(3);
/// What the healthcheck's `podman run` is waited for: past the
/// container's own limit, so podman reports the kill first.
pub const HEALTHCHECK_WAIT: Duration = Duration::from_secs(HEALTHCHECK_LIMIT.as_secs() + 30);
/// What the runner keeps of the healthcheck's output; every line reaches
/// the progress anyway.
const HEALTHCHECK_OUTPUT: usize = 64 * 1024;

/// A start of the runtime session: its HOME (absolute, existing, no
/// system folder, no folder of this program), its mode, and variables for
/// the container, any the host does not set itself.
#[derive(Debug, Clone)]
pub struct RuntimeStart {
    pub home: PathBuf,
    pub mode: Mode,
    pub env: BTreeMap<String, String>,
}

/// A runtime session that ran: `container` is its name (podman prints no
/// id for a run in the foreground); `exit` the run's exit code, the
/// container's, or podman's own (125 to 127, 255 after the limit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeRun {
    pub container: String,
    pub since: u64,
    pub exit: Option<i32>,
}

/// [`runtime_on`] on this host.
pub fn runtime(
    ctx: &Ctx,
    caller: Caller,
    start: &RuntimeStart,
    progress: &dyn Progress,
) -> Result<RuntimeRun> {
    runtime_on(ctx, caller, start, progress, &Host::this(ctx))
}

/// Starts the runtime session with the host `on`: the local caller only
/// (`Code::Forbidden`), `healthcheck` or `shell` only (`Code::Invalid`);
/// the session lock of `_runtime`; under the admission lock one listing,
/// the gates (`Code::Blocked`: `other_session` while anything runs, the
/// image, the GPU; no contract label asked) and the reservation; the share
/// dir emptied, the arguments (which judge the HOME), the binary staged
/// into the HOME, a dead own container removed, and the run. Any error
/// after the reservation removes only this start's state, but for a
/// container that may still run.
pub fn runtime_on(
    ctx: &Ctx,
    caller: Caller,
    start: &RuntimeStart,
    progress: &dyn Progress,
    on: &Host,
) -> Result<RuntimeRun> {
    if !matches!(caller, Caller::Local) {
        return Err(Error::new(
            Code::Forbidden,
            "the runtime session starts from the local command line only",
        ));
    }
    if start.mode == Mode::Stream {
        return Err(Error::new(
            Code::Invalid,
            "the runtime session runs healthcheck or shell; a stream starts in a sandbox",
        ));
    }
    let sid = &Sid::RUNTIME;
    let _way = way::first(ctx, progress)?;
    let owner = new_owner()?;
    let guard = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    let cfg = config::load(ctx)?;
    let req = StartRequest {
        sandbox: sid.clone(),
        resolution: None,
        surface: None,
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
        leave_out_taken_over: false,
        game: None,
    };
    let facts = gates::facts(ctx, &cfg, sid, &req, caller)?;
    let since = ctx.unix_secs();
    let record = Record {
        owner: owner.clone(),
        started: since,
        origin: Origin::Surface,
        kind: Kind::Play,
        surface: Surface::Bigpicture,
        resolution: String::new(),
        container: None,
        home: start.home.clone(),
        library_rw: false,
        writes: Some(vec![start.home.clone()]),
        prefixes: Vec::new(),
        kept: Vec::new(),
        app: None,
        ends_with_app: false,
        // No PS_MOUSE_KEYBOARD: the streamer passes them.
        mouse_keyboard: true,
        lan: None,
    };
    let mut podman = None;
    gates::admit(
        ctx,
        &cfg,
        sid,
        Kind::Play,
        facts,
        || {
            let (sessions, listing, running) = listed(ctx, Some(sid), false);
            podman = running;
            Ok((sessions, listing))
        },
        || state::save(ctx, sid, &record),
    )?;
    let prepared = (|| {
        files::runtime_share(ctx)?;
        let parts = Parts::runtime(start.home.clone(), start.env.clone());
        // The arguments judge the HOME before the binary is staged in it.
        files::stage_session_binary(ctx)?;
        let spec = argv::gather_at(ctx, &cfg, sid, start.mode, parts, on)?;
        files::stage_binary(ctx, &spec.home)?;
        argv::prepare(&spec)?;
        begin::clear_dead(ctx, sid, podman.as_ref())?;
        Ok(spec)
    })();
    let spec = match prepared {
        Ok(spec) => spec,
        Err(e) => {
            clear(ctx, sid, &owner);
            return Err(e);
        }
    };
    progress.step(&format!("runtime session: {}", start.mode.as_str()));
    if !spec.attach {
        let exit = match healthcheck(ctx, &spec, &owner, progress) {
            Ok(exit) => exit,
            Err(e) => {
                // A hung check removed the state itself once it was stopped.
                if e.code != Code::NoAnswer {
                    clear(ctx, sid, &owner);
                }
                return Err(e);
            }
        };
        clear(ctx, sid, &owner);
        drop(guard);
        return Ok(RuntimeRun {
            container: spec.container.clone(),
            since,
            exit: Some(exit),
        });
    }
    let exit = attached(ctx, &spec, guard);
    clear(ctx, sid, &owner);
    Ok(RuntimeRun {
        container: spec.container.clone(),
        since,
        exit: Some(exit?),
    })
}

/// Runs `spec` attached on a thread of its own while this one holds
/// `guard` until podman says the container runs, the run ends, or
/// [`ATTACHED_WAIT`] passes on the context's clock; then the lock goes and
/// this waits for the run. Its exit code; `Code::SessionDied` when podman
/// could not be started or not waited for.
fn attached(ctx: &Ctx, spec: &RunSpec, guard: locks::SandboxGuard) -> Result<i32> {
    cgroup::weigh(ctx, spec.cgroup_parent);
    let (plain, scoped) = begin::commands(ctx, spec);
    let ended = thread::scope(|s| {
        let run = s.spawn(|| match scoped {
            Some(scoped) => match ctx.run.run_attached(&scoped, None) {
                Attached::NotStarted(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    ctx.run.run_attached(&plain, None)
                }
                other => other,
            },
            None => ctx.run.run_attached(&plain, None),
        });
        // Time, not a count of looks: a silent podman makes each look last
        // its answer wait, and the lock would be held far past the bound.
        let deadline = ctx.clock.now() + ATTACHED_WAIT;
        while !run.is_finished()
            && ctx.clock.now() < deadline
            && calls::inspect(ctx, &spec.container, ATTACHED_INSPECT) != Inspect::Running
        {
            ctx.clock.sleep(ATTACHED_POLL);
        }
        drop(guard);
        run.join()
    });
    match ended {
        Ok(Attached::Exited(code)) => Ok(code),
        Ok(Attached::NotStarted(e)) => Err(Error::new(
            Code::SessionDied,
            format!("podman could not be started: {e}"),
        )),
        Ok(Attached::Unwaited(e)) => Err(Error::new(
            Code::SessionDied,
            format!("the end of podman could not be waited for: {e}"),
        )),
        Err(_) => Err(Error::new(
            Code::Internal,
            "the thread of the attached run ended without its exit code",
        )),
    }
}

/// Runs the healthcheck of `spec` in the foreground, each line of its
/// output to `progress`, and waits [`HEALTHCHECK_WAIT`] for its end: its
/// exit code. `Code::SessionDied` when podman cannot be started. No end in
/// time: the container this instance runs as `_runtime` (podman's
/// listing, under the session lock) is stopped by its id without grace
/// and the state removed, `Code::NoAnswer`; a podman that does not answer
/// the listing or the stop leaves the state, as the container may run.
fn healthcheck(ctx: &Ctx, spec: &RunSpec, owner: &str, progress: &dyn Progress) -> Result<i32> {
    let (plain, scoped) = begin::commands(ctx, spec);
    let mut line = |_: Stream, bytes: &[u8]| progress.step(&String::from_utf8_lossy(bytes));
    let mut run = |cmd: Cmd| {
        ctx.run.run_lines(
            &cmd.timeout(HEALTHCHECK_WAIT).max_output(HEALTHCHECK_OUTPUT),
            &mut line,
        )
    };
    let outcome = match scoped {
        Some(scoped) => match run(scoped) {
            Outcome::NotFound => run(plain),
            other => other,
        },
        None => run(plain),
    };
    match outcome {
        Outcome::Ran { status, .. } => Ok(status),
        Outcome::NotFound => Err(Error::new(
            Code::SessionDied,
            "podman is not installed; the healthcheck cannot run",
        )),
        Outcome::NoAnswer => Err(hung(ctx, spec, owner)),
    }
}

/// The healthcheck did not end within [`HEALTHCHECK_WAIT`]: stops what
/// runs as `_runtime` by its id and removes `owner`'s state once podman
/// confirmed it; the error to report.
fn hung(ctx: &Ctx, spec: &RunSpec, owner: &str) -> Error {
    let sid = &Sid::RUNTIME;
    let stopped = match calls::ps_sessions(ctx) {
        Ok(rows) => rows
            .iter()
            .filter(|row| row.sid == *sid && row.live())
            .all(|row| {
                matches!(
                    calls::stop(ctx, &row.id, 0),
                    Stopped::Done | Stopped::Absent
                )
            }),
        Err(e) => {
            log::warn!("{sid}: podman's listing after the hung healthcheck: {e}");
            false
        }
    };
    let what = if stopped {
        clear(ctx, sid, owner);
        "it is stopped"
    } else {
        "it may still run; stop the runtime session"
    };
    Error::new(
        Code::NoAnswer,
        format!(
            "the healthcheck did not end within {} s; {what}",
            HEALTHCHECK_WAIT.as_secs()
        ),
    )
    .with("container", spec.container.as_str())
}

/// Removes `owner`'s state of the runtime session; a failure is logged,
/// the reap removes the state once the container is gone.
fn clear(ctx: &Ctx, sid: &Sid, owner: &str) {
    if let Err(e) = state::clear(ctx, sid, Some(owner)) {
        log::warn!("{sid}: the state of the runtime session stays: {e}");
    }
}

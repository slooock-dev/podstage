//! The service's part of an uninstall: the refusals that hold now, then
//! the hand-off to a transient user unit that runs
//! `<launcher> uninstall --yes [--sandboxes] [--shared]` after
//! [`HANDOFF_DELAY_S`], outside the service it removes; and the root part
//! staged for `elevate::run` ([`staged`]), which a local caller runs before
//! the hand-off: the unit stops the service, and a `pkexec` of it with it.
//! The sessions stop before the root part ([`root_run`]): a stop that
//! fails after the rules and ports went would leave a running install
//! without them.

use std::time::Duration;

use podstage_proto::api::{RootRun, SidList, UninstallHandoff, UninstallRequest};
use podstage_proto::{Code, Sid};

use super::super::elevate::{self, Staged};
use super::super::{Install, plain_path, service_env, shell};
use super::guard::Live;
use super::{Root, guard, root};
use crate::doctor::Host;
use crate::error::{Error, Result};
use crate::run::{Cmd, Ctx, Outcome, Progress};

/// The wait before a handed-off uninstall starts: long enough for the
/// service that schedules it to answer the page.
pub const HANDOFF_DELAY_S: u32 = 5;

/// Hands the uninstall of `req` to a transient user unit; the root part
/// comes back as one line, run after that. The argv carries `--sandboxes`
/// and `--shared` exactly when `req` sets them, and with `--sandboxes` the
/// confirmed ids as `--sandbox-ids=a,b`. Refused, in this order:
///
/// - `sandboxes` without `sandbox_ids` (`Code::Invalid`);
/// - a job, a start under way or a session of the version before that may
///   use what goes (`guard::sessions`, the guard the run applies again),
///   before the firewall is asked; a running session of this instance
///   does not refuse, the run stops it first;
/// - when `req` takes the sandboxes, any confirmed one the removal would
///   refuse once its session stopped (`guard::sandboxes`): nothing is
///   scheduled then;
/// - an uninstall already scheduled (`Code::UninstallScheduled`);
/// - a launcher a unit cannot carry (`Code::Invalid`), and a failed
///   `systemd-run` (`Code::HandoffFailed`).
pub fn hand_off(ctx: &Ctx, host: &Host, req: &UninstallRequest) -> Result<UninstallHandoff> {
    let confirmed = guard::confirmed(req)?;
    guard::sessions(ctx, req, root::removes_rules(ctx, host), Live::Stops)?;
    if let Some(ids) = confirmed {
        guard::sandboxes(ctx, ids, Live::Stops)?;
    }
    let root = Root::find(ctx, host);
    let unit = ctx.paths.uninstall_unit_name();
    match scheduled(ctx) {
        Ok(true) => return Err(already_scheduled()),
        Ok(false) => {}
        Err(why) => return Err(handoff_failed(&why)),
    }
    let steps = root.steps(req);
    let install = Install::of(&ctx.paths);
    let launcher = plain_path(install.launcher()?)?;
    let mut cmd = Cmd::new("systemd-run").args([
        "--user".to_owned(),
        "--collect".to_owned(),
        "--quiet".to_owned(),
        format!("--unit={unit}"),
        format!("--on-active={HANDOFF_DELAY_S}"),
    ]);
    for (key, value) in service_env(&ctx.paths) {
        cmd = cmd.arg(format!("--setenv={key}={value}"));
    }
    cmd = cmd.args(["--", launcher, "uninstall", "--yes"]);
    if let Some(ids) = confirmed {
        let ids = SidList(ids.to_vec());
        cmd = cmd.arg("--sandboxes").arg(format!("--sandbox-ids={ids}"));
    }
    if req.shared {
        cmd = cmd.arg("--shared");
    }
    match ctx.run.run(&cmd.timeout(Duration::from_secs(30))) {
        Outcome::Ran { status: 0, .. } => Ok(UninstallHandoff {
            commands: shell::sudo(&steps),
            root_shell: (!steps.is_empty()).then(|| shell::chain(&steps)),
            unit,
            delay_s: HANDOFF_DELAY_S,
        }),
        Outcome::Ran { status, err, .. } => Err(handoff_failed(&format!(
            "systemd-run failed (exit {status}): {}",
            err.trim()
        ))),
        Outcome::NoAnswer => Err(handoff_failed("systemd-run gave no answer")),
        Outcome::NotFound => Err(handoff_failed("systemd-run is not installed")),
    }
}

/// The refusals of the root part's run that change nothing, in the
/// hand-off's order: `sandboxes` without `sandbox_ids` (`Code::Invalid`), a
/// job, a start under way or a session of the version before that may use
/// what goes (`guard::sessions`), any confirmed sandbox the removal would
/// refuse once its session stopped (`guard::sandboxes`), and an uninstall
/// already scheduled (`Code::UninstallScheduled`; `Code::NoAnswer` when the
/// user manager does not tell). A refusal the hand-off would give after
/// the root part ran would leave the service without its rules and ports.
/// A running session of this instance passes: [`root_run`] stops it before
/// any root step.
pub fn check_root(ctx: &Ctx, host: &Host, req: &UninstallRequest) -> Result<()> {
    let confirmed = guard::confirmed(req)?;
    guard::sessions(ctx, req, root::removes_rules(ctx, host), Live::Stops)?;
    root_guards(ctx, confirmed, Live::Stops)
}

/// Runs the root part of `req` through `elevate::run` once every session
/// stopped: first the refusals of [`staged`] that hold with the sessions
/// let pass, then `guard::stop_sessions` (a session that does not stop,
/// or whose final save reconcile fails, refuses before any root step, and
/// nothing was removed then), then [`staged`], which refuses a session
/// started since.
pub fn root_run(
    ctx: &Ctx,
    host: &Host,
    req: &UninstallRequest,
    progress: &dyn Progress,
) -> Result<RootRun> {
    root_checks(ctx, host, req, Live::Stops)?;
    guard::stop_sessions(ctx, "nothing was removed")?;
    let staged = staged(ctx, host, req)?;
    progress.step("authenticate in the system's dialog");
    elevate::run(ctx, &staged)
}

/// The root part of the uninstall of `req` as the host holds it now (the
/// steps of `UninstallHandoff.root_shell`), staged for `elevate::run`.
/// Refuses as [`check_root`] once more, the probe for a job aside (the
/// caller is that job): what changed since the route's check stops the
/// line before the dialog, a session that runs now included.
/// `Code::NothingToFix` when it has no root part.
pub fn staged(ctx: &Ctx, host: &Host, req: &UninstallRequest) -> Result<Staged> {
    Staged::uninstall(&root_checks(ctx, host, req, Live::Refuses)?)
}

/// The refusals of [`staged`] with `sessions` for a running session, and
/// its root steps.
fn root_checks(
    ctx: &Ctx,
    host: &Host,
    req: &UninstallRequest,
    sessions: Live,
) -> Result<Vec<Vec<String>>> {
    let confirmed = guard::confirmed(req)?;
    guard::running(ctx, req, root::removes_rules(ctx, host), sessions)?;
    root_guards(ctx, confirmed, sessions)?;
    let steps = Root::find(ctx, host).steps(req);
    if steps.is_empty() {
        return Err(Error::new(
            Code::NothingToFix,
            "the uninstall has no root part",
        ));
    }
    Ok(steps)
}

/// The sandboxes `confirmed` takes ([`guard::sandboxes`]), then an
/// uninstall already scheduled.
fn root_guards(ctx: &Ctx, confirmed: Option<&[Sid]>, sessions: Live) -> Result<()> {
    if let Some(ids) = confirmed {
        guard::sandboxes(ctx, ids, sessions)?;
    }
    match scheduled(ctx) {
        Ok(true) => Err(already_scheduled()),
        Ok(false) => Ok(()),
        Err(why) => Err(Error::new(
            Code::NoAnswer,
            format!("whether an uninstall is scheduled cannot be told: {why}"),
        )),
    }
}

/// Whether the transient unit of an uninstall is active (scheduled or
/// running); the reason when the user manager does not tell.
fn scheduled(ctx: &Ctx) -> std::result::Result<bool, String> {
    let unit = ctx.paths.uninstall_unit_name();
    let active = Cmd::new("systemctl")
        .args([
            "--user",
            "is-active",
            &format!("{unit}.timer"),
            &format!("{unit}.service"),
        ])
        .timeout(Duration::from_secs(10));
    match ctx.run.run(&active) {
        Outcome::Ran { status: 0, .. } => Ok(true),
        Outcome::Ran { .. } => Ok(false),
        Outcome::NoAnswer => Err("systemctl gave no answer".to_owned()),
        Outcome::NotFound => Err("systemctl is not installed".to_owned()),
    }
}

fn already_scheduled() -> Error {
    Error::new(
        Code::UninstallScheduled,
        "an uninstall is already scheduled",
    )
}

fn handoff_failed(why: &str) -> Error {
    Error::new(
        Code::HandoffFailed,
        format!("the uninstall could not be scheduled: {why}"),
    )
}

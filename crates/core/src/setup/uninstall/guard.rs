//! The refusals of an uninstall that hold before anything is removed,
//! shared by the service's hand-off, the root part and the run: the jobs
//! and the starts under way that may use what goes, and each sandbox's own
//! checks; and the stop of every session before anything is removed
//! ([`stop_sessions`]). The run checks again what the hand-off checked:
//! the unit starts it seconds later, and the CLI runs it without a
//! hand-off.
//!
//! Where the caller stops the sessions next ([`Live::Stops`]: the hand-off,
//! whose run stops them, the run, and the root part's start check, whose
//! job stops them before the dialog) a running session of this instance
//! refuses nothing; the checks after a stop refuse one ([`Live::Refuses`]). A stop that fails, or whose
//! final save reconcile fails, refuses before anything is removed. The
//! session probes ([`live`]) read no config: an uninstall that keeps the
//! sandboxes runs on a config that cannot be read, and a sandbox the
//! config no longer names is covered too.

use std::time::Duration;

use podstage_proto::api::UninstallRequest;
use podstage_proto::{Code, Sid};
use serde_json::Value;

use super::super::invalid;
use crate::config;
use crate::error::{Error, Result};
use crate::locks;
use crate::podman::calls::{self, Inspect, OLD_CONTAINER, PsRow};
use crate::run::Ctx;
use crate::sandbox;
use crate::session::lifecycle::{self, StopReport};
use crate::session::state;

/// What the question about the older version's session may take.
const OTHER_SESSION_WAIT: Duration = Duration::from_secs(15);

/// The sandboxes the person confirmed, when `req` takes them.
/// `Code::Invalid` (field `sandbox_ids`) when it takes them without the
/// list: what it would remove was never seen.
pub(super) fn confirmed(req: &UninstallRequest) -> Result<Option<&[Sid]>> {
    if !req.sandboxes {
        return Ok(None);
    }
    match &req.sandbox_ids {
        Some(list) => Ok(Some(&list.0)),
        None => Err(invalid(
            "sandbox_ids",
            "required with sandboxes: the sandboxes to remove, as the inventory lists them",
        )),
    }
}

/// The refusal while a job of the service runs.
pub(super) fn job_runs() -> Error {
    Error::new(
        Code::Busy,
        "a job of the service runs, and the uninstall stops the service; try again once it \
         ended",
    )
}

/// What a running session of this instance does to a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Live {
    /// It passes: the caller stops it next ([`stop_sessions`]).
    Stops,
    /// It refuses (`Code::SessionRunning`): nothing stops it before the
    /// caller goes on.
    Refuses,
}

/// Refuses, in this order:
///
/// - a job of the service (`Code::Busy`): the run stops the service, and
///   the job with it;
/// - a start or stop under way, and a podman that cannot list the sessions
///   ([`live`]); with [`Live::Refuses`] a running session of this instance
///   too ([`idle`]);
/// - a session of the version before this one (`Code::OtherSession`, and
///   `Code::NoAnswer` when podman does not answer for it), when `req` sets
///   an option or the root part removes the owner rule or the modules file
///   (`removes_rules`): those it may be using. Otherwise the uninstall
///   touches only this version's unit, entries and images, and that
///   session is not asked about.
///
/// Reads no firewall: the hand-off refuses before it asks one.
pub(super) fn sessions(
    ctx: &Ctx,
    req: &UninstallRequest,
    removes_rules: bool,
    sessions: Live,
) -> Result<()> {
    if locks::jobs_busy(ctx) {
        return Err(job_runs());
    }
    running(ctx, req, removes_rules, sessions)
}

/// [`sessions`] without the probe for a job: for a job of the service,
/// which holds the jobs lock itself and would find itself.
pub(super) fn running(
    ctx: &Ctx,
    req: &UninstallRequest,
    removes_rules: bool,
    sessions: Live,
) -> Result<()> {
    match sessions {
        Live::Stops => live(ctx).map(drop)?,
        Live::Refuses => idle(ctx)?,
    }
    if !(req.shared || req.sandboxes || removes_rules) {
        return Ok(());
    }
    match calls::inspect(ctx, OLD_CONTAINER, OTHER_SESSION_WAIT) {
        Inspect::Running => Err(Error::new(
            Code::OtherSession,
            "a session of another podstage version runs; stop it before removing what it \
             may use",
        )
        .with("container", OLD_CONTAINER)),
        Inspect::NoAnswer => Err(Error::new(
            Code::NoAnswer,
            format!("podman gave no answer about the container {OLD_CONTAINER}"),
        )
        .with("container", OLD_CONTAINER)),
        Inspect::Dead | Inspect::Absent => Ok(()),
    }
}

/// The sandboxes whose session of this instance runs, reading no config.
/// Refused first: a start or stop under way ([`starts`]), which has no
/// container yet or is in its middle; then a podman that is missing or
/// cannot list the sessions (`Code::NoAnswer`): no answer is never "none
/// runs".
pub(super) fn live(ctx: &Ctx) -> Result<Vec<Sid>> {
    starts(ctx)?;
    let listed = calls::ps_sessions(ctx).map_err(|e| match e.code {
        Code::NotFound => Error::new(
            Code::NoAnswer,
            "podman is not installed; whether a session runs cannot be told",
        ),
        _ => e,
    })?;
    Ok(listed
        .into_iter()
        .filter(PsRow::live)
        .map(|r| r.sid)
        .collect())
}

/// [`live`] that refuses a running session too (`Code::SessionRunning`,
/// its sandboxes in `sandboxes`): the checks after [`stop_sessions`] (the
/// root part's staging, the probe under the jobs hold), for a session that
/// started since.
pub(super) fn idle(ctx: &Ctx) -> Result<()> {
    let sids = live(ctx)?;
    if !sids.is_empty() {
        let sids: Vec<&str> = sids.iter().map(Sid::as_str).collect();
        return Err(Error::new(
            Code::SessionRunning,
            format!("a session runs ({}); stop it first", sids.join(", ")),
        )
        .with("sandboxes", sids));
    }
    Ok(())
}

/// Stops every session of this instance through the session's own stop
/// (`lifecycle::stop_report`: the final save reconcile, the streamer told
/// to stop, `podman stop`, each under the sandbox's session lock): every
/// live container ([`live`], with its refusals) and every state a session
/// left. Tries each. Refuses, every such sandbox in `sandboxes` and the
/// first one's reason in the detail followed by `removed` (what the
/// caller has not removed): a session that did not stop
/// (`Code::SessionRunning`), and one whose final save reconcile failed
/// (`Code::SavePending`, when no stop failed): its saves may not have
/// reached the host, and its HOME may not go. The sandboxes stopped.
pub(super) fn stop_sessions(ctx: &Ctx, removed: &str) -> Result<Vec<Sid>> {
    let mut sids = live(ctx)?;
    match state::sids(ctx) {
        Ok(more) => sids.extend(more),
        Err(e) => log::warn!("the session states are not listed: {e}"),
    }
    sids.sort();
    sids.dedup();
    let mut stopped = Vec::new();
    let mut failed: Vec<Sid> = Vec::new();
    let mut first: Option<String> = None;
    let mut code = Code::SavePending;
    for sid in sids {
        log::info!("uninstall: stopping the session of {sid}");
        let why = match lifecycle::stop_report(ctx, &sid, None, lifecycle::STOP_GRACE_S) {
            Ok(StopReport {
                saves_failed: None,
                stopped: true,
            }) => {
                stopped.push(sid);
                continue;
            }
            Ok(StopReport {
                saves_failed: None,
                stopped: false,
            }) => continue,
            Ok(StopReport {
                saves_failed: Some(why),
                ..
            }) => format!(
                "the session of {sid} stopped, but its final save reconcile failed ({why}); its \
                 saves may not have reached the host"
            ),
            Err(e) => {
                code = Code::SessionRunning;
                format!("the session of {sid} did not stop ({})", e.detail)
            }
        };
        log::warn!("uninstall: {why}");
        first.get_or_insert(why);
        failed.push(sid);
    }
    let Some(why) = first else {
        return Ok(stopped);
    };
    let names: Vec<&str> = failed.iter().map(Sid::as_str).collect();
    Err(Error::new(code, format!("{why}; {removed}")).with("sandboxes", names))
}

/// Refuses while a session lock is held, by this thread too, as
/// `sandbox::require_stopped` does: the runtime session's
/// (`Code::OtherSession` with `container`; it may mount any HOME), then
/// that of any sandbox with a lock file (`Code::SessionRunning` with
/// `sandboxes`). A start holds its lock before its container exists, so
/// podman's list does not show it. Lock files that cannot be probed are
/// `Code::NoAnswer` (`locks::held_sandboxes`).
fn starts(ctx: &Ctx) -> Result<()> {
    sandbox::runtime_idle(ctx)?;
    let held = locks::held_sandboxes(ctx)?;
    if !held.is_empty() {
        let sids: Vec<&str> = held.iter().map(Sid::as_str).collect();
        return Err(Error::new(
            Code::SessionRunning,
            format!(
                "the session of sandbox {} is starting or stopping; try again once it settled",
                sids.join(", ")
            ),
        )
        .with("sandboxes", sids));
    }
    Ok(())
}

/// Checks each configured sandbox of `confirmed` for its removal with its
/// data (`sandbox::check_delete`; with [`Live::Stops`], before the
/// sessions stop, `sandbox::check_delete_before_stop`) and returns them;
/// the first refusal is the answer, so nothing is removed while any one
/// would be refused. A sandbox that is gone from the config by now is
/// skipped. The refusal names its sandbox ([`named`]). A config that
/// cannot be read is its error.
pub(super) fn sandboxes(ctx: &Ctx, confirmed: &[Sid], sessions: Live) -> Result<Vec<Sid>> {
    let cfg = config::load(ctx)?;
    let mut sids = Vec::new();
    for sc in cfg.sandboxes.iter().filter(|s| confirmed.contains(&s.name)) {
        let checked = match sessions {
            Live::Stops => sandbox::check_delete_before_stop(ctx, &sc.name, true),
            Live::Refuses => sandbox::check_delete(ctx, &sc.name, true),
        };
        match checked {
            Ok(_) => sids.push(sc.name.clone()),
            Err(e) if e.code == Code::NotFound => {}
            Err(e) => return Err(named(e, &sc.name)),
        }
    }
    Ok(sids)
}

/// A sandbox's refusal as the uninstall answers it. The sandbox goes into
/// `sandboxes`, which reaches a client with `session_running` and
/// `sandbox_steam_open`. A HOME the delete refuses (`Code::Invalid`, field
/// `delete_data`) becomes the field `sandboxes`, the request's option that
/// takes it, its sentence naming the sandbox: `delete_data` is no field of
/// the uninstall request, and a client would find nothing to correct.
/// `invalid` carries `fields` only.
fn named(e: Error, sid: &Sid) -> Error {
    if e.code == Code::Invalid {
        let problem = e
            .extra
            .get("fields")
            .and_then(|f| f.get("delete_data"))
            .and_then(Value::as_str)
            .unwrap_or(&e.detail);
        return invalid("sandboxes", format!("sandbox {sid}: {problem}"));
    }
    if e.extra.contains_key("sandboxes") {
        e
    } else {
        e.with("sandboxes", vec![sid.as_str()])
    }
}

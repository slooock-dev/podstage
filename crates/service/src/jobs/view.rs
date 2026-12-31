//! A job as its reader gets it: whole, reduced, or not at all.

use podstage_core::auth::rights::{self, Access};
use podstage_core::error::Result;
use podstage_core::ops::play::reader;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::Job;
use podstage_proto::codes::ErrorExtra;

use super::Entry;

/// What `caller` may do; without one, nothing.
pub(super) fn access(ctx: &Ctx, caller: Option<&Caller>) -> Result<Access> {
    caller.map_or_else(|| Ok(Access::none()), |c| rights::access(ctx, c))
}

/// The job of `entry` as `Jobs::read` gives it.
pub(super) fn shown(entry: &Entry, caller: Option<&Caller>, access: &Access) -> Option<Job> {
    let mut job = Job {
        log: entry.log.iter().cloned().collect(),
        ..entry.job.clone()
    };
    if access.plays_only() {
        if !own(entry, caller, access) {
            return None;
        }
        reader::job(&mut job, access);
    } else if reduced(Some(entry), caller) {
        job = Job {
            progress: None,
            log: Vec::new(),
            result: None,
            blockers: Vec::new(),
            error: None,
            extra: ErrorExtra::default(),
            ..job
        };
    }
    Some(job)
}

/// Whether a device that only plays reads the job of `entry`: it started
/// it, on a route for it (none it started while it managed), in a sandbox
/// it still opens.
pub(super) fn own(entry: &Entry, caller: Option<&Caller>, access: &Access) -> bool {
    let started = match (caller, &entry.owner) {
        (Some(Caller::Device(id)), Some(owner)) => id == owner,
        _ => false,
    };
    started && entry.plays && entry.job.sandbox.as_ref().is_some_and(|s| access.opens(s))
}

/// Whether `caller` reads the job of `entry` reduced: a job of a
/// local-only route for any caller but the local one, and a job no longer
/// known (fails closed).
pub(super) fn reduced(entry: Option<&Entry>, caller: Option<&Caller>) -> bool {
    let local = matches!(caller, Some(Caller::Local));
    !local && entry.is_none_or(|e| e.local_only)
}

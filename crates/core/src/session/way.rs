//! Who goes first: a session somebody starts, or the work on the orders
//! for Steam's games (`ops::steam`). That work holds [`locks::steam_run`]
//! while it changes what is installed or runs Steam for it. A start takes
//! [`locks::steam_way`] and waits until the other lock is free; the work
//! looks for that hold once a second and ends for it. So no start ever
//! meets a game folder half removed or a Steam of its HOME, whichever
//! process does the work, and the orders stay open for later.
//!
//! The run of a process that died leaves its container without a holder of
//! the lock: the start ends it itself.

use std::time::Duration;

use podstage_proto::host::StreamPhase;
use podstage_proto::{Code, Sid};

use crate::error::{Error, Result};
use crate::locks::{self, FileGuard};
use crate::podman::calls::{self, Running};
use crate::run::{Ctx, Progress};

use super::state::{self, Record};
use super::{Kind, lifecycle};

/// How long a start waits for the work to end: a container that is just
/// starting, Steam's exit and the stop, with room for a game folder being
/// removed.
pub const WAIT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(250);
/// What Steam gets to write its files and exit before the session stops.
const EXIT_WAIT: Duration = Duration::from_secs(20);
const EXIT_ASK: Duration = Duration::from_secs(10);
const ASIDE: &str = "Steam ends its downloads first; they go on after the session";

/// A start's hold: while it lives no work on orders begins.
pub struct Way {
    _asked: FileGuard,
}

/// Lets the caller go first: returns once nothing works on the orders.
/// `Code::Busy` when that does not end within [`WAIT`].
pub fn first(ctx: &Ctx, progress: &dyn Progress) -> Result<Way> {
    let way = Way {
        _asked: locks::steam_way(ctx)?,
    };
    let until = ctx.clock.monotonic() + WAIT;
    let mut said = false;
    loop {
        if let Some(_run) = locks::steam_run(ctx)? {
            // Sessions that cannot be listed are the gates' to refuse.
            for (sid, record) in runs(ctx).unwrap_or_default() {
                progress.step(ASIDE);
                end(ctx, &sid, &record)?;
            }
            return Ok(way);
        }
        if !said {
            progress.step(ASIDE);
            said = true;
        }
        if ctx.clock.monotonic() >= until {
            return Err(Error::new(
                Code::Busy,
                "Steam still works on the ordered games; try again in a minute",
            ));
        }
        ctx.clock.sleep(POLL);
    }
}

/// The sessions that work on orders, the one of a process that died too.
pub fn runs(ctx: &Ctx) -> Result<Vec<(Sid, Record)>> {
    let mut out = Vec::new();
    for sid in state::sids(ctx)? {
        // A state that does not read is no run: the gates judge it.
        if let Ok(Some(record)) = state::load(ctx, &sid)
            && record.kind == Kind::Orders
        {
            out.push((sid, record));
        }
    }
    Ok(out)
}

/// True while something works on the orders: a start ends it, so a look
/// before the start does not count its locks.
pub fn working(ctx: &Ctx) -> bool {
    locks::steam_run_busy(ctx) || runs(ctx).is_ok_and(|runs| !runs.is_empty())
}

/// Ends the run of `record`: Steam is asked to exit, so that it writes
/// what it has loaded into its manifests, then the session stops. By the
/// holder of [`locks::steam_run`].
pub fn end(ctx: &Ctx, sid: &Sid, record: &Record) -> Result<()> {
    // Asked of a Steam that is gone, the same call would start one.
    let up = phase(ctx, sid) == Some(StreamPhase::Starting);
    if let Some(container) = record.container.as_ref().filter(|_| up) {
        let asked = calls::exec(ctx, container, ["steam", "steam://exit"], EXIT_ASK);
        log::debug!("{sid}: Steam was asked to exit: {asked:?}");
        let until = ctx.clock.monotonic() + EXIT_WAIT;
        // The streamer says `idle` once its app is gone, and `starting`
        // for as long as it runs with nobody connected.
        while ctx.clock.monotonic() < until && phase(ctx, sid) == Some(StreamPhase::Starting) {
            ctx.clock.sleep(POLL);
        }
    }
    lifecycle::stop(ctx, sid, Some(record.started)).map(drop)
}

/// What the streamer of the run says: `starting` while its Steam runs,
/// `idle` once that is gone.
pub fn phase(ctx: &Ctx, sid: &Sid) -> Option<StreamPhase> {
    state::stream(ctx, sid)?.state.known()
}

/// `now` without the containers that work on orders: nobody plays there.
pub fn played(ctx: &Ctx, mut now: Running) -> Running {
    let at_work = runs(ctx).unwrap_or_default();
    now.sessions
        .retain(|row| !at_work.iter().any(|(sid, _)| *sid == row.sid));
    now
}

/// Runs `op`, which needs a sandbox off or every one. In the way of the
/// work on orders it goes first as a start does; a session of a person
/// refuses it as before.
pub fn aside<T>(ctx: &Ctx, progress: &dyn Progress, op: impl Fn() -> Result<T>) -> Result<T> {
    let working = working(ctx);
    match op() {
        Err(e) if working && in_the_way(&e) => {
            let _way = first(ctx, progress)?;
            op()
        }
        done => done,
    }
}

/// The answer `op` gives ahead of such a step: what the work on orders is
/// in the way of is not refused, it ends for the step itself.
pub fn overlook<T: Default>(ctx: &Ctx, op: impl FnOnce() -> Result<T>) -> Result<T> {
    let working = working(ctx);
    match op() {
        Err(e) if working && in_the_way(&e) => Ok(T::default()),
        done => done,
    }
}

fn in_the_way(e: &Error) -> bool {
    matches!(e.code, Code::SessionRunning | Code::Busy)
}

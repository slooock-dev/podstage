//! What runs: the sessions of this instance, joined from podman's listing
//! and the state files, with the stale states reaped on the way.

use std::time::Duration;

use podstage_proto::Sid;

use crate::error::Result;
use crate::locks;
use crate::podman::calls::{self, Inspect, PsRow, Running};
use crate::run::Ctx;

use super::super::state::{self, Record};
use super::super::{Kind, Listing, SessionInfo};
use super::{REAP_AFTER, reap};

/// The sessions of this instance and whether podman answered: each live
/// container joined with its state, each other state whose session lock
/// another holder has (a start under way, `reserved`), and, while podman
/// does not answer, every state as `Inspect::NoAnswer`. A state without a
/// live container and a free lock is stale: never listed, and reaped once
/// older than [`REAP_AFTER`]. A silent podman refuses every start
/// (`Listing::NoAnswer`), never "nothing runs". Steam working on the orders
/// for its games ([`Kind::Orders`]) is left out: it is nobody's session and
/// ends for any start.
pub fn listing(ctx: &Ctx) -> (Vec<SessionInfo>, Listing) {
    let (sessions, listing, _) = listing_rows(ctx);
    (sessions, listing)
}

/// [`listing`] with podman's rows of its live containers (None unless the
/// listing is `Answered`): the state poll hands them to the monitor, so one
/// poll lists podman once.
pub fn listing_rows(ctx: &Ctx) -> (Vec<SessionInfo>, Listing, Option<Vec<PsRow>>) {
    let (mut sessions, listing, running) = listed(ctx, None, true);
    let mut rows = running.map(|r| r.sessions);
    let orders = |s: &SessionInfo| s.kind == Some(Kind::Orders);
    if let (Some(rows), true) = (&mut rows, sessions.iter().any(orders)) {
        rows.retain(|row| !sessions.iter().any(|s| orders(s) && s.sid == row.sid));
    }
    sessions.retain(|s| !orders(s));
    (sessions, listing, rows)
}

/// [`listing`] for the start of `own`, which holds its lock: a state of
/// `own` without a live container is a dead session's and is removed
/// (podman answered), the saves it left recorded first; a record that
/// cannot be written keeps it, the start's own state replaces it. `reap`:
/// stale states of others are reaped on the way; a start leaves them,
/// they do not count. With podman's answer when
/// the listing is `Answered`. A states folder that cannot be listed is
/// `Listing::NoAnswer` with podman's sessions only: a reservation of
/// another start is not known, so every start refuses.
pub(super) fn listed(
    ctx: &Ctx,
    own: Option<&Sid>,
    reap_stale: bool,
) -> (Vec<SessionInfo>, Listing, Option<Running>) {
    let records = records(ctx);
    let running = calls::running(ctx);
    let records = match records {
        Ok(records) => records,
        Err(e) => {
            let rows = running.map(|r| r.sessions).unwrap_or_default();
            let live = rows
                .iter()
                .map(|row| info(&row.sid, Some(&row.id), Inspect::Running, None, false))
                .collect();
            let detail = format!("the session states cannot be listed: {}", e.detail);
            return (live, Listing::NoAnswer(detail), None);
        }
    };
    let running = match running {
        Ok(running) => running,
        Err(e) => {
            let silent = records
                .iter()
                .map(|(sid, rec)| info(sid, None, Inspect::NoAnswer, rec.as_ref(), false))
                .collect();
            return (silent, Listing::NoAnswer(e.detail), None);
        }
    };
    let listing = Listing::Answered {
        foreign: running.foreign,
    };
    let rows = &running.sessions;
    let mut out: Vec<SessionInfo> = rows
        .iter()
        .map(|row| {
            let rec = records.iter().find(|(s, _)| *s == row.sid);
            let rec = rec.and_then(|(_, r)| r.as_ref());
            info(&row.sid, Some(&row.id), Inspect::Running, rec, false)
        })
        .collect();
    for (sid, rec) in &records {
        if rows.iter().any(|r| &r.sid == sid) {
            continue;
        }
        if Some(sid) == own {
            let owner = rec.as_ref().map(|r| r.owner.as_str());
            let kept = rec.as_ref().map(|r| r.kept.as_slice());
            if let Err(e) = super::stop::ended_unstopped(ctx, sid, kept) {
                log::warn!("{sid}: the state of a session that ended stays: {e}");
                continue;
            }
            match state::clear(ctx, sid, owner) {
                Ok(_) => log::info!("{sid}: the state of a session that ended is removed"),
                Err(e) => log::warn!("{sid}: the state of a session that ended stays: {e}"),
            }
            continue;
        }
        if locks::sandbox_busy(ctx, sid) && !locks::held_here(sid) {
            out.push(info(sid, None, Inspect::Absent, rec.as_ref(), true));
            continue;
        }
        if reap_stale && state::age(ctx, sid).is_some_and(|age| age >= REAP_AFTER) {
            let owner = rec.as_ref().map(|r| r.owner.as_str());
            if let Err(e) = reap(ctx, sid, owner, Duration::ZERO) {
                log::warn!("{sid}: the stale state stays: {e}");
            }
        }
    }
    out.sort_by(|a, b| a.sid.cmp(&b.sid));
    (out, listing, Some(running))
}

/// Every state there is; None for one that does not read, which counts as
/// a state of an unknown start. A states folder that cannot be listed is
/// an error, never "no states".
fn records(ctx: &Ctx) -> Result<Vec<(Sid, Option<Record>)>> {
    let sids = state::sids(ctx)?;
    let mut out = Vec::new();
    for sid in sids {
        match state::load(ctx, &sid) {
            Ok(Some(record)) => out.push((sid, Some(record))),
            Ok(None) => {}
            Err(e) => {
                log::warn!("{sid}: {e}");
                out.push((sid, None));
            }
        }
    }
    Ok(out)
}

fn info(
    sid: &Sid,
    container: Option<&str>,
    running: Inspect,
    rec: Option<&Record>,
    reserved: bool,
) -> SessionInfo {
    SessionInfo {
        sid: sid.clone(),
        container: container
            .map(str::to_owned)
            .or_else(|| rec.and_then(|r| r.container.clone())),
        running,
        owner: rec.map(|r| r.owner.clone()),
        started: rec.map(|r| r.started),
        origin: rec.map(|r| r.origin),
        kind: rec.map(|r| r.kind),
        surface: rec.map(|r| r.surface),
        reserved,
        started_with: rec.map(Record::started_with),
    }
}

//! The companion's look at running sessions, once a second (0.11 design
//! 6.8): a session a device's launch started ends once its stream ended
//! for good or nobody used it for [`UNUSED_S`] (a device's login only the
//! latter: its client finishes the sign-in after the stream ended), a
//! device that may no longer open a sandbox loses its stream there, and a
//! session whose container ended on its own loses its state. A surface's
//! session is never stopped here; its share keeps the sandbox's disconnect
//! grace and a person stops it, unless a device started it for a single game
//! of Steam: it ends with that game.
//!
//! The stream phase comes from `stream.json` (the streamer writes it on
//! every change). A file that is missing or does not read stops nothing:
//! "no answer" is not "ended".
//!
//! No look takes the sandbox lock of a session podman lists as live: a
//! start, stop or save of a surface or the CLI waits only 500 ms for that
//! lock and would fail `busy` behind a look's podman call.
//!
//! The only podman call is the reap's listing: none while no
//! session state exists, at most one per [`REAP_EVERY`], and none while a
//! state build listed within that time ([`IdleWatch::listed`]), whose
//! listing reaps the same states. Silent otherwise: a host at rest runs
//! podman forever.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use podstage_proto::Sid;
use podstage_proto::api::{Origin, StopRequest};
use podstage_proto::host::StreamPhase;

use crate::error::Result;
use crate::monitor;
use crate::ops::host;
use crate::podman::calls;
use crate::run::{Caller, Ctx};
use crate::session::{Kind, lifecycle, state};

/// A device's session without a stream for this long stops: one that was
/// prepared and whose client never connected (the streamer reads
/// `starting` until a client comes or a cancel), and one that idles since
/// a stream ended or since its start. A Moonlight that went away during a
/// cold start does not leave its sandbox running, nor a sign-in nobody
/// finishes.
pub const UNUSED_S: u64 = 600;

/// Idle looks in a row after a stream before a device's session stops:
/// one look may meet the instant between a stream's end and a resume. Not
/// for a login: [`UNUSED_S`] alone ends it.
pub const IDLE_LOOKS: u32 = 2;

/// At most this often, while a session state exists, the state of each
/// session whose container podman does not list as live is removed (one
/// `podman ps` for all): the end of a session that ended on its own shows
/// within it.
pub const REAP_EVERY: Duration = Duration::from_secs(15);

/// Why a session is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// A device's session streamed, then read idle on [`IDLE_LOOKS`]
    /// looks in a row: it stops. Never a login session.
    Ended,
    /// A device's session had no stream for [`UNUSED_S`]: it stops.
    Unused,
    /// A device started the session for one game, which is over: it stops,
    /// its stream with it.
    GameEnded,
    /// This device, named as `stream.json` names it, streams it or streams
    /// beside that one but may no longer open the sandbox: its stream ends,
    /// the session runs on.
    Revoked(String),
}

/// A session to act on ([`act`]): its start stamp keeps a stop off a
/// later start of the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub sid: Sid,
    pub started: u64,
    pub why: Why,
}

/// What the looks keep between each other: per session, its start and
/// what its stream did.
#[derive(Debug, Default)]
pub struct IdleWatch {
    seen: BTreeMap<Sid, Seen>,
    /// When the ended sessions were last reaped, here or by a listing.
    reaped: Option<Instant>,
    /// The rights did not read on the last look: logged once.
    rights_unread: bool,
}

#[derive(Debug)]
struct Seen {
    started: u64,
    streamed: bool,
    idle: u32,
}

impl IdleWatch {
    /// A listing that reaps the states of ended sessions ran at `at` (a
    /// state build, `lifecycle::listing`): the look's own reap waits
    /// [`REAP_EVERY`] from it.
    pub fn listed(&mut self, at: Instant) {
        if self.reaped.is_none_or(|r| r < at) {
            self.reaped = Some(at);
        }
    }

    /// Looks at every session: the sessions due, in sandbox order. `skip`
    /// names sessions not to judge now (a launch holds it, an act is
    /// under way). While a session state exists it removes the state of
    /// sessions whose container ended, at most every [`REAP_EVERY`].
    pub fn look(&mut self, ctx: &Ctx, skip: &dyn Fn(&Sid) -> bool) -> Vec<Due> {
        let sids = match state::sids(ctx) {
            Ok(sids) => sids,
            Err(e) => {
                // Judged again next look; nothing stops meanwhile.
                log::warn!("the sessions are not looked at: {e}");
                return Vec::new();
            }
        };
        let now = ctx.clock.monotonic();
        let due_reap = self
            .reaped
            .is_none_or(|at| now.saturating_duration_since(at) >= REAP_EVERY);
        // A session's folder outlives its state: only a state counts, one
        // that does not read included.
        let stated: Vec<Sid> = sids
            .iter()
            .filter(|sid| !matches!(state::load_session(ctx, sid), Ok(None)))
            .cloned()
            .collect();
        let reaped = if !stated.is_empty() && due_reap {
            self.reaped = Some(now);
            reap_ended(ctx, &stated)
        } else {
            Vec::new()
        };
        self.seen.retain(|sid, _| sids.contains(sid));
        let now = ctx.unix_secs();
        let mut due = Vec::new();
        let mut rights_unread = false;
        for sid in sids {
            if reaped.contains(&sid) {
                self.seen.remove(&sid);
                continue;
            }
            let Ok(Some(record)) = state::load_session(ctx, &sid) else {
                self.seen.remove(&sid);
                continue;
            };
            // Still starting: the start reaps its own failure.
            if record.container.is_none() || skip(&sid) {
                self.seen.remove(&sid);
                continue;
            }
            match super::play::revoked_stream(ctx, &sid) {
                Ok(Some(device)) => {
                    due.push(Due {
                        sid: sid.clone(),
                        started: record.started,
                        why: Why::Revoked(device),
                    });
                    continue;
                }
                Ok(None) => {}
                // Judged again next look; the stream runs on meanwhile.
                Err(e) => {
                    if !self.rights_unread {
                        log::warn!("{sid}: the rights of its stream are not read: {e}");
                    }
                    rights_unread = true;
                }
            }
            if record.ends_with_app && monitor::game_ended(ctx, &sid, &record) {
                due.push(Due {
                    sid: sid.clone(),
                    started: record.started,
                    why: Why::GameEnded,
                });
                continue;
            }
            if record.origin != Origin::Device {
                self.seen.remove(&sid);
                continue;
            }
            let fresh = Seen {
                started: record.started,
                streamed: false,
                idle: 0,
            };
            let seen = self.seen.entry(sid.clone()).or_insert(fresh);
            if seen.started != record.started {
                *seen = Seen {
                    started: record.started,
                    streamed: false,
                    idle: 0,
                };
            }
            let Some(stream) = host::stream(ctx, &sid) else {
                seen.idle = 0;
                continue;
            };
            let unused = now.saturating_sub(stream.since.max(record.started)) >= UNUSED_S;
            let why = match stream.state.known() {
                Some(StreamPhase::Streaming | StreamPhase::Grace) => {
                    seen.streamed = true;
                    seen.idle = 0;
                    None
                }
                // A login's finish comes after its stream ended: only the
                // unused stop ends it, counted from that end (`since`).
                Some(StreamPhase::Idle) => {
                    seen.idle = seen.idle.saturating_add(1);
                    let login = record.kind == Kind::Login;
                    if seen.streamed && seen.idle >= IDLE_LOOKS && !login {
                        Some(Why::Ended)
                    } else {
                        unused.then_some(Why::Unused)
                    }
                }
                // Prepared, its client not connected: `since` is the
                // prepare (every launch or resume moves it), and a client
                // that connects makes it `streaming`.
                Some(StreamPhase::Starting) => {
                    seen.idle = 0;
                    unused.then_some(Why::Unused)
                }
                // A phase of a newer streamer: never judged.
                None => {
                    seen.idle = 0;
                    None
                }
            };
            if let Some(why) = why {
                due.push(Due {
                    sid: sid.clone(),
                    started: record.started,
                    why,
                });
            }
        }
        self.rights_unread = rights_unread;
        due
    }
}

/// Acts on `due`: a device's session stops through the ordinary stop with
/// its final save sync, kept off a later start of the sandbox by the
/// start stamp, and one whose game is over while it still ends with it
/// ([`lifecycle::stop_with_game`]); a revoked device's stream ends
/// ([`super::play::end_revoked`], which reads the rights again first).
pub fn act(ctx: &Ctx, due: &Due) -> Result<()> {
    if let Why::Revoked(device) = &due.why {
        return super::play::end_revoked(ctx, &due.sid, device).map(|_| ());
    }
    if due.why == Why::GameEnded {
        return lifecycle::stop_with_game(ctx, &due.sid, due.started).map(|_| ());
    }
    let req = StopRequest {
        sandbox: due.sid.clone(),
        since: Some(due.started),
    };
    super::play::stop(ctx, Caller::Local, req).map(|_| ())
}

/// Removes the state of each session whose container podman does not
/// list as live and whose state is old enough that no start is between
/// its run and its write: one `podman ps` for all, the sandbox lock taken
/// (with [`lifecycle::reap`]'s own inspect) only for a session podman does
/// not list. The sids it removed.
fn reap_ended(ctx: &Ctx, sids: &[Sid]) -> Vec<Sid> {
    let rows = match calls::ps_sessions(ctx) {
        Ok(rows) => rows,
        // No listing, no reap: the next round asks again.
        Err(e) => {
            log::debug!("the ended sessions are not reaped: {e}");
            return Vec::new();
        }
    };
    let live: Vec<_> = rows.into_iter().filter(calls::PsRow::live).collect();
    let mut reaped = Vec::new();
    for sid in sids {
        let Ok(Some(record)) = state::load(ctx, sid) else {
            continue;
        };
        let Some(container) = &record.container else {
            continue;
        };
        if live.iter().any(|r| r.sid == *sid || r.id == *container) {
            continue;
        }
        if !state::age(ctx, sid).is_some_and(|age| age >= lifecycle::REAP_AFTER) {
            continue;
        }
        match lifecycle::reap(ctx, sid, Some(&record.owner), Duration::ZERO) {
            Ok(true) => {
                log::info!("{sid}: the container ended on its own, its state is removed");
                reaped.push(sid.clone());
            }
            Ok(false) => {}
            Err(e) => log::warn!("{sid}: the state of an ended session stays: {e}"),
        }
    }
    reaped
}

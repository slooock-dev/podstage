//! The host login lease: what keeps a sandbox from starting while the
//! desktop is about to run, or runs, the Steam of its HOME for a login.
//!
//! A host login prepares a Steam command and takes a lease. The service
//! starts that Steam for a local caller, a moment later; without the
//! lease a session start in between would bring a second Steam client up
//! on the same HOME, which corrupts its login and its library files,
//! silently. The lease therefore counts as an open sandbox Steam for every
//! gate from the moment it is taken, and for every sandbox operation that
//! moves or removes the HOME ([`steam_use`] answers both).
//!
//! States, given whether a Steam of the HOME is seen now
//! (`procs::sandbox_steam_open`):
//!
//! - **waiting**: taken, no Steam of the HOME seen yet, less than
//!   [`WAIT`] ago. Gates as an open sandbox Steam that no request flag
//!   can close: a device must not free a HOME the desktop is about to use.
//!   Ends only by [`end`] (the login's finish) or by running out.
//! - **seen**: a Steam of the HOME was seen while it waited. Lives as long
//!   as a Steam of the HOME runs or may run; the gate then offers to close
//!   it, as for any open sandbox Steam.
//! - **ended**: it ran out unseen, or its Steam has exited. Gates nothing;
//!   the finish still accepts one whose Steam exited.
//!
//! A sighting is recorded by the [`read`] that sees it, within the wait
//! only: a Steam first seen after [`WAIT`] does not revive a lease that ran
//! out (the service starts Steam at once and never after the wait). Whoever
//! waits for the login polls a read, or the sighting is never recorded and
//! the lease reads as run out once the wait has passed.
//!
//! Store: one file per sandbox, `data_dir/state/leases/<sid>.json`,
//! `{"lease": "<32 hex>", "taken": <unix s>, "wait_s": 120, "seen": <unix s>
//! | null}`, written through `fsx::write_atomic` under
//! `data_dir/state/leases/<sid>.lock`. A read that records nothing takes no
//! lock and creates nothing. [`end`] removes the file; an id that is no
//! longer stored is unknown to the finish (`lease_ended`). A file that
//! cannot be used (bad content, a read error) gates as a waiting lease
//! until a [`take`] replaces it or an [`end`] without id removes it.
//!
//! A take holds the session lock of its sandbox (design 6.8): a start
//! cannot slip in between its check and the lease. The lease lock is a
//! leaf: nothing is locked while it is held.
//!
//! Times are the wall clock of `ctx.clock`. A clock set back by an hour
//! right after a take keeps the lease waiting an hour longer: a wrong
//! "in the way", which the finish ends. A clock set forward past the wait
//! ends a waiting lease early: until its Steam runs, a start is let
//! through beside the coming login, silently.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use podstage_proto::{Blocker, Code, Sid};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsx;
use crate::locks;
use crate::run::Ctx;
use crate::steam::{Fact, procs};

/// How long a lease waits for its Steam: `HostLoginLaunch.lease_wait_s`.
pub const WAIT: Duration = Duration::from_secs(120);

/// What a take or an end waits for another one of the same sandbox.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// A lease as [`take`] hands it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    /// 32 hex digits; the finish names it.
    pub id: String,
    /// [`WAIT`] in seconds.
    pub wait_s: u64,
}

/// The lease of one sandbox now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No lease is stored.
    None,
    /// No Steam of the HOME seen yet; waits until `until` (Unix seconds).
    Waiting { id: String, until: u64 },
    /// Its Steam was seen and runs, or may run.
    Seen { id: String },
    /// Gates nothing any more.
    Ended { id: String, why: Ended },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// No Steam of the HOME was seen within the wait.
    RanOut,
    /// Its Steam was seen and has exited.
    Exited,
}

impl State {
    /// Waiting or seen: a prepare is refused, a start meets
    /// `sandbox_steam_open`.
    pub fn lives(&self) -> bool {
        matches!(self, State::Waiting { .. } | State::Seen { .. })
    }
}

/// The stored record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    lease: String,
    taken: u64,
    wait_s: u64,
    seen: Option<u64>,
}

/// The lease of `sid`, given whether a Steam of its HOME runs now
/// (`steam`, from `procs::sandbox_steam_open`). The first sighting within
/// the wait is recorded, under the lease lock. `Code::StoreInvalid` for a
/// file that is no lease, `Code::Internal` for one that cannot be read:
/// neither is "no lease", a caller that gates treats it as waiting.
pub fn read(ctx: &Ctx, sid: &Sid, steam: Fact) -> Result<State> {
    let now = now(ctx);
    let (state, record) = judge(load(ctx, sid)?, now, steam);
    if record.is_none() {
        return Ok(state);
    }
    let _lock = locks::file_lock_ranked(&lock_path(ctx, sid), LOCK_WAIT, locks::Rank::Leaf)?;
    // Another take or end may have come between the load and the lock.
    let (state, record) = judge(load(ctx, sid)?, now, steam);
    if let Some(record) = record {
        store(ctx, sid, &record)?;
    }
    Ok(state)
}

/// Whether the Steam of a sandbox runs on the host or a host login has
/// reserved it: the start gates read it, and so does every sandbox
/// operation that moves or removes the HOME (`sandbox::steam_closed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SteamUse {
    /// A Steam of the HOME runs (`procs::sandbox_steam_open`); `Unknown`
    /// without a HOME.
    pub open: Fact,
    /// A lease waits for its Steam. `Unknown` for a lease file that cannot
    /// be read (logged): in the way, without an answer.
    pub waiting: Fact,
}

impl SteamUse {
    /// Open, reserved, or either cannot be told.
    pub fn possible(&self) -> bool {
        self.open.possible() || self.waiting.possible()
    }
}

/// [`SteamUse`] of sandbox `sid` with HOME `home` (None when it does not
/// resolve). The lease is [`read`] with the Steam seen now, so a sighting
/// is recorded here too. A seen lease needs no answer of its own: it
/// lives only while `open` is possible.
pub fn steam_use(ctx: &Ctx, sid: &Sid, home: Option<&Path>) -> SteamUse {
    let open = home.map_or(Fact::Unknown, |h| procs::sandbox_steam_open(ctx, h));
    let waiting = match read(ctx, sid, open) {
        Ok(State::Waiting { .. }) => Fact::Yes,
        Ok(State::None | State::Seen { .. } | State::Ended { .. }) => Fact::No,
        Err(e) => {
            log::warn!("cannot read the host login lease of {sid}: {}", e.detail);
            Fact::Unknown
        }
    };
    SteamUse { open, waiting }
}

/// Takes a new lease of `sid`, waiting [`WAIT`] for its Steam. The caller
/// holds the session lock of `sid` (`Code::Internal` when this thread does
/// not: a defect). `Code::Blocked` with `sandbox_steam_open` without
/// answers while a lease lives ([`read`] with `steam`); a lease that
/// ended, or a file that cannot be used, is replaced. `Code::Busy` while
/// another take or end of `sid` holds the lease lock for 2 s.
pub fn take(ctx: &Ctx, sid: &Sid, steam: Fact) -> Result<Lease> {
    if !locks::held_here(Some(sid)) {
        return Err(Error::new(
            Code::Internal,
            format!("a host login lease of {sid} is taken outside its session lock"),
        ));
    }
    let _lock = locks::file_lock_ranked(&lock_path(ctx, sid), LOCK_WAIT, locks::Rank::Leaf)?;
    let now = now(ctx);
    let current = match load(ctx, sid) {
        Ok(record) => {
            let (state, seen) = judge(record, now, steam);
            // A sighting is recorded here as in `read`: unrecorded, the
            // lease would read as run out once the wait has passed while
            // its Steam still runs.
            if let Some(seen) = seen {
                store(ctx, sid, &seen)?;
            }
            state
        }
        // A file that cannot be used gates every start until it is
        // replaced here or removed by an end; kept, it would never clear.
        Err(e) => {
            log::warn!("replacing the host login lease of {sid}: {}", e.detail);
            State::None
        }
    };
    if current.lives() {
        let blocker = Blocker::new(
            Code::SandboxSteamOpen,
            format!("a host login of {sid} is under way"),
            Vec::new(),
        );
        return Err(
            Error::new(Code::Blocked, format!("a host login of {sid} is under way"))
                .blockers(vec![blocker]),
        );
    }
    let record = Record {
        lease: new_id(sid, now),
        taken: now,
        wait_s: WAIT.as_secs(),
        seen: None,
    };
    store(ctx, sid, &record)?;
    Ok(Lease {
        id: record.lease,
        wait_s: record.wait_s,
    })
}

/// Ends the lease of `sid`: the one named `id`, or any with None (a start
/// that closed the sandbox Steam or a session start of `sid`). With None
/// it removes the file whatever its content or read error; a file that
/// cannot be used is not the lease `id` names. True when it removed one;
/// false when none is stored or another one is.
pub fn end(ctx: &Ctx, sid: &Sid, id: Option<&str>) -> Result<bool> {
    let _lock = locks::file_lock_ranked(&lock_path(ctx, sid), LOCK_WAIT, locks::Rank::Leaf)?;
    let path = path(ctx, sid);
    let matches = match (load(ctx, sid), id) {
        (Ok(None), _) => false,
        (Ok(Some(record)), Some(id)) => record.lease == id,
        (Ok(Some(_)) | Err(_), None) => true,
        (Err(_), Some(_)) => false,
    };
    if !matches {
        return Ok(false);
    }
    match fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::io("remove", &path, &e)),
    }
}

/// `data_dir/state/leases/<sid>.json`.
pub fn path(ctx: &Ctx, sid: &Sid) -> PathBuf {
    ctx.paths.leases_dir().join(format!("{sid}.json"))
}

fn lock_path(ctx: &Ctx, sid: &Sid) -> PathBuf {
    ctx.paths.leases_dir().join(format!("{sid}.lock"))
}

fn load(ctx: &Ctx, sid: &Sid) -> Result<Option<Record>> {
    fsx::read_json_strict(&path(ctx, sid))
}

fn store(ctx: &Ctx, sid: &Sid, record: &Record) -> Result<()> {
    let bytes = serde_json::to_vec(record)
        .map_err(|e| Error::new(Code::Internal, format!("cannot encode a lease: {e}")))?;
    fsx::write_atomic(&path(ctx, sid), &bytes)
}

/// The state of `record` at `now` with `steam`, and the record to store
/// when a sighting is to be recorded.
fn judge(record: Option<Record>, now: u64, steam: Fact) -> (State, Option<Record>) {
    let Some(record) = record else {
        return (State::None, None);
    };
    let id = record.lease.clone();
    if record.seen.is_some() {
        let state = match steam {
            Fact::No => State::Ended {
                id,
                why: Ended::Exited,
            },
            Fact::Yes | Fact::Unknown => State::Seen { id },
        };
        return (state, None);
    }
    let until = record.taken.saturating_add(record.wait_s);
    if now >= until {
        let why = Ended::RanOut;
        return (State::Ended { id, why }, None);
    }
    match steam {
        Fact::Yes => {
            let seen = Record {
                seen: Some(now),
                ..record
            };
            (State::Seen { id }, Some(seen))
        }
        Fact::No | Fact::Unknown => (State::Waiting { id, until }, None),
    }
}

fn now(ctx: &Ctx) -> u64 {
    ctx.clock
        .now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 32 hex digits from the per-process random keys of std's hasher. Unique,
/// not secret: only a local caller can finish a host login.
fn new_id(sid: &Sid, now: u64) -> String {
    let keys = RandomState::new();
    let pid = std::process::id();
    let a = keys.hash_one((pid, now, sid.as_str(), 0u8));
    let b = keys.hash_one((pid, now, sid.as_str(), 1u8));
    format!("{a:016x}{b:016x}")
}

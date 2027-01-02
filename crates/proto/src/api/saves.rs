//! Save sync of a game: status, commands, save folder candidates.

use super::games::VaultStatus;
use crate::ids::{GameId, Sid};
use serde::{Deserialize, Serialize};

/// Every vault of the games that sync saves, in the order of SaveState, then by name; empty
/// while none does.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SaveList {
    pub saves: Vec<SaveEntry>,
}

/// One vault of a game: sandbox null for a vault every sandbox shares. state: the first that
/// applies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveEntry {
    pub game: GameId,
    pub name: String,
    pub sandbox: Option<Sid>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub state: SaveState,
    pub last_sync: Option<u64>,
    pub snapshots: u32,
}

/// The save sync of a game. scope shared: one vault for every sandbox, read through sandbox
/// (null while no sandbox shows the game). save_sync false: the pairs are kept but not synced.
/// save_lock: who holds the game's save lock, null while it is free.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveStatus {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub status: VaultStatus,
    pub last_sync: Option<u64>,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub pending_resolution: Option<Side>,
    pub running: Option<SaveRun>,
    pub conflicts: Vec<SaveConflict>,
    pub snapshots: Vec<Snapshot>,
    pub problems: Vec<String>,
    pub pairs: Vec<SavePairStatus>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub scope: SaveScope,
    pub sandbox: Option<Sid>,
    pub save_sync: bool,
    pub save_lock: Option<SaveLock>,
}

/// The game's save lock is held: the session of sandbox syncs its saves now (its runner holds
/// the lock from game start to game end). sandbox null: no running session's record names the
/// holder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveLock {
    pub sandbox: Option<Sid>,
}

/// The game that has the vault in use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveRun {
    pub game: GameId,
    pub since: u64,
}

/// A pair in conflict and the snapshots it holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveConflict {
    pub pair: u32,
    pub host_snapshot: Option<String>,
    pub sandbox_snapshot: Option<String>,
    pub host_mtime: Option<u64>,
    pub sandbox_mtime: Option<u64>,
}

/// A vault snapshot named <UTC stamp>-<side>-<reason>; when and side are none and reason empty
/// for a name of another form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub name: String,
    pub when: Option<u64>,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub side: Option<Side>,
    pub reason: String,
    pub held: bool,
}

/// A pair with its default session path and, for a missing host folder, `missing` and `reason`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavePairStatus {
    pub host: String,
    pub sandbox: String,
    pub default: String,
    pub missing: String,
    pub reason: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub status: VaultStatus,
}

/// action resolve: arg host or sandbox, the side to keep; restore: arg a Snapshot.name; sync:
/// no arg.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveCommand {
    pub action: SaveAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arg: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveMessage {
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveCandidatesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveCandidates {
    pub candidates: Vec<SaveCandidate>,
}

/// A save-like folder of a prefix, newest first. side: where the prefix lives; sandbox is the
/// session path of the pair (${PREFIX}/drive_c/...), not a sandbox name; host the host folder
/// for a host prefix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveCandidate {
    pub rel: String,
    pub files: u64,
    pub size: u64,
    pub newest: Option<u64>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub side: Side,
    pub shown: String,
    pub sandbox: String,
    pub host: Option<String>,
}

str_enum! {
    /// A side of a save pair.
    Side {
        Host = "host",
        Sandbox = "sandbox",
    }
}

str_enum! {
    SaveScope {
        Shared = "shared",
        Sandbox = "sandbox",
    }
}

str_enum! {
    /// conflict: both sides changed. problem: a pair cannot sync or the vault does not read.
    /// locked: the game runs on the desktop, nothing syncs. waiting: never synced, or saves
    /// still in the sandbox. synced: as of last_sync.
    SaveState {
        Conflict = "conflict",
        Problem = "problem",
        Locked = "locked",
        Waiting = "waiting",
        Synced = "synced",
    }
}

str_enum! {
    SaveAction {
        Resolve = "resolve",
        Restore = "restore",
        Sync = "sync",
    }
}

//! The save vault's files, read and written in the layout 0.10 wrote. The
//! engine rewrites `state.json` as a whole, so every key it does not know
//! is kept (`extra`) at every level; a missing or unreadable state is not
//! an empty one (the core decides, these types only read).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Loose, present};

/// One save pair: `host` the path the session sees, `host_real` the host
/// folder behind it (absent: `host` itself), `lock` the prefix lock that
/// guards a shared prefix's pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultPair {
    pub host: String,
    pub sandbox: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_real: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<String>,
}

/// `pairs.json`.
pub type VaultPairsFile = Vec<VaultPair>;
/// `pairs.json.retired`: a source vault's pairs after a switch merged it.
pub type RetiredPairsFile = Vec<VaultPair>;

/// One file of a pair's agreed state: size in bytes, mtime in nanoseconds,
/// SHA-256 in hex.
pub type ManifestEntry = (u64, i64, String);

/// `state.json`, keys in sorted order as the engine writes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultStateFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync: Option<f64>,
    /// Pair index as text to its state.
    #[serde(default)]
    pub pairs: BTreeMap<String, PairState>,
    /// `host` or `sandbox`: a resolution to apply at the next run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<RunningMarker>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A recorded pair identity: `[host_real, sandbox path]`, or any other
/// value, which 0.10 read as no identity (a snapshot then restores by
/// index, a state entry is cleared) and kept as it was.
pub type Identity = Loose<[String; 2]>;

/// The agreed state of one pair. Every key may be absent: an entry without
/// `identity` adopts the current one, one without `manifest` has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<PairConflict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Identity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<BTreeMap<String, ManifestEntry>>,
    /// `synced` or `conflict`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A conflict: the snapshot names and the newest mtime of each side, null
/// where a side had nothing. Absent and null are kept apart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairConflict {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub host_mtime: Option<Option<f64>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub host_snapshot: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandbox_mtime: Option<Option<f64>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandbox_snapshot: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The marker of the game that runs: `pid` the runner, `ns` the engine's
/// own `/proc/self/ns/pid` at pre (`pid:[<inode>]`, R-SAV-11), `start`
/// field 22 of the runner's `/proc/<pid>/stat`; a null in either makes the
/// pid not count. `pid` is a pid of the session's namespace: the engine in
/// that session checks it, the host shows it only and never signals or
/// decides by it. `failed_at`, `error` and `fingerprint` record a post
/// that failed. `tree` is the game's launch tree when the runner deferred
/// its post: absent without a deferral, null when the runner could
/// not read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunningMarker {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    pub game: String,
    pub ns: Option<String>,
    pub pid: u32,
    pub since: f64,
    pub start: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub tree: Option<Option<Vec<TreeProcess>>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One process of a game's launch tree as the runner saw it when it
/// deferred its post: `pid` of the session's namespace, `start` field 22
/// of its `/proc/<pid>/stat`, null when unreadable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreeProcess {
    pub pid: u32,
    pub start: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `snapshots/<name>/<pair>.json`: the pair identity at snapshot time;
/// absent in a file 0.10 read as one without identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotIdentityFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Identity>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

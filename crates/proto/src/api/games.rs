//! Games: the list, add and edit, membership, per-game status, leftover data,
//! prefix switches and their backups.

use std::collections::BTreeMap;

use super::games_sources::GameSource;
use super::is_false;
use crate::ids::{GameId, Sid};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameList {
    pub games: Vec<Game>,
}

/// A game of the global list with its view per sandbox. source is null for an entry without
/// one. prefix_shown is the prefix to display, shared_blocked why it cannot be shared (empty
/// when it can), problems one English line each.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Game {
    pub id: GameId,
    pub name: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub kind: GameKind,
    pub target: String,
    pub args: String,
    pub workdir: String,
    pub env: BTreeMap<String, String>,
    pub compat_tool: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub prefix_mode: PrefixMode,
    pub prefix_path: String,
    /// The mode a desktop game leaves to, parallel or shared. Read-only:
    /// no request object takes it.
    #[serde(deserialize_with = "crate::unknown::read")]
    pub prefix_base: PrefixMode,
    pub mounts: Vec<String>,
    pub art: BTreeMap<String, String>,
    pub host_lock: String,
    pub saves: Vec<SavePair>,
    pub own_files: Vec<String>,
    pub desktop_appid: u32,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub source: Option<GameSource>,
    pub source_ref: String,
    pub proton_drift_ok: bool,
    pub save_sync: bool,
    pub appears_in: Vec<GameAppearance>,
    pub hidden_in: Vec<Sid>,
    pub sandbox_count: u32,
    pub takes_over: bool,
    pub has_source: bool,
    pub prefix_shown: String,
    pub shared_blocked: String,
    pub problems: Vec<String>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub art_slots: Vec<ArtSlot>,
}

/// A save folder pair: `host` on the desktop, `sandbox` in the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavePair {
    pub host: String,
    pub sandbox: String,
}

/// The game in one sandbox; `left_out` says why that sandbox's start leaves it out (empty when
/// it does not).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameAppearance {
    pub sandbox: Sid,
    pub autostart: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub status: EntryStatus,
    pub left_out: String,
}

/// A new game; any prefix_mode, nothing exists to move yet. Without id it is derived from the
/// name past every taken id and reserved name (batch, leftover, own-add); adopt_data attaches
/// the leftover data of an explicit id. Without source it is manual. Without appears_in it
/// shows in every sandbox.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameNew {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<GameKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_mode: Option<PrefixMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mounts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_lock: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saves: Option<Vec<SavePair>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_files: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_appid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<GameSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proton_drift_ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appears_in: Option<Vec<Sid>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub adopt_data: bool,
    /// Codes of [`Confirm`] as text: an unknown code answers invalid with the field confirm
    /// (R-GAM-26), not bad_json.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<Vec<String>>,
}

/// Fields to change. source left out keeps the stored source (manual for an entry stored
/// without one). prefix_mode: a save keeps it, sets desktop (with prefix_path, a desktop prefix
/// used in place; the podstage prefix stays untouched), or leaves desktop for the mode the
/// game had before desktop, shared for a game added as desktop (the desktop prefix stays on
/// the desktop; games.detach copies it instead). The other mode answers invalid on prefix,
/// naming games.prefix. parallel to shared and back move the prefix: only games.prefix does
/// that, a save answers invalid on prefix_mode (R-GAM-05, F-GAC-11). none only with kind
/// native. mo2_start swaps the MO2 direct start in the arguments.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GamePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<GameKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_mode: Option<PrefixMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mounts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_lock: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saves: Option<Vec<SavePair>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_files: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_appid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<GameSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proton_drift_ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appears_in: Option<Vec<Sid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mo2_start: Option<String>,
    /// Codes of [`Confirm`] as text: an unknown code answers invalid with the field confirm
    /// (R-GAM-26), not bad_json.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<Vec<String>>,
}

/// The saved game and what the write did: sandboxes switched to library_rw, the Proton pinned,
/// whether the shortcut id changed, own copies dropped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameSaved {
    pub game: Game,
    pub library_rw: Vec<Sid>,
    pub pinned: String,
    pub unpinned: String,
    pub new_shortcut_id: bool,
    pub dropped_own: Vec<String>,
    pub own_errors: Vec<String>,
}

/// `delete_prefix` also deletes the shared prefix and the shared vault.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameDelete {
    #[serde(default, skip_serializing_if = "is_false")]
    pub delete_prefix: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameDeleted {
    pub id: GameId,
    pub sandbox_count: u32,
    pub own_errors: Vec<String>,
    pub prefix_deleted: bool,
    pub prefix_error: String,
}

/// Show or hide the game in the route's sandbox and make it its autostart game; an absent field
/// leaves its value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameMembership {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart: Option<bool>,
    /// Codes of [`Confirm`] as text: an unknown code answers invalid with the field confirm
    /// (R-GAM-26), not bad_json.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<Vec<String>>,
}

/// `autostart_from` is the game that no longer starts with the session (empty: none).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MembershipSaved {
    pub game: Game,
    pub autostart_from: String,
}

/// The probes `games.list` leaves out: the prefix lock, a marked Proton change, the backup
/// count, the vault status per sandbox (one entry without `sandbox` for a shared vault).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameStatus {
    pub game: GameId,
    pub lock: Option<LockHolder>,
    pub proton_change: Option<ProtonChange>,
    pub backups: u32,
    pub saves_status: Vec<VaultState>,
}

/// Who holds a prefix lock; both none when the record is unreadable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LockHolder {
    pub sandbox: Option<Sid>,
    pub since: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtonChange {
    pub from: String,
    pub to: String,
    pub sandbox: Option<Sid>,
    pub older: bool,
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultState {
    pub sandbox: Option<Sid>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub status: VaultStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeftoverList {
    pub games: Vec<LeftoverGame>,
}

/// A game id with data left after its removal: shared prefix bytes, vault snapshots, vaults,
/// own copies, backups.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeftoverGame {
    pub id: GameId,
    pub prefix_bytes: Option<u64>,
    pub snapshots: u32,
    pub vaults: u32,
    pub own_files: u32,
    pub backups: u32,
}

/// mode is parallel or shared; from_sandbox (shared only) left out lets the engine pick the
/// prefix that moves; keep_sync is required for a game with save pairs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefixChange {
    pub mode: PrefixMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_sandbox: Option<Sid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_sync: Option<bool>,
}

/// What a prefix switch or detach did; `summary` has one English line per step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrefixReport {
    pub moved: Vec<PrefixMove>,
    pub backups: Vec<Backup>,
    pub waiting: Vec<PrefixLine>,
    pub failed: Vec<PrefixLine>,
    pub notes: Vec<PrefixLine>,
    pub summary: Vec<String>,
    pub pinned: String,
    pub game: Game,
}

/// One moved prefix; sandbox is none for detach and empty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrefixMove {
    pub game: GameId,
    pub sandbox: Option<Sid>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub how: MoveHow,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrefixLine {
    pub game: GameId,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupQuery {
    #[serde(default, skip_serializing_if = "is_false")]
    pub measure: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupList {
    pub backups: Vec<Backup>,
}

/// A folder a prefix switch left in place; `index` addresses it for the delete.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    pub index: u32,
    pub game: GameId,
    pub path: String,
    pub shown: String,
    pub sandbox: Option<Sid>,
    pub why: String,
    pub size: Option<u64>,
    pub measured: bool,
}

/// `path`: the folder the caller saw at the index, required: an index
/// alone would delete whatever stands there after the list changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupDelete {
    pub path: String,
}

str_enum! {
    GameKind {
        Proton = "proton",
        Native = "native",
        Umu = "umu",
    }
}

str_enum! {
    /// Where a game's Wine prefix lives.
    PrefixMode {
        None = "none",
        Desktop = "desktop",
        Parallel = "parallel",
        Shared = "shared",
    }
}

str_enum! {
    EntryStatus {
        PathMissing = "path_missing",
        NeedsLogin = "needs_login",
        Autostart = "autostart",
        Ready = "ready",
    }
}

str_enum! {
    ArtSlot {
        Grid = "grid",
        Wide = "wide",
        Hero = "hero",
        Logo = "logo",
        Icon = "icon",
    }
}

str_enum! {
    /// A question a write asks before it changes more than the request names.
    Confirm {
        NewShortcutId = "new_shortcut_id",
        AutostartMoves = "autostart_moves",
        LibraryRw = "library_rw",
    }
}

str_enum! {
    /// A vault's or a pair's sync. `problem`: a pair cannot be synced in
    /// the sandbox (the status's problems say why); whatever the vault
    /// last agreed, nothing syncs until the pair is fixed.
    VaultStatus {
        Synced = "synced",
        Conflict = "conflict",
        New = "new",
        Problem = "problem",
    }
}

str_enum! {
    MoveHow {
        Rename = "rename",
        Copy = "copy",
        Detach = "detach",
        Empty = "empty",
    }
}

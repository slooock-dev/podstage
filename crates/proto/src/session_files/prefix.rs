//! Data files of prefix moves, appid carries, own-prefix stamps and the
//! Proton build check, read and written in the layout 0.10 wrote.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Loose, Ordered, present};
use crate::host::wire_enum;

wire_enum! {
    JournalOp {
        ToShared = "to_shared",
        Detach = "detach",
        ToParallel = "to_parallel",
        Carry = "carry",
    }
}

wire_enum! {
    /// The steps of a change, in order; each is idempotent.
    JournalStep {
        Move = "move",
        Vault = "vault",
        Pin = "pin",
        Backups = "backups",
        Own = "own",
        Commit = "commit",
        Done = "done",
    }
}

wire_enum! {
    /// How a move makes the source the shared prefix. A detach holds
    /// `copy` or `empty` only: the desktop's folder is never renamed.
    MoveMethod {
        Rename = "rename",
        Copy = "copy",
        Empty = "empty",
    }
}

wire_enum! {
    /// Why a switch kept umu-run's default folder: a value of `kept_why`,
    /// and the `why` of the backup entry it becomes, which the kept check
    /// of a deletion reads. `kept_why` stays text in the file: a missing or
    /// other value reads as `SharedUmu`, none frees the folder.
    KeptWhy {
        SharedUmu = "umu-run's default folder, another umu game runs in it",
        KeptUmu = "umu-run's default folder, an earlier switch kept it",
    }
}

/// Whether `text` has the form of a change's stamp, `%Y%m%dT%H%M%SZ`: 8
/// digits, `T`, 6 digits, `Z`. A journal with another stamp is refused
/// (R-PFX-07): the stamp is part of every aside name.
pub fn is_stamp(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 16
        && b[8] == b'T'
        && b[15] == b'Z'
        && b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit)
}

/// `switch.json` and a finished journal. Which keys an operation needs is
/// the contract's note; maps keyed by sandbox name hold paths and keep the
/// order they were read in. Sandbox names are text as 0.10 wrote them.
///
/// The file lies in the game's folder, which a session of a game on the
/// shared prefix can write: every path is a claim (R-PFX-07). The prefix
/// move computes the folders of a step itself, from the config as it is
/// when the step runs, and takes a value read here only as the contract's
/// table on journal paths admits it. What the journal decides: `op`,
/// `step`, the sandboxes its maps cover, and among the sandboxes of the
/// config the chosen source (`sandbox`) and the sandbox whose save state
/// the shared vault takes (`state_from`).
///
/// A reader that acts (a step, the proof of a deletion, a carry's planned
/// aside name) takes an entry only when it passes its row. A reader that
/// only protects a folder (the survey of another game, the kept check of a
/// deletion) takes every text value of `source`, `others` and `kept`: an
/// entry that fails its row never frees a folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwitchFile {
    pub op: JournalOp,
    pub game: String,
    /// The chosen sandbox; `""` for a move that chose none (detach, an
    /// empty move).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<MoveMethod>,
    pub step: JournalStep,
    pub stamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_replaced: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub others: Option<Ordered<String>>,
    /// umu-run's default folder per sandbox, left where it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Ordered<String>>,
    /// A [`KeptWhy`] per key of `kept`, as text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_why: Option<Ordered<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vaults: Option<Ordered<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<Ordered<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_root: Option<String>,
    /// A tool name (no `/`, not `.` or `..`), or the entry's own
    /// `compat_tool` at use: the pin step reads the tool's build, the
    /// commit writes the value. Never compared with a recomputation. The
    /// host's own reading of the sandbox Steam's tool mapping is input a
    /// session writes: only a name of that form is taken from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// The entry's kind as the plan wrote it, `proton` or `umu`. Read as
    /// text and not checked against `GameKind`: only `umu` is compared.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<Vec<[String; 2]>>,
    /// Never read back: the commit re-roots `own_files` from the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_files: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside: Option<Ordered<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub save_sync: Option<Option<bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copier: Option<CopierFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `journals/<n>-<stamp>-<op>.json`: a `switch.json` at step `done`.
pub type JournalFile = SwitchFile;

/// The process that copies a seed: `start` field 22 of its
/// `/proc/<pid>/stat` as text, `dest` the copy's folder. Stopped only
/// while pid, start and `dest` in its command line all match: the record
/// lies where a game can write it, and `pid` is a host pid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopierFile {
    pub pid: u32,
    pub start: String,
    pub dest: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A folder a change left in place. `sandbox` `""` for one of no sandbox;
/// `size` and `measured` absent or `""` until measured. The file lies where
/// a game can write it: an entry is sized, set aside or deleted only when
/// `path` equals a folder the contract's table computes for the game: its
/// own prefix folder or umu-run's default folder in a sandbox of the
/// config, an aside name of the first, or one of the two replaced names
/// (R-PFX-07). Any other shows as not found, and its deletion only drops it
/// from the list. A reader that only protects a folder takes every `path`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupEntry {
    pub path: String,
    pub sandbox: String,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `backups.json`.
pub type BackupsFile = Vec<BackupEntry>;

/// A move under way: old appid, new appid, inode of the moved folder, its
/// stamp in nanoseconds.
pub type MovingAppid = (u64, u64, u64, i64);

/// `game-appids.json`: game id to the appid its prefix was carried for,
/// plus the moves under way. Values 0.10 skipped are kept as they were.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameAppidsFile {
    #[serde(flatten)]
    pub appids: BTreeMap<String, Loose<u64>>,
    #[serde(rename = "~moving", default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<Loose<BTreeMap<String, Loose<MovingAppid>>>>,
}

/// The own-prefix stamp of one game; `stamp` null when it had no own
/// prefix at the first start with `prefix`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnPrefixStamp {
    pub prefix: String,
    pub stamp: Option<i64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `own-prefix-stamps.json`: game id to its stamp, in the order read. An
/// entry that is no object, has no text `prefix` or a `stamp` that is no
/// integer reads as `Odd` and is kept as it was (the contract's note says
/// what each means).
pub type OwnPrefixStampsFile = Ordered<Loose<OwnPrefixStamp>>;

/// `proton-build`: the build that last ran the shared prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtonBuildFile {
    pub build: String,
    pub sandbox: String,
    pub tool: String,
    pub at: String,
}

/// `proton-change`: the mark of a build change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtonChangeFile {
    pub from: String,
    pub to: String,
    pub sandbox: String,
    pub older: bool,
    pub at: String,
    pub dismissed: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

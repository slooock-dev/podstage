//! Session files level 1, `contracts/session-files-v1.json`: the files the
//! host and the code in a session exchange, and the data files of 0.10 that
//! 0.10.5 reads and writes in their layout. One type per file object of the
//! contract, named like it; where, who and how each file is read, and who
//! can write it, is the object's note and `trust`.
//!
//! Field types keep the reference's units and JSON types (seconds against
//! nanoseconds, integer against float, text times). A field is `Option` in
//! Rust where the reference reader took its absence, even when the writer
//! always writes it (the contract then lists it as required). `extra` holds
//! the keys this version does not know, where the reference kept them on a
//! rewrite; without it a rewrite drops them silently. It keeps their values,
//! not their place among the named fields. Sandbox names in
//! files of the 0.10 layout are plain text: a name 0.10 accepted and `Sid`
//! refuses must not make a kept file unreadable. Files whose writer and
//! readers are both this binary refuse unknown keys. A field changed here
//! without the contract file fails `tests/session_files_contract.rs`.

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::net::IpAddr;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::api::{GameKind, PrefixMode, Side, Surface};
use crate::codes::Code;
use crate::host::{AppCommand, Codec, Open, StreamState, wire_enum};
use crate::ids::{GameId, Sid};

pub mod limits;
mod prefix;
mod vault;

pub use prefix::*;
pub use vault::*;

/// File names and paths of the contract's `Path:` lines. Share dir names
/// are relative to `share_dir(sid)`, HOME paths to the sandbox HOME, data
/// paths to `DATA_DIR`; a vault is `DATA_DIR/saves/<sandbox>/<game>` or
/// `DATA_DIR/saves/_shared/<game>`, a game folder `DATA_DIR/games/<game>`.
pub mod paths {
    pub const SESSION: &str = "session.json";
    pub const STREAM: &str = "stream.json";
    pub const STATS: &str = "stats.json";
    pub const PERF: &str = "perf.json";
    pub const LAUNCH: &str = "launch.json";
    /// The one folder of the share dir the app sandbox may write; [`PERF`],
    /// [`LAUNCH`] and [`SHARE_LOCKS`] lie in it. The share dir itself,
    /// `host.sock` and the streamer's files are read-only in the app
    /// sandbox: a game could otherwise replace the socket or rewrite the
    /// stream state.
    pub const APP_SHARE: &str = "app";

    pub const GAMES: &str = ".local/share/podstage/games.json";
    pub const PLAYED: &str = ".local/share/podstage/played.json";
    pub const GAME_APPIDS: &str = ".local/share/podstage/game-appids.json";
    pub const OWN_PREFIX_STAMPS: &str = ".local/share/podstage/own-prefix-stamps.json";
    pub const PLAYING: &str = ".cache/podstage/playing.json";
    pub const REQUEST: &str = ".cache/podstage/request.json";
    pub const ANSWER: &str = ".cache/podstage/answer.json";
    pub const REFUSED: &str = ".cache/podstage/refused.json";
    pub const SAVES_ELSEWHERE: &str = ".cache/podstage/saves-elsewhere.json";
    pub const AUTOSTART: &str = ".cache/podstage/launcher-autostart";
    pub const COMPAT_BASELINE: &str = ".cache/podstage/compat-baseline.vdf";

    /// `DATA_DIR/locks`, bound read-only into a session: a session can
    /// neither remove nor replace a lock file, so no second opener locks a
    /// fresh inode while a runner holds the old one.
    pub const LOCKS_DIR: &str = "locks";
    pub const LOCK_SUFFIX: &str = ".lock";
    /// The folder of the holder records of the session's runners, in
    /// [`APP_SHARE`]: `share_dir/app/locks/<name>.json`, a hint that never
    /// decides whether a lock is free.
    pub const SHARE_LOCKS: &str = "locks";
    /// Replaces a lock file's `.lock`: its holder record's name, as the
    /// reference builds it (`gamerun.py:210-213`).
    pub const HOLDER_SUFFIX: &str = ".json";
    pub const SAVES_DIR: &str = "saves";
    /// The vault folder of games on a shared prefix, in place of a sandbox.
    pub const SHARED_VAULT: &str = "_shared";
    pub const GAMES_DIR: &str = "games";

    pub const VAULT_PAIRS: &str = "pairs.json";
    pub const VAULT_PAIRS_RETIRED: &str = "pairs.json.retired";
    pub const VAULT_STATE: &str = "state.json";
    pub const VAULT_LOG: &str = "log.txt";
    pub const VAULT_LOCK: &str = "lock";
    pub const VAULT_SNAPSHOTS: &str = "snapshots";

    pub const SWITCH: &str = "switch.json";
    pub const BACKUPS: &str = "backups.json";
    /// The flock target around every rewrite of `backups.json`.
    pub const BACKUPS_LOCK: &str = ".backups.lock";
    pub const JOURNALS: &str = "journals";
    pub const PROTON_BUILD: &str = "proton-build";
    pub const PROTON_CHANGE: &str = "proton-change";
    /// Appended to a seed copy's folder name: its copier record.
    pub const COPIER_SUFFIX: &str = ".copier";
}

/// A value of a kept 0.10 file: the type the contract names, or any other
/// JSON value 0.10 tolerated there (its reader skipped it) and kept on a
/// rewrite. Read as `Odd`, the value means what the contract's note says
/// and is written back as it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Loose<T> {
    Typed(T),
    Odd(Value),
}

/// A JSON object in the order it was read; through `serde_json::Value`
/// the order is lost (its map sorts). `games.json` keeps the order of the
/// game entry, `switch.json` the order of its maps keyed by sandbox, and a
/// file 0.10 read but did not write may hold any order. The reference wrote
/// `own-prefix-stamps.json` with sorted keys: its writer sorts before it
/// writes. A key read twice keeps its last value at its first place, as
/// the reference's reader (a Python dict) did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ordered<V>(pub Vec<(String, V)>);

/// Environment, art and reason arguments of a manifest game.
pub type TextMap = Ordered<String>;

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Ordered(Vec::new())
    }
}

impl<V: Serialize> Serialize for Ordered<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Ordered<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Entries<V>(PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for Entries<V> {
            type Value = Ordered<V>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Ordered<V>, A::Error> {
                // The index keeps a file a game wrote from costing a
                // search per key.
                let mut out: Vec<(String, V)> = Vec::new();
                let mut at: BTreeMap<String, usize> = BTreeMap::new();
                while let Some((k, v)) = a.next_entry::<String, V>()? {
                    match at.get(&k).and_then(|i| out.get_mut(*i)) {
                        Some(entry) => entry.1 = v,
                        None => {
                            at.insert(k.clone(), out.len());
                            out.push((k, v));
                        }
                    }
                }
                Ok(Ordered(out))
            }
        }
        d.deserialize_map(Entries(PhantomData))
    }
}

/// Reads a key that may be absent (outer none) or null (inner none); use
/// with `default` and `skip_serializing_if = "Option::is_none"`.
pub(crate) fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

// -- share dir -------------------------------------------------------------

/// `session.json`: what the streamer needs, written before `podman run`.
/// Defaults of the optional fields: `address` `0.0.0.0`, `stream_timeout_s`
/// 60, the others the streamer's own. `started`: the start's one stamp. A
/// `surface` the streamer does not know reads: the two sides can differ by
/// a version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionFile {
    pub session: Sid,
    pub started: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub ports: StreamPorts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_timeout_s: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fec_percentage: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide_hold_ms: Option<u64>,
    pub hdr: bool,
    pub surface: Open<Surface>,
    pub app: AppCommand,
    pub share_dir: String,
    /// The address pasta maps the host to in the session (`podman run`'s
    /// `--map-guest-addr`): a connection the host opens to its own address
    /// reaches the session from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_guest_addr: Option<IpAddr>,
    /// Page origins the browser stream admits besides its own (scheme,
    /// host and port, compared exactly), such as the Android app's asset
    /// origin. Absent: only the stream's own origin, `http://` or
    /// `https://` followed by the IP and port the page connected to.
    /// Every page needs a token.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub browser_origins: Vec<String>,
    /// The streamer writes the preview each time this many seconds passed.
    /// Absent: it writes none, the preview is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_interval_s: Option<u64>,
}

/// The stream ports by role; `browser` the browser stream's (UDP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamPorts {
    pub rtsp: u16,
    pub video: u16,
    pub control: u16,
    pub audio: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<u16>,
}

/// `stream.json`: the host contract's stream state.
pub type StreamFile = StreamState;

/// `stats.json`, rewritten once a second. Means over the last second;
/// null where the streamer has no figure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatsFile {
    pub at: u64,
    pub fps: f64,
    pub bitrate_kbps: f64,
    pub encode_ms: f64,
    pub gpu_encode_ms: Option<f64>,
    pub frames_total: u64,
    pub key_frames_total: u64,
    pub round_trip_ms: Option<f64>,
    pub loss_percent: Option<f64>,
    pub stream: Option<StreamInfo>,
    /// The stream's frames go out whole (the browser stream): the client
    /// reports no packet loss, so `loss_percent` says nothing. Absent while
    /// false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub loss_unmeasured: bool,
}

/// `skip_serializing_if` of an optional flag: a false flag is left out.
fn is_false(b: &bool) -> bool {
    !*b
}

wire_enum! {
    DynamicRange {
        Sdr = "sdr",
        Hdr = "hdr",
    }
}

wire_enum! {
    Chroma {
        Yuv420 = "yuv420",
        Yuv444 = "yuv444",
    }
}

/// The negotiated stream; `bitrate` in bits per second.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u64,
    pub codec: Open<Codec>,
    pub dynamic_range: Open<DynamicRange>,
    pub chroma: Open<Chroma>,
}

/// `perf.json` of the frame time probe; `fps` absent while nothing draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerfFile {
    pub schema: u32,
    pub source: String,
    pub ts: u64,
    pub app_id: u32,
    pub samples: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
}

wire_enum! {
    LaunchState {
        Interstitial = "interstitial",
        Ended = "ended",
    }
}

/// `launch.json`: the game launch Steam holds (`interstitial`), or that the
/// launched game is over (`ended`, only from a session that ends with it);
/// `app` the id in digits. Another `state` reads as unknown, which is
/// neither.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchFile {
    pub app: String,
    pub state: Open<LaunchState>,
    pub since: u64,
}

// -- sandbox HOME ----------------------------------------------------------

/// `games.json`, the session's game manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamesFile {
    pub version: u32,
    pub sandbox: Sid,
    pub started: u64,
    /// `en` or `de`; `auto` in the lists of a host before 0.14.
    pub language: String,
    pub guide_hold_ms: u64,
    /// A game id, `""` for none.
    pub autostart: String,
    pub games: Vec<ManifestGame>,
}

wire_enum! {
    /// Why a manifest game does not start; `""` when it does.
    ReasonCode {
        None = "",
        BadArgs = "bad_args",
        ProtonMissing = "proton_missing",
        NeedsBigPicture = "needs_big_picture",
    }
}

/// One game of the manifest: kept games in their order, then the ones
/// left out with `reason`. Empty strings mean none (`lock`, `vault`,
/// `compat_dir`, `proton`, `source`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestGame {
    pub id: String,
    pub name: String,
    pub kind: GameKind,
    pub source: String,
    pub prefix_kind: PrefixMode,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: TextMap,
    pub pv_rw: Vec<String>,
    pub pv_ro: Vec<String>,
    pub compat_dir: String,
    pub compat_external: bool,
    pub proton: String,
    pub proton_name: String,
    pub proton_pinned: bool,
    pub gameid: String,
    pub lock: String,
    pub vault: String,
    pub build_record: Option<BuildRecordRef>,
    pub art: TextMap,
    pub startable: bool,
    pub startable_nosteam: bool,
    pub reason: String,
    pub reason_code: ReasonCode,
    pub reason_args: TextMap,
}

/// Where the runner records the Proton build of each launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildRecordRef {
    pub path: String,
    pub sandbox: Sid,
    pub tool: String,
}

/// `playing.json`: the game the runner runs. `pid` is in the session's pid
/// namespace: map it through `NSpid` before comparing it on the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayingFile {
    pub id: GameId,
    pub name: String,
    pub since: String,
    pub pid: u32,
    pub pid_start: Option<u64>,
    pub started: u64,
}

/// `played.json`: game id to the end of its last run, ISO 8601 UTC; a
/// value that is no text is kept as it was.
pub type PlayedFile = BTreeMap<String, Loose<String>>;

wire_enum! {
    RequestOp {
        Stop = "stop",
        Resolve = "resolve",
    }
}

/// `request.json`: `game` and `keep` for `resolve` only. Code in the
/// session writes it, a game included: an unknown key refuses the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestFile {
    pub op: RequestOp,
    pub started: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<Side>,
}

/// `answer.json`: the request it answers (`op` and `started` null when the
/// request did not read), then the outcome; `code` null on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerFile {
    pub op: Option<RequestOp>,
    pub started: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameId>,
    pub ok: bool,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub code: Option<Code>,
    pub detail: String,
}

/// `refused.json`: the runner did not start `game` because its prefix lock
/// was held. It names no holder: the holder's record lies in the holding
/// session's share dir; the service names it when it shows the notice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefusedFile {
    pub game: GameId,
    pub since: u64,
}

/// One game of `saves-elsewhere.json`: started without save sync in the
/// session `started` names, because its save lock was held or its vault's
/// lock did not come free within the wait. No holder and no cause, as in
/// [`RefusedFile`]: the holder of a vault lock writes no record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavesElsewhereRecord {
    pub since: u64,
    pub started: u64,
}

/// `saves-elsewhere.json`: game id to its record.
pub type SavesElsewhereFile = BTreeMap<GameId, SavesElsewhereRecord>;

/// The holder record of a lock, `share_dir/app/locks/<name>.json` of the
/// runner's session. `session` is the holder's sandbox as text (`""`:
/// none), written in the session: the service names a holder by the sandbox
/// whose share folder holds the record, never by this text. `pid` is in
/// that session's pid namespace and is never signalled or looked up on the
/// host. A hint: whether a lock is free is the probe's answer alone, never
/// the record's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockHolderFile {
    pub game: String,
    pub session: String,
    pub since: String,
    pub pid: u32,
}

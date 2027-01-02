//! Error and blocker codes. The string of a code is its serde form and the
//! `code` field on the wire; renaming one breaks every client silently.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::api::{Confirm, StartAnswer};
use crate::host::{Open, ProbeCause};
use crate::ids::Sid;

macro_rules! codes {
    ($($variant:ident = $s:literal, $status:literal;)+) => {
        /// A refusal or blocker code.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Code {
            $($variant,)+
            /// A code of a newer service ([`crate::unknown`]).
            Other(crate::unknown::Text),
        }

        impl Code {
            /// Every known code, in declaration order.
            pub const ALL: &'static [Code] = &[$(Code::$variant,)+];

            /// HTTP status the service answers with.
            pub fn http_status(self) -> u16 {
                match self { $(Code::$variant => $status,)+ Code::Other(_) => 500 }
            }

            /// Inverse of [`Code::as_str`].
            pub fn from_str_code(s: &str) -> Option<Code> {
                match s { $($s => Some(Code::$variant),)+ _ => None }
            }
        }

        crate::unknown::open_enum_impls!(Code { $($variant = $s,)+ });
    };
}

codes! {
    // Start gates (F-SES-06). `seat_rule` is not kept.
    NotSetUp = "not_set_up", 409;
    NoLogin = "no_login", 409;
    SteamOff = "steam_off", 409;
    LauncherImage = "launcher_image", 409;
    SandboxSteamOpen = "sandbox_steam_open", 409;
    ResolutionNeeded = "resolution_needed", 409;
    HostLock = "host_lock", 409;
    DesktopSteam = "desktop_steam", 409;
    DesktopSteamAccount = "desktop_steam_account", 409;
    OtherSession = "other_session", 409;
    ImageMissing = "image_missing", 409;
    Busy = "busy", 409;
    // Other action errors (F-SES-07).
    Blocked = "blocked", 409;
    PortBusy = "port_busy", 409;
    SessionDied = "session_died", 409;
    DesktopSteamCloseFailed = "desktop_steam_close_failed", 409;
    SandboxSteamCloseFailed = "sandbox_steam_close_failed", 409;
    SessionRunning = "session_running", 409;
    NotFound = "not_found", 404;
    Invalid = "invalid", 400;
    // Games (inventory part 3: R-GAM-01, R-GAM-07, R-GAM-22, R-GAM-26).
    IdHasData = "id_has_data", 409;
    LastSandbox = "last_sandbox", 409;
    ConfirmNeeded = "confirm_needed", 409;
    KeepSyncNeeded = "keep_sync_needed", 409;
    ConversionUnsaved = "conversion_unsaved", 409;
    LockBusy = "lock_busy", 409;
    MoveUnfinished = "move_unfinished", 409;
    SourceUnreadable = "source_unreadable", 409;
    // Saves (R-SAV-25, R-SAV-27).
    PairOutsidePrefix = "pair_outside_prefix", 409;
    SaveConflict = "save_conflict", 409;
    SavePending = "save_pending", 409;
    // API conventions and routes (part 5).
    Unauthorized = "unauthorized", 401;
    BadCode = "bad_code", 403;
    NoInvite = "no_invite", 403;
    BadDevice = "bad_device", 403;
    RequestsOff = "requests_off", 403;
    BadOrigin = "bad_origin", 403;
    RequestPending = "request_pending", 409;
    TooMany = "too_many", 429;
    BadRequest = "bad_request", 400;
    NoPreview = "no_preview", 404;
    NoClientPackage = "no_client_package", 404;
    NoDisplay = "no_display", 409;
    OwnUnit = "own_unit", 409;
    UninstallScheduled = "uninstall_scheduled", 409;
    ConfigInvalid = "config_invalid", 500;
    StoreInvalid = "store_invalid", 500;
    HandoffFailed = "handoff_failed", 500;
    Internal = "internal", 500;
    // Added by the 0.10.5 design.
    MaxSessions = "max_sessions", 409;
    LibraryRwExclusive = "library_rw_exclusive", 409;
    SameAccount = "same_account", 409;
    SharedRwPath = "shared_rw_path", 409;
    NoAnswer = "no_answer", 409;
    GpuUnknown = "gpu_unknown", 409;
    // Transport guards (part 5 "Conventions", guard order).
    BadJson = "bad_json", 400;
    BadLength = "bad_length", 400;
    ShortBody = "short_body", 400;
    LocalOnly = "local_only", 403;
    // A device that only plays on a route of the managing ones.
    ManageOnly = "manage_only", 403;
    MethodNotAllowed = "method_not_allowed", 405;
    Timeout = "timeout", 408;
    LengthRequired = "length_required", 411;
    TooLarge = "too_large", 413;
    UnsupportedType = "unsupported_type", 415;
    WrongHost = "wrong_host", 421;
    TooManyHeaders = "too_many_headers", 431;
    // Game files and saves (F-GAC-08, F-GAC-09, F-SAV-07); also a play
    // route for a sandbox the calling device may not open (F-DEV-05).
    Forbidden = "forbidden", 403;
    NotText = "not_text", 409;
    OwnRefused = "own_refused", 409;
    OwnFailed = "own_failed", 500;
    NoSaves = "no_saves", 409;
    SaveSyncOff = "save_sync_off", 409;
    NotShown = "not_shown", 409;
    SaveRefused = "save_refused", 409;
    // Prefix switches, detach, update from source, backups (F-GAC-11 to 14).
    NotSwitchable = "not_switchable", 409;
    DesktopUsesPrefix = "desktop_uses_prefix", 409;
    GamesDir = "games_dir", 409;
    PrefixChangeFailed = "prefix_change_failed", 500;
    NotInPlace = "not_in_place", 409;
    NoSource = "no_source", 409;
    SourceGone = "source_gone", 409;
    BackupKept = "backup_kept", 409;
    BackupChanged = "backup_changed", 409;
    // Sandboxes, setup, service (R-SBX-06, F-CFG-06, F-SET-04, 09, 10, F-SVC-02).
    DeleteFailed = "delete_failed", 500;
    MoveFailed = "move_failed", 500;
    NothingToFix = "nothing_to_fix", 409;
    FixFailed = "fix_failed", 500;
    BuildFailed = "build_failed", 500;
    UpdateFailed = "update_failed", 502;
    // This install cannot be replaced by a button; the detail is the
    // catalog sentence that says why.
    UpdateBlocked = "update_blocked", 409;
    UnitFailed = "unit_failed", 500;
    // Host login lease (T-API-23) and skipped batch rows (F-GAC-05).
    LeaseEnded = "lease_ended", 409;
    Duplicate = "duplicate", 409;
    WriteFailed = "write_failed", 500;
    PrefixNotCopied = "prefix_not_copied", 500;
    // The target of a move or placement exists and is not what the operation
    // would put there (F-SET-08).
    TargetExists = "target_exists", 409;
    // A root line run through pkexec for a local caller (F-SET-06): pkexec
    // missing or without an authentication agent, or the dialog dismissed.
    NoAgent = "no_agent", 409;
    Dismissed = "dismissed", 409;
    // A stream ticket for a sandbox whose session does not run, a finished
    // login for one whose login session does not (0.11 design 6.16).
    NotRunning = "not_running", 409;
    // Pairing through the head (0.11).
    HostOffline = "host_offline", 409;
    NoPending = "no_pending", 409;
    PairFailed = "pair_failed", 409;
    // Devices of another podstage: one that knows no handover, and one that
    // confirmed none although an invite was used (0.14).
    HostTooOld = "host_too_old", 409;
    InvitesUsed = "invites_used", 409;
    // A stream beside the device that plays: its player said no, or nothing.
    Declined = "declined", 409;
    Unanswered = "unanswered", 409;
    // An install that does not fit (0.14).
    NoSpace = "no_space", 409;
}

/// A refusal: the `error` of `{"error": {...}}`. `blockers` (with
/// `blocked`) and `extra` are serialised flat beside `code` and `detail`;
/// which code carries which key is [`Code::extras`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub code: Code,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blockers: Option<Vec<Blocker>>,
    #[serde(flatten)]
    pub extra: ErrorExtra,
}

impl ApiError {
    pub fn new(code: Code, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            blockers: None,
            extra: ErrorExtra::default(),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.text(), self.detail)
    }
}

impl std::error::Error for ApiError {}

/// The code-specific keys of a refusal besides `blockers`, the extras this
/// level defines: `fields` (invalid), `job` (busy, when a service job holds
/// the lane), `in_use_by` (busy, when another device streams the session:
/// its name as the register knows it, empty when unknown), `confirm` (confirm_needed, with `sandboxes` or
/// `autostart_from_name`), `sandboxes` (session_running, and
/// sandbox_steam_open and save_pending where the refusal names its
/// sandbox), `container`
/// (other_session, no_answer), `port` and `proto` (port_busy), `allow`
/// (method_not_allowed), `path` (forbidden, where a path was refused),
/// `probe_cause` and `probe_detail` (gpu_unknown, when a session's
/// streamer probed no codec: the probe's cause and its check's English
/// line, from which a surface words the refusal in its language); a key
/// crosses only with these codes ([`Code::extras`]). Also `Job.extra`
/// of a failed job, whose blockers are in `Job.blockers`. A reader ignores
/// a key it does not know.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ErrorExtra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::unknown::read"
    )]
    pub confirm: Option<Vec<Confirm>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandboxes: Option<Vec<Sid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart_from_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proto: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_use_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_cause: Option<Open<ProbeCause>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_bytes: Option<u64>,
}

impl Code {
    /// The keys of [`ApiError`] besides `code` and `detail` a refusal with
    /// this code carries, the contract's note "Extras by code": `blockers`
    /// with `blocked`, the [`ErrorExtra`] keys with their codes. Every other
    /// code carries none. A key a code does not list never reaches a client
    /// with that code.
    pub fn extras(self) -> &'static [&'static str] {
        match self {
            Code::Invalid => &["fields"],
            Code::Blocked => &["blockers"],
            Code::Busy => &["job", "in_use_by"],
            Code::ConfirmNeeded => &["confirm", "sandboxes", "autostart_from_name"],
            Code::SessionRunning | Code::SandboxSteamOpen | Code::SavePending => &["sandboxes"],
            Code::OtherSession | Code::NoAnswer => &["container"],
            Code::PortBusy => &["port", "proto"],
            Code::MethodNotAllowed => &["allow"],
            Code::Forbidden => &["path"],
            Code::GpuUnknown => &["probe_cause", "probe_detail"],
            Code::NoSpace => &["need_bytes", "free_bytes"],
            _ => &[],
        }
    }

    /// The keys of [`Code::extras`] that are this code's payload: `blockers`
    /// with `blocked`, `confirm` with `confirm_needed`. Without them (absent,
    /// null or empty) a refusal is malformed: valid by the schema, but a
    /// client would open a question with nothing in it.
    pub fn required_extras(self) -> &'static [&'static str] {
        match self {
            Code::Blocked => &["blockers"],
            Code::ConfirmNeeded => &["confirm"],
            _ => &[],
        }
    }
}

impl ErrorExtra {
    /// The keys of `map` this type defines, typed by its own serde reading;
    /// every other key is left out. `null` reads as an absent key. A defined
    /// key whose value has another type fails the whole map: no part of it
    /// is typed then. The struct's fields decide which keys count; there is
    /// no second list of them.
    pub fn from_map(map: &Map<String, Value>) -> Result<ErrorExtra, ExtraMisfit> {
        let typed = ErrorExtra::deserialize(map).map_err(|whole| {
            // serde_json names no field; the key that fails on its own does.
            // The fields are read independently, so a failing map has one;
            // should that stop holding, the misfit has an empty key.
            map.iter()
                .find_map(|(key, value)| {
                    let one = Map::from_iter([(key.clone(), value.clone())]);
                    ErrorExtra::deserialize(&one).err().map(|e| ExtraMisfit {
                        key: key.clone(),
                        kind: MisfitKind::of(&e),
                    })
                })
                .unwrap_or_else(|| ExtraMisfit {
                    key: String::new(),
                    kind: MisfitKind::of(&whole),
                })
        })?;
        // A reader of an answer takes an unknown question; the producer of
        // one never writes it.
        if typed
            .confirm
            .iter()
            .flatten()
            .any(|c| matches!(c, Confirm::Other(_)))
        {
            return Err(ExtraMisfit {
                key: "confirm".to_owned(),
                kind: MisfitKind::Refused,
            });
        }
        Ok(typed)
    }
}

/// An extra of an error that does not fit its key: the key and a fixed
/// word, never the value, which can be a path or a user's text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("extra {key}: {kind}")]
pub struct ExtraMisfit {
    pub key: String,
    pub kind: MisfitKind,
}

/// What is wrong with an extra, one of a closed set of words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MisfitKind {
    /// A key a code requires ([`Code::required_extras`]) is absent, null or empty.
    Missing,
    WrongType,
    OutOfRange,
    /// A value its type refuses: an id that does not parse, an unknown enum value.
    Refused,
}

impl MisfitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MisfitKind::Missing => "missing",
            MisfitKind::WrongType => "wrong type",
            MisfitKind::OutOfRange => "out of range",
            MisfitKind::Refused => "refused",
        }
    }

    /// The kind of a failed serde_json reading, taken from the start of its
    /// message; the message itself quotes the value and is dropped here.
    pub fn of(e: &serde_json::Error) -> MisfitKind {
        let message = e.to_string();
        if message.starts_with("invalid type") {
            MisfitKind::WrongType
        } else if message.starts_with("invalid value") || message.starts_with("invalid length") {
            MisfitKind::OutOfRange
        } else {
            MisfitKind::Refused
        }
    }
}

impl std::fmt::Display for MisfitKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A start gate that holds. `answers` are the start flags that clear it
/// (empty: shown, not asked); `choices` only with `resolution_needed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Blocker {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub code: Code,
    pub detail: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub answers: Vec<StartAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
}

impl Blocker {
    pub fn new(code: Code, detail: impl Into<String>, answers: Vec<StartAnswer>) -> Self {
        Self {
            code,
            detail: detail.into(),
            answers,
            choices: None,
        }
    }

    /// Whether the code or an answer is one this build does not know: a
    /// reader keeps it, a blocker of this build's own never carries one.
    pub fn has_unknown(&self) -> bool {
        matches!(self.code, Code::Other(_))
            || self
                .answers
                .iter()
                .any(|a| matches!(a, StartAnswer::Other(_)))
    }

    pub fn overridable(&self) -> bool {
        !self.answers.is_empty()
    }
}

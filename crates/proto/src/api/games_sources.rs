//! Games from sources: scan rows, batch add, update from source.

use std::collections::BTreeMap;

use super::games::{GameKind, GameNew, PrefixMode};
use super::is_false;
use super::saves::SaveCandidate;
use crate::codes::Code;
use crate::ids::{GameId, Sid};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceScan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirs: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceRows {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub source: GameSource,
    pub rows: Vec<SourceRow>,
}

/// Which candidate of a source, at least one key ({} answers invalid): key for a record source
/// (desktop-steam, heroic, lutris), folder and target for scan. A client passes SourceRow.ref
/// back unchanged as BatchItem.ref; for a scan row the target may be one of its start_choices.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// A sentence the reader words in its own language: a catalog key, the values of its
/// {name} placeholders, and the placeholders filled by another note.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub key: String,
    pub params: BTreeMap<String, String>,
    pub nested: BTreeMap<String, Note>,
}

/// A candidate of a source. prefix is the default among prefix_choices, null exactly when
/// prefix_choices is empty (a native row is added with prefix_mode none, a blocked row is not
/// added). entry holds the fields an add takes; blocked says why it cannot be added (empty when
/// it can). save_candidates are the save folders of the source prefix of a Wine-runner row
/// (empty for every other row), newest first. start_file is the file a row of the scan's list
/// starts, below its game folder, and start_kind its kind; both are left out in the lists of the
/// record sources. warnings name what the start of the game would miss in a session, a symbolic
/// link out of the mounted folders. start_choices are the start files a scan row offers, its
/// own among them, as the scan ranks them; left out with only one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceRow {
    pub r#ref: SourceRef,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub source: GameSource,
    pub name: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub kind: GameKind,
    pub runs_with: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub prefix_choices: Vec<PrefixMode>,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub prefix: Option<PrefixMode>,
    /// The English sentences of notes, joined by "; ".
    pub note: String,
    pub notes: Vec<Note>,
    pub sandboxes_note: Vec<Sid>,
    pub duplicate: String,
    pub blocked: String,
    pub blocked_note: Option<Note>,
    pub save_hint: Option<String>,
    pub save_candidates: Vec<SaveCandidate>,
    pub entry: GameNew,
    pub default_pick: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_file: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::unknown::read"
    )]
    pub start_kind: Option<StartKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Note>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub start_choices: Vec<StartChoice>,
}

/// One start file of a scan row and what the row shows with it. target is SourceRef.target of the
/// row's folder: BatchItem.ref names it to add this start file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartChoice {
    pub target: String,
    pub start_file: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub start_kind: StartKind,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub kind: GameKind,
    pub runs_with: String,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub prefix: Option<PrefixMode>,
    pub notes: Vec<Note>,
    pub duplicate: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchAdd {
    pub items: Vec<BatchItem>,
    /// Codes of [`Confirm`](super::games::Confirm) as text: an unknown code answers invalid with the field confirm
    /// (R-GAM-26), not bad_json.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<Vec<String>>,
}

/// One row to add as the source listed it; prefix left out takes SourceRow.prefix; id with
/// adopt_data attaches leftover data. save_pairs names save_candidates of the row by their host
/// folder; not together with save.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchItem {
    pub source: GameSource,
    pub r#ref: SourceRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<PrefixMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub save: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub save_pairs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub adopt_data: bool,
}

/// Added rows, skipped rows with their code, sandboxes switched to library_rw, the Proton
/// pinned per game, notes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchResult {
    pub added_items: Vec<BatchAdded>,
    pub skipped: Vec<BatchSkip>,
    pub library_rw: Vec<Sid>,
    pub pinned: BTreeMap<String, String>,
    pub notes: Vec<BatchNote>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchAdded {
    pub index: u32,
    pub id: GameId,
}

/// A skipped row and why; code duplicate, write_failed and prefix_not_copied only appear here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchSkip {
    pub r#ref: SourceRef,
    pub index: u32,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub code: Code,
    pub detail: String,
    /// Why, for the reader to word; none where detail is the host's own text.
    pub note: Option<Note>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchNote {
    pub r#ref: SourceRef,
    pub index: u32,
    pub id: GameId,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub code: NoteCode,
    pub detail: String,
    pub note: Option<Note>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceApply {
    /// Codes of [`Confirm`](super::games::Confirm) as text: an unknown code answers invalid with the field confirm
    /// (R-GAM-26), not bad_json.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<Vec<String>>,
}

/// What the source holds now against the entry; `applied` is false for a check and for an apply
/// without changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceUpdate {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub source: GameSource,
    pub changes: Vec<FieldChange>,
    pub prefix_note: Option<SourceNote>,
    pub applied: bool,
    pub new_shortcut_id: bool,
}

/// One field, old and new as text (`env` as sorted `K=V` lines).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldChange {
    pub field: String,
    pub old: String,
    pub new: String,
}

/// A note that is never applied, such as `prefix_changed_at_source`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceNote {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub code: NoteCode,
    pub detail: String,
    pub note: Note,
}

str_enum! {
    /// Where a game entry came from; manual has no source to scan.
    GameSource {
        DesktopSteam = "desktop-steam",
        Scan = "scan",
        Manual = "manual",
        Heroic = "heroic",
        Lutris = "lutris",
    }
}

str_enum! {
    /// The kind of file a scan row starts; desktop-entry when only a .desktop file in the game
    /// folder says that the file starts the game.
    StartKind {
        Script = "script",
        Program = "program",
        WindowsExe = "windows-exe",
        AppImage = "appimage",
        DesktopEntry = "desktop-entry",
    }
}

str_enum! {
    /// A note on an added row or a source update; never a refusal.
    NoteCode {
        DetachNote = "detach_note",
        UnpinnedUmu = "unpinned_umu",
        SaveNotAdded = "save_not_added",
        PrefixNotCopied = "prefix_not_copied",
        PrefixChangedAtSource = "prefix_changed_at_source",
    }
}

//! Game files: artwork, MO2 starts, own copies, host folder browsing.

use super::games::GamePatch;
use serde::{Deserialize, Serialize};

/// The staged upload; a game save takes it by this path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtStored {
    pub path: String,
}

/// v: a cache key the page appends so a changed picture gets a new URL; the service does not
/// read it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v: Option<String>,
}

/// The start file and arguments as the editor holds them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mo2Query {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
}

/// MO2's start choices, none for a start file that is not MO2.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mo2Starts {
    pub mo2: Option<Mo2Choices>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mo2Choices {
    pub titles: Vec<String>,
    pub start: String,
}

/// The own-file line *Add file* adds for `path`, checked against the editor's entry
/// (`original_id` absent: a new game). Writes nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnAdd {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_id: Option<String>,
    pub game: GamePatch,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnLine {
    pub line: String,
    pub host: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnPath {
    pub path: String,
}

/// `newline` turns every line break of `text` into the file's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnWrite {
    pub path: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newline: Option<String>,
}

/// An own file as text: the sandbox's copy, or the desktop file while no copy exists; `newline`
/// is the file's line break.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnText {
    pub path: String,
    pub host: String,
    pub text: String,
    pub size: u64,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub source: OwnSource,
    pub max: u64,
    pub newline: String,
}

/// An own file in one sandbox: its copy, and whether the desktop file is missing or no regular
/// file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnFile {
    pub path: String,
    pub host: String,
    pub copy: String,
    pub copied: bool,
    pub desktop_missing: bool,
    pub not_regular: bool,
    pub live: bool,
}

/// Without `path` the roots; `kind` `file` lists files too.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FsKind>,
}

/// Names in a host folder, folders first; `parent` is empty at a root.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsListing {
    pub path: String,
    pub parent: String,
    pub truncated: bool,
    pub entries: Vec<FsEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub dir: bool,
}

str_enum! {
    OwnSource {
        Copy = "copy",
        Desktop = "desktop",
    }
}

str_enum! {
    FsKind {
        Dir = "dir",
        File = "file",
    }
}

//! The game library of a host, `GET /api/v1/library`.

use serde::{Deserialize, Serialize};

use super::GameSource;
use crate::ids::Sid;

/// `GET /api/v1/library`: every installed game of this host once, by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameLibrary {
    pub games: Vec<LibraryGame>,
}

/// One installed game. `id` is `steam:<appid>` for a Steam game and the game's id for an own
/// one. `origin`: where an own game was added from; absent for a Steam game, for an entry that
/// does not say it, and from a host before. `size_bytes` and `update` are absent where the host
/// does not know them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryGame {
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub source: LibrarySource,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::unknown::read"
    )]
    pub origin: Option<GameSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::unknown::read"
    )]
    pub update: Option<LibraryUpdate>,
    pub sandboxes: Vec<LibrarySandbox>,
}

/// A sandbox that contains the game. `direct`: a start of it with [`StartRequest::game`] and
/// no surface starts straight into the game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibrarySandbox {
    pub name: Sid,
    pub direct: bool,
}

str_enum! {
    /// Where a game of the library comes from: Steam's libraries, or the own games.
    LibrarySource {
        Steam = "steam",
        Own = "own",
    }
}

str_enum! {
    /// Steam's update of a game: none, one that waits, one that runs.
    LibraryUpdate {
        Current = "current",
        Waiting = "waiting",
        Running = "running",
    }
}

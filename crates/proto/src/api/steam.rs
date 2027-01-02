//! Steam's games of a signed-in sandbox: what its account owns, and the
//! orders to install, update and remove them without a stream.
//!
//! Orders are worked on by a library run: the sandbox's own Steam, started
//! with nobody connected, only while no session of the host runs. It is no
//! entry of `State.sessions`; `State.steam` says that it runs.

use serde::{Deserialize, Serialize};

use super::{LibraryUpdate, is_false};
use crate::ids::Sid;

/// `GET /api/v1/steam/games` and `/steam/art/{appid}`. Without `sandbox` the first one signed in
/// to Steam.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamGamesQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Sid>,
}

/// The games the account of `sandbox` owns, by name. `sandboxes`: every sandbox signed in to
/// Steam, in the config's order; with none of them `sandbox` is null and `games` empty.
/// `place`: where an install goes, never `desktop`. `free_bytes` is the space left there, null
/// when it cannot be read; an install needs the game's `size_bytes` and leaves `spare_bytes`
/// free. `unnamed` counts the licences Steam has not told a name for yet: they are in no list
/// until its next start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SteamGames {
    pub sandbox: Option<Sid>,
    pub sandboxes: Vec<Sid>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub place: SteamPlace,
    pub free_bytes: Option<u64>,
    pub spare_bytes: u64,
    pub games: Vec<SteamGame>,
    pub unnamed: u32,
}

/// One owned game. `size_bytes`: of an installed one as Steam counted it, else what Steam says
/// an install takes (`size_estimated`: without what Proton and tools add); absent where neither
/// is known. `linux`: it has a build for Linux, else it runs through Proton. `place`: where it
/// lies, null while it is not installed as a whole. `removable`: a remove of it is taken, and an
/// update. `updatable`: an update of it is taken; a host before this field leaves it out for a
/// removable one too. `prefix`: this sandbox has a Proton prefix of it, where saves can lie.
/// `art`: `GET /api/v1/steam/art/{appid}` has an upright picture of it, as this sandbox's Steam
/// keeps it.
/// `sandboxes`: those that show the installed game at their next start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SteamGame {
    pub appid: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub size_estimated: bool,
    pub linux: bool,
    pub installed: bool,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub place: Option<SteamPlace>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::unknown::read"
    )]
    pub update: Option<LibraryUpdate>,
    pub removable: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub updatable: bool,
    pub prefix: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub art: bool,
    pub sandboxes: Vec<Sid>,
}

/// `POST /api/v1/steam/orders`. `install` and `remove` name one `appid`; `update` without one
/// orders every installed game that is removable and every waiting one that is updatable. Without
/// `sandbox` the one signed in to Steam, `invalid` while several are. `prefix`, with `remove`
/// only: the sandbox's Proton prefix of the game goes too, and the saves in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamOrderRequest {
    pub action: SteamAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Sid>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub prefix: bool,
}

/// The open and the failed orders, oldest first, and what the library run does. A finished order
/// leaves the list. `sandbox`: the one whose Steam runs, null while none does. `waits`: why no
/// run works on the open orders; null while one does and while none is open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SteamWork {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub run: SteamRun,
    pub sandbox: Option<Sid>,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub waits: Option<SteamWait>,
    pub orders: Vec<SteamOrder>,
}

/// One order: one per app, a later one for the same app takes its place. `done_bytes` of
/// `total_bytes` while Steam loads it; absent where Steam names no size yet. `why`, of a failed
/// one: an English sentence of the catalog. A failed order stays until it is cancelled or the
/// app is ordered again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SteamOrder {
    pub appid: u32,
    pub name: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub action: SteamAction,
    pub sandbox: Sid,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub state: SteamOrderState,
    #[serde(default, skip_serializing_if = "is_false")]
    pub prefix: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

str_enum! {
    /// Where a game lies: podstage's own folder of Steam games on this host, which every sandbox
    /// can show; the own HOME of one sandbox; a library of the desktop's Steam, which podstage
    /// never changes.
    SteamPlace {
        Shared = "shared",
        Sandbox = "sandbox",
        Desktop = "desktop",
    }
}

str_enum! {
    SteamAction {
        Install = "install",
        Update = "update",
        Remove = "remove",
    }
}

str_enum! {
    /// `failed` orders are not worked on again.
    SteamOrderState {
        Waiting = "waiting",
        Running = "running",
        Failed = "failed",
    }
}

str_enum! {
    /// The library run: none, Steam comes up, it works on the orders, it ends.
    SteamRun {
        Off = "off",
        Starting = "starting",
        Running = "running",
        Ending = "ending",
    }
}

str_enum! {
    /// Why open orders wait: a session of this host runs or starts; the desktop's Steam is open;
    /// the sandbox's Steam is open on the desktop; the run comes within moments.
    SteamWait {
        Session = "session",
        DesktopSteam = "desktop_steam",
        SandboxSteam = "sandbox_steam",
        Soon = "soon",
    }
}

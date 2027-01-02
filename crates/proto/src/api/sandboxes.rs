//! Sandboxes: list, add and adopt, settings, rename, delete, sizes, host login,
//! sandbox root, the host's Steam library.

use std::collections::BTreeMap;

use super::is_false;
use super::play::Surface;
use crate::ids::{GameId, Sid};
use crate::session_files::present;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SandboxList {
    pub sandboxes: Vec<Sandbox>,
}

/// A sandbox with its folder (`home_dir`), its Steam login and whether its session runs.
/// `autostart_app`: the Steam app that starts with the session, in place of `autostart_game`;
/// absent without one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sandbox {
    pub name: Sid,
    pub home: String,
    pub home_dir: String,
    pub resolution: String,
    pub dynamic_resolution: bool,
    pub port_base: u16,
    pub apps: Vec<u32>,
    pub preview_interval_s: u32,
    pub extra_mounts: Vec<String>,
    pub library_rw: bool,
    pub steam: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub surface: Surface,
    pub fec_percent: i32,
    pub keyboard_layout: String,
    pub keyboard_variant: String,
    pub disconnect_grace_min: u32,
    pub autostart_game: Option<GameId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart_app: Option<u32>,
    pub hidden_games: Vec<GameId>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub login: LoginState,
    pub running: bool,
}

/// Every setting in one write; name is no reserved name (adoptable, adopt-check). home names an
/// existing folder to adopt (a device caller exactly an AdoptCandidate.path as
/// sandboxes.adoptable lists it); absent settings take their defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxNew {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_resolution: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_base: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apps: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_interval_s: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_mounts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_rw: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<Surface>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fec_percent: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnect_grace_min: Option<u32>,
}

/// Settings to change; absent ones keep their value. `autostart_app`: a Steam app the sandbox
/// shows, which takes the place of its `autostart_game`; null starts none. A list `apps` without
/// the one that is set clears it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_resolution: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_base: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apps: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_interval_s: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_mounts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_rw: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<Surface>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fec_percent: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnect_grace_min: Option<u32>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub autostart_app: Option<Option<u32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxRename {
    pub name: String,
}

/// `delete_data` also deletes the sandbox folder and its overlay writes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxDelete {
    #[serde(default, skip_serializing_if = "is_false")]
    pub delete_data: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SandboxDeleted {
    pub name: Sid,
    pub home: String,
    pub data_deleted: bool,
}

/// Bytes of the sandbox folder and of its overlay writes, none where not measurable; `measured`
/// is when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sizes {
    pub sandbox: Sid,
    pub home: Option<u64>,
    pub overlay: Option<u64>,
    pub measured: u64,
}

/// path: the folder to read. A local caller may name any absolute path, a device caller exactly
/// an AdoptCandidate.path as sandboxes.adoptable lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdoptCheck {
    pub path: String,
}

/// What a folder holds: Steam login, library folder, prefix count, and the sandbox names with
/// leftover vaults or own copies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Adoptable {
    pub path: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub login: LoginState,
    pub library: bool,
    pub prefixes: u32,
    pub leftover_names: Vec<Sid>,
}

/// root is Settings.sandbox_root; folders are the ones directly below it that are no configured
/// sandbox's HOME.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdoptableList {
    pub root: String,
    pub folders: Vec<AdoptCandidate>,
}

/// A folder a device caller may adopt; name is the folder name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdoptCandidate {
    pub name: String,
    pub path: String,
}

/// Answers to closing the desktop Steam. A prepare while a lease of the sandbox waits or its
/// Steam runs answers blocked with sandbox_steam_open without answers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostLoginPrepare {
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_desktop_steam: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_close_desktop_steam: bool,
}

/// The Steam a local caller starts on the host desktop: argv, and env added to the caller's own
/// environment (not a replacement). The caller starts it at once and never after lease_wait_s;
/// lease goes to host_login_finish.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostLoginLaunch {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub lease: String,
    pub lease_wait_s: u32,
}

/// lease: HostLoginLaunch.lease.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostLoginFinish {
    pub lease: String,
}

/// provisioned: the desktop's games were shared into the sandbox; false before the sandbox is
/// bootstrapped and when no library of the desktop Steam could be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostLoginDone {
    pub sandbox: Sid,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub login: LoginState,
    pub provisioned: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeRootMove {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HomeRoot {
    pub path: String,
}

/// The host Steam's installed games, by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SteamLibrary {
    pub apps: Vec<SteamApp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SteamApp {
    pub appid: u32,
    pub name: String,
}

str_enum! {
    LoginState {
        None = "none",
        Bootstrapped = "bootstrapped",
        LoggedIn = "logged_in",
    }
}

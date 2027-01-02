//! Settings, the service status and quit.

use std::collections::BTreeMap;

use super::is_false;
use serde::{Deserialize, Serialize};

/// The settings the Setup page edits. `sandbox_root` is the folder the sandboxes live in, moved
/// by `sandboxes.move_root`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub host: HostSettings,
    pub web: WebSettings,
    pub app: AppSettings,
    pub experimental: BTreeMap<String, bool>,
    pub sandbox_root: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSettings {
    pub name: String,
    pub port_base: u16,
    pub max_sessions: u32,
    pub same_account: bool,
    pub close_desktop_steam: bool,
    pub close_desktop_steam_remote: bool,
    pub mouse_keyboard: bool,
    pub perf_metrics: bool,
    pub session_lan: bool,
    pub guide_hold_ms: u32,
    pub preview_keep_last: bool,
}

/// `lan` none: not decided yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebSettings {
    pub lan: Option<bool>,
    pub port: u16,
    pub access_requests: bool,
}

/// `login_start` is read from and written to the unit and the autostart entry; `menu_entry`
/// from and to the application menu entry, true when it exists and points at this install.
/// `appimage` is the state; `Settings` carries no AppImage path, since no surface needs it.
/// Only a local caller places the file (`settings.appimage_place`): a device never rewrites the
/// service's own unit or the host's menu and autostart entries (F-API-07, T-API-21).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    pub language: String,
    pub game_dirs: Vec<String>,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub tray_load: TrayLoad,
    pub notifications: bool,
    pub build_image: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub login_start: LoginStart,
    pub login_start_offered: bool,
    pub menu_entry: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub appimage: AppImageState,
}

/// Settings to change; web.lan, app.login_start, app.menu_entry and app.game_dirs only from a
/// local caller (local_only otherwise).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostSettingsPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<WebSettingsPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppSettingsPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experimental: Option<BTreeMap<String, bool>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostSettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_base: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_sessions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_account: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_desktop_steam: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_desktop_steam_remote: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_keyboard: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perf_metrics: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_lan: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide_hold_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_keep_last: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebSettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_requests: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_dirs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tray_load: Option<TrayLoad>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_image: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_start: Option<LoginStart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_start_offered: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_entry: Option<bool>,
}

/// The service unit, the LAN listener with its addresses, discovery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub version: String,
    pub unit_installed: bool,
    pub unit_enabled: bool,
    pub unit_active: Option<bool>,
    pub lan: bool,
    pub port: u16,
    pub addresses: Vec<String>,
    pub discovery: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateState>,
}

/// What there is to say of updates by button; absent while there is nothing. `running`: the version
/// the service changes to now. `previous`: the version before, whose file is kept and which
/// `setup.update_back` starts. `failed`: the last change that did not work.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<UpdateFailed>,
}

/// `why`: a catalog sentence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateFailed {
    pub version: String,
    pub why: String,
}

/// `stop_sessions` stops every session first; without it a running session or job refuses.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceQuit {
    #[serde(default, skip_serializing_if = "is_false")]
    pub stop_sessions: bool,
}

/// `path`: the AppImage in `~/Applications`, the file the service restarts from. `left`: the steps
/// the placement could not finish once the file was in place, empty when it finished all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppImagePlaced {
    pub path: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub left: Vec<PlaceLeft>,
}

str_enum! {
    TrayLoad {
        Always = "always",
        Window = "window",
        Off = "off",
    }
}

str_enum! {
    /// `tray`: the unit is enabled and starts at login, the service shows the tray. There is no
    /// window to start at login: the web UI opens through the tray or `podstage open`.
    LoginStart {
        Off = "off",
        Tray = "tray",
    }
}

str_enum! {
    /// `None`: the service does not run from an AppImage. `Outside`: it does, from a file outside
    /// `~/Applications`. `Placed`: the file lies in `~/Applications`.
    AppImageState {
        None = "none",
        Outside = "outside",
        Placed = "placed",
    }
}

str_enum! {
    /// A step of `settings.appimage_place` left undone. `Unit`, `Autostart`, `Menu`: that entry
    /// could not be repointed and still names the old path. `Source`: the old file could not be
    /// removed and still exists.
    PlaceLeft {
        Unit = "unit",
        Autostart = "autostart",
        Menu = "menu",
        Source = "source",
    }
}

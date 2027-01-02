//! The typed model of `podstage.toml`; its rules are in `validate`.
//!
//! Every key has one type. A key the model does not know, or a value of
//! another type (a string `"false"` where a bool belongs), refuses the
//! load with the key's full path; the store does that. A key missing from
//! the file reads as its default.
//!
//! `Serialize` writes the file form (R-CFG-05): the settings tables and
//! the game entries leave out every key at its default, so a later default
//! reaches every install that never changed it; a table left with no key
//! is left out. Always written: `schema`, `app.language`, every key of a
//! sandbox entry (a later default never changes how an existing sandbox
//! runs) and every key without a default. A key the user wrote with its
//! default value is dropped at the next write, except those.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use podstage_proto::{Code, GameId, Sid};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::config::validate;
use crate::error;
use crate::paths::Paths;
use crate::run::Ctx;

use super::folders;

mod forms;

/// One experimental feature: its key in `[experimental]` and the container
/// variable a session start sets to `enabled` while it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Experimental {
    pub key: &'static str,
    pub env: &'static str,
}

/// Every experimental feature. A key not listed here refuses the load.
pub const EXPERIMENTAL: &[Experimental] = &[Experimental {
    key: "hdr",
    env: "PS_HDR",
}];

/// The whole file except `schema`, which the store reads and writes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    #[serde(skip_serializing_if = "is_default")]
    pub host: HostConfig,
    #[serde(skip_serializing_if = "is_default")]
    pub web: WebConfig,
    /// Never left out: `language` is always written.
    pub app: AppConfig,
    /// The enabled keys of [`EXPERIMENTAL`]. The file holds one bool per
    /// key; `false` reads as absent and is not written.
    #[serde(skip_serializing_if = "BTreeSet::is_empty", with = "forms::flags")]
    pub experimental: BTreeSet<String>,
    #[serde(rename = "sandbox", skip_serializing_if = "Vec::is_empty")]
    pub sandboxes: Vec<SandboxConfig>,
    #[serde(rename = "game", skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<RawGame>,
}

/// A settings table: the struct, its `Default` from the values written
/// beside the fields, and a `Serialize` that leaves out every field equal
/// to its default except those listed after `always written:`. The field
/// list exists once, so no field can be forgotten by the writer; a name in
/// the `always` list that is no field does not compile.
macro_rules! settings_table {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $( $(#[$fmeta:meta])* pub $field:ident: $ty:ty = $default:expr, )+
        }
        $( always written: $( $always:ident ),+ ; )?
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct $name {
            $( $(#[$fmeta])* pub $field: $ty, )+
        }

        impl Default for $name {
            fn default() -> Self {
                $name { $( $field: $default, )+ }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                $( $( let _ = &self.$always; )+ )?
                let always: &[&str] = &[ $( $( stringify!($always) ),+ )? ];
                let default = Self::default();
                let mut table = s.serialize_struct(stringify!($name), 0)?;
                $(
                    if self.$field == default.$field && !always.contains(&stringify!($field)) {
                        table.skip_field(stringify!($field))?;
                    } else {
                        table.serialize_field(stringify!($field), &self.$field)?;
                    }
                )+
                table.end()
            }
        }
    };
}

settings_table! {
    /// `[host]`: this host as clients see it, and how sessions run.
    pub struct HostConfig {
        /// The name clients list; None takes the machine's
        /// ([`HostConfig::name_in_use`]) and is never written. No
        /// underscore: Moonlight hides a host whose name has one, without a
        /// message.
        pub name: Option<String> = None,
        /// The head's first port (TCP `port_base` and `port_base - 5`).
        pub port_base: u16 = validate::PORT_BASE_DEFAULT,
        /// Sessions that may run at once; at least 1.
        pub max_sessions: u32 = 3,
        /// Two sessions may run Steam logged into the same account.
        pub same_account: bool = false,
        /// A start of a session with Steam closes the desktop Steam. The
        /// default is what a file without the key means; a new install's
        /// file has it off (`store::fresh`).
        pub close_desktop_steam: bool = true,
        pub close_desktop_steam_remote: bool = false,
        /// The clients' mouse and keyboard reach a session. Off, the
        /// session's streamer drops them (`PS_MOUSE_KEYBOARD`) and passes
        /// gamepads, touch and pen; read at the session's start.
        pub mouse_keyboard: bool = true,
        pub perf_metrics: bool = true,
        /// Sessions of several sandboxes share a LAN of their own, so games
        /// in them find each other. Read at the session's start; without a
        /// second sandbox nothing of it is set up.
        pub session_lan: bool = true,
        /// How long Select is held to press the guide button; 0 to 10000.
        pub guide_hold_ms: u32 = 2000,
        pub preview_keep_last: bool = true,
        /// The folder of this host's own Steam library, absolute or
        /// `~/...`; None for the default place where that one is used
        /// (`steam::shared::place`). Set on the host only.
        pub steam_library: Option<String> = None,
    }
}

impl HostConfig {
    /// The name every reader shows: `name`, else the machine's, made one
    /// Moonlight lists.
    pub fn name_in_use(&self, ctx: &Ctx) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| validate::machine_host_name(&ctx.procs.hostname()))
    }
}

settings_table! {
    /// `[web]`: the TCP listener: on loopback for the local web session,
    /// on the LAN address for devices while LAN access is on.
    pub struct WebConfig {
        /// LAN access; None while not decided yet.
        pub lan: Option<bool> = None,
        /// 1024 or above, outside every sandbox's port block.
        pub port: u16 = 47800,
        pub access_requests: bool = true,
    }
}

settings_table! {
    /// `[app]`: the surfaces and where things live on this host.
    pub struct AppConfig {
        pub language: Language = Language::Auto,
        /// Folder of the sandbox HOMEs: empty for `<data dir>/homes`,
        /// absolute, `~` or `~/...`. Changed only by the root move, which
        /// moves the sandboxes too.
        pub sandbox_root: String = String::new(),
        /// Folders the game scan looks through: absolute, `~` or `~/...`.
        pub game_dirs: Vec<String> = Vec::new(),
        pub tray_load: TrayLoad = TrayLoad::Always,
        /// The tray tells what happens (a device asking, a stream, a
        /// failed check) on its own.
        pub notifications: bool = true,
        /// The service builds the session image by itself after an update
        /// (`podman::renew::due`).
        pub build_image: bool = true,
        /// The one-time question about starting at login was answered.
        pub login_start_offered: bool = false,
    }
    always written: language;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    En,
    De,
}

impl Language {
    /// The language of what this PC itself shows, its surface in the stream
    /// included: `auto` is `pc`, the environment's.
    pub fn on(self, pc: &str) -> &str {
        match self {
            Language::Auto => pc,
            Language::En => "en",
            Language::De => "de",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrayLoad {
    #[default]
    Always,
    Window,
    Off,
}

/// What a session shows: Steam's Big Picture, or podstage's own surface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    #[default]
    Bigpicture,
    Podstage,
}

/// One `[[sandbox]]` entry. `name` and `port_base` have no default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxConfig {
    #[serde(deserialize_with = "sandbox_name")]
    pub name: Sid,
    /// The HOME: empty for `<sandbox root>/<name>`, one folder name for
    /// `<sandbox root>/<home>`, an absolute path, `~` or `~/...`.
    #[serde(default)]
    pub home: String,
    /// A preset, `WxH@R`, or `ask` (chosen at start, never dynamic).
    #[serde(default = "default_resolution")]
    pub resolution: String,
    #[serde(default = "yes")]
    pub dynamic_resolution: bool,
    /// The base of the sandbox's stream port block.
    pub port_base: u16,
    /// Steam app ids provisioned into the sandbox.
    #[serde(default)]
    pub apps: Vec<u32>,
    #[serde(default = "ten")]
    pub preview_interval_s: u32,
    /// `/path` mounts read-only as an overlay, `/path:rw` writable.
    #[serde(default)]
    pub extra_mounts: Vec<String>,
    #[serde(default)]
    pub library_rw: bool,
    #[serde(default = "yes")]
    pub steam: bool,
    #[serde(default)]
    pub surface: Surface,
    /// `""` in the file for none.
    #[serde(default, with = "forms::optional_game")]
    pub autostart_game: Option<GameId>,
    /// The Steam app that starts with the session, in place of
    /// `autostart_game`; not in the file without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart_app: Option<u32>,
    #[serde(default)]
    pub hidden_games: Vec<GameId>,
    /// -1 leaves the stream's own default.
    #[serde(default = "minus_one")]
    pub fec_percent: i32,
    #[serde(default)]
    pub keyboard_layout: String,
    #[serde(default)]
    pub keyboard_variant: String,
    #[serde(default = "ten")]
    pub disconnect_grace_min: u32,
}

impl SandboxConfig {
    /// A sandbox with every other key at its default; equal to the entry
    /// a file with only `name` and `port_base` reads as.
    pub fn new(name: Sid, port_base: u16) -> SandboxConfig {
        SandboxConfig {
            name,
            home: String::new(),
            resolution: default_resolution(),
            dynamic_resolution: yes(),
            port_base,
            apps: Vec::new(),
            preview_interval_s: ten(),
            extra_mounts: Vec::new(),
            library_rw: false,
            steam: yes(),
            surface: Surface::default(),
            autostart_game: None,
            autostart_app: None,
            hidden_games: Vec::new(),
            fec_percent: minus_one(),
            keyboard_layout: String::new(),
            keyboard_variant: String::new(),
            disconnect_grace_min: ten(),
        }
    }

    /// Whether the sandbox shows game `id`: its `hidden_games` does not
    /// name it.
    pub fn shows(&self, id: &GameId) -> bool {
        !self.hidden_games.contains(id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameKind {
    /// A Windows program Steam runs through a compat tool.
    Proton,
    /// A Linux program or script.
    Native,
    /// A Windows program `umu-run` starts.
    Umu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrefixMode {
    /// No Wine prefix (native games).
    None,
    /// The desktop's prefix, used in place.
    Desktop,
    /// One prefix per sandbox.
    Parallel,
    /// One prefix for every sandbox, under the data dir.
    Shared,
}

/// The mode a game in the desktop's prefix returns to when it leaves it
/// (0.10's `prefix_per_sandbox`). A save leaves desktop only toward it:
/// the other mode moves prefixes, which only the switch does with its
/// journal and carry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrefixBase {
    Parallel,
    /// 0.10's default (`prefix_per_sandbox` false), and the base of a game
    /// added as desktop.
    #[default]
    Shared,
}

impl PrefixBase {
    pub fn mode(self) -> PrefixMode {
        match self {
            PrefixBase::Parallel => PrefixMode::Parallel,
            PrefixBase::Shared => PrefixMode::Shared,
        }
    }
}

/// One `[[game]]` entry as stored. `games::model` turns it into the typed
/// game (placeholders resolved, the game rules applied). `id`, `name`,
/// `kind`, `target` and `prefix_mode` have no default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawGame {
    pub id: GameId,
    pub name: String,
    pub kind: GameKind,
    pub target: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub args: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub workdir: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub compat_tool: String,
    pub prefix_mode: PrefixMode,
    #[serde(default, skip_serializing_if = "is_default")]
    pub prefix_path: String,
    /// Read only while `prefix_mode` is desktop; the save that enters
    /// desktop sets it to the mode the game leaves. Not settable through
    /// the API (R-GAM-05).
    #[serde(default, skip_serializing_if = "is_default")]
    pub prefix_base: PrefixBase,
    #[serde(default, skip_serializing_if = "is_default")]
    pub mounts: Vec<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub art: Art,
    /// A pattern searched in host command lines before a start.
    #[serde(default, skip_serializing_if = "is_default")]
    pub host_lock: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub saves: Vec<SavePair>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub own_files: Vec<String>,
    /// The appid of the desktop shortcut the game was taken over from; 0
    /// for none.
    #[serde(default, skip_serializing_if = "is_default")]
    pub desktop_appid: u32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub source: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub source_ref: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub proton_drift_ok: bool,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub save_sync: bool,
}

/// Pictures of a game, one file per slot; empty for none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Art {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub grid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub wide: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hero: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub logo: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
}

/// One save folder synced between the host and the session; `sandbox`
/// empty derives the session path from `host`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavePair {
    pub host: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sandbox: String,
}

/// The resolution of a sandbox that chooses it at each start.
pub const ASK: &str = "ask";

impl Config {
    /// Settles what one key decides for another: a sandbox that asks for
    /// its resolution at start is never dynamic (R-CFG-08).
    pub(super) fn settle(&mut self) {
        for s in &mut self.sandboxes {
            if s.resolution == ASK {
                s.dynamic_resolution = false;
            }
        }
    }

    /// The folder of the sandbox HOMEs: `app.sandbox_root` with its `~`
    /// form expanded, or `<data dir>/homes` while it is empty.
    /// `Code::Invalid` for a `~` form while no home is known.
    pub fn sandbox_root(&self, paths: &Paths) -> error::Result<PathBuf> {
        if self.app.sandbox_root.is_empty() {
            Ok(paths.default_sandbox_root())
        } else {
            paths.expand_home(&self.app.sandbox_root)
        }
    }

    /// `app.game_dirs` with their `~` forms expanded, in order.
    /// `Code::Invalid` for a `~` form while no home is known.
    pub fn game_dirs(&self, paths: &Paths) -> error::Result<Vec<PathBuf>> {
        self.app
            .game_dirs
            .iter()
            .map(|dir| paths.expand_home(dir))
            .collect()
    }

    /// `host.steam_library` with its `~` form expanded, None while it is
    /// not set. `Code::Invalid` for a `~` form while no home is known.
    pub fn steam_library(&self, paths: &Paths) -> error::Result<Option<PathBuf>> {
        let set = self.host.steam_library.as_deref();
        set.map(|dir| paths.expand_home(dir)).transpose()
    }

    /// The HOME of `sandbox`: an absolute `home` as it is, a `~` form
    /// expanded, else `<sandbox root>/<home or name>`. [`Config::validate`]
    /// refuses every other shape of `home` (a relative path would resolve
    /// against the folder each process starts in). `Code::Invalid` for a
    /// `~` form, here or in the root, while no home is known.
    ///
    /// `Code::Invalid` too, with `fields`, for a HOME
    /// [`folders::home_problem`] refuses: a file with one does not load
    /// ([`Config::validate_for`]); a config built in memory meets the rule
    /// here. Every user of a HOME asks here: delete, root move,
    /// provisioning and the session's bind mount would otherwise act on
    /// the host home or on podstage's own data. The keys are those of
    /// [`Config::home_keys`].
    pub fn home_dir(&self, paths: &Paths, sandbox: &SandboxConfig) -> error::Result<PathBuf> {
        let home = self.home_path(paths, sandbox)?;
        match folders::home_problem(paths, &home) {
            None => Ok(home),
            Some(message) => {
                let fields: serde_json::Map<String, serde_json::Value> = self
                    .home_keys(sandbox)
                    .into_iter()
                    .map(|key| (key, message.into()))
                    .collect();
                Err(error::Error::new(
                    Code::Invalid,
                    format!("the HOME of sandbox {}: {message}", sandbox.name),
                )
                .with("fields", fields))
            }
        }
    }

    /// [`Config::home_dir`] without the folder rule: for the rule itself.
    pub(super) fn home_path(
        &self,
        paths: &Paths,
        sandbox: &SandboxConfig,
    ) -> error::Result<PathBuf> {
        if sandbox.home.starts_with('/') || sandbox.home.starts_with('~') {
            return paths.expand_home(&sandbox.home);
        }
        let folder = match sandbox.home.as_str() {
            "" => sandbox.name.as_str(),
            home => home,
        };
        Ok(self.sandbox_root(paths)?.join(folder))
    }

    /// The keys that decide the HOME of `sandbox`: its `home` when it sets
    /// one, else its `name` and `app.sandbox_root`. Entry `i` of this
    /// config is `sandbox[i]`; an entry not in it is named by the request
    /// fields (`home`, `name`).
    pub fn home_keys(&self, sandbox: &SandboxConfig) -> Vec<String> {
        let entry = self
            .sandboxes
            .iter()
            .position(|s| s.name == sandbox.name)
            .map_or_else(String::new, |i| format!("sandbox[{i}]."));
        if sandbox.home.is_empty() {
            vec![format!("{entry}name"), "app.sandbox_root".to_owned()]
        } else {
            vec![format!("{entry}home")]
        }
    }

    /// `{variable: "enabled"}` for every enabled experimental feature.
    pub fn experimental_env(&self) -> BTreeMap<String, String> {
        EXPERIMENTAL
            .iter()
            .filter(|e| self.experimental.contains(e.key))
            .map(|e| (e.env.to_owned(), "enabled".to_owned()))
            .collect()
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn is_true(value: &bool) -> bool {
    *value
}

fn yes() -> bool {
    true
}

fn ten() -> u32 {
    10
}

fn minus_one() -> i32 {
    -1
}

fn default_resolution() -> String {
    "deck".to_owned()
}

/// A sandbox name as a user may type it: `Sid::parse`, which refuses
/// `_runtime` (Sid's own `Deserialize` takes it for state files).
fn sandbox_name<'de, D: Deserializer<'de>>(d: D) -> Result<Sid, D::Error> {
    let name = String::deserialize(d)?;
    Sid::parse(&name).map_err(serde::de::Error::custom)
}

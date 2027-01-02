//! The settings every surface edits: `[host]`, `[web]`, `[app]` and
//! `[experimental]`, and where the sandboxes live.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::api::{AppImageState, LoginStart};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::auth::requests;
use crate::config::{self, Config, EXPERIMENTAL, HostConfig, Language, TrayLoad, WebConfig};
use crate::error::{Error, Result};
use crate::fsx;
use crate::games::model::Roots;
use crate::paths::Paths;
use crate::podman::ports::{self, Port, Proto};
use crate::run::{Caller, Ctx};
use crate::saves::candidates::home_relative;

// Login start, menu entry, AppImage: read from and written to the disk.
mod desktop;
pub use desktop::{appimage_check, appimage_place};

// The folder of this host's own Steam library.
mod library;
pub use library::{set_steam_library, steam_library};

// The service: its unit and its quit.
mod service;
pub use service::{UnitStatus, quit, unit_status};

// The tray's reads and its browser open.
mod tray;
pub use tray::{Opened, TrayView, open_browser, tray_view};

/// The settings as they are. No `Serialize`, on purpose: `host` and `web`
/// serialize in the file form, which leaves out every value at its
/// default, so nothing may serialize them for an answer. A route maps the
/// fields one by one.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub host: HostConfig,
    /// `host.name`, else the machine's name.
    pub host_name: String,
    pub web: WebConfig,
    pub app: AppSettings,
    /// Every key of `config::EXPERIMENTAL`, enabled or not.
    pub experimental: BTreeMap<String, bool>,
    /// Where the sandbox HOMEs live, resolved (`~` expanded). Changed only
    /// by the root move, never by [`patch`].
    pub sandbox_root: PathBuf,
}

/// `[app]` without the sandbox root; `game_dirs` as written, `~` kept.
#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub language: Language,
    pub game_dirs: Vec<String>,
    pub tray_load: TrayLoad,
    pub notifications: bool,
    pub build_image: bool,
    pub login_start_offered: bool,
    /// From the unit and the autostart entry, read for every answer.
    pub login_start: LoginStart,
    /// The menu entry exists and starts this install.
    pub menu_entry: bool,
    pub appimage: AppImageState,
}

/// A change: every field that is set replaces the value; `experimental`
/// changes the keys it names.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsPatch {
    pub host: HostPatch,
    pub web: WebPatch,
    pub app: AppPatch,
    pub experimental: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostPatch {
    pub name: Option<String>,
    pub port_base: Option<u16>,
    pub max_sessions: Option<u32>,
    pub same_account: Option<bool>,
    pub close_desktop_steam: Option<bool>,
    pub close_desktop_steam_remote: Option<bool>,
    pub mouse_keyboard: Option<bool>,
    pub perf_metrics: Option<bool>,
    pub session_lan: Option<bool>,
    pub guide_hold_ms: Option<u32>,
    pub preview_keep_last: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebPatch {
    pub lan: Option<bool>,
    pub port: Option<u16>,
    pub access_requests: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppPatch {
    pub language: Option<Language>,
    pub game_dirs: Option<Vec<String>>,
    pub tray_load: Option<TrayLoad>,
    pub notifications: Option<bool>,
    pub build_image: Option<bool>,
    pub login_start_offered: Option<bool>,
    pub login_start: Option<LoginStart>,
    pub menu_entry: Option<bool>,
}

/// The settings of the config file as it is now, with login start, the
/// menu entry and the AppImage state read from the disk. Every caller may
/// read them. `Code::Invalid` when `app.sandbox_root` is a `~` form and no
/// home is known.
pub fn get(ctx: &Ctx, _caller: Caller) -> Result<Settings> {
    let mut settings = config::load(ctx).and_then(|cfg| of(ctx, &cfg))?;
    desktop::fill(ctx, &mut settings.app)?;
    Ok(settings)
}

/// Applies `patch` through `config::update` and answers the settings as
/// written. Refused with `Code::Invalid` and `fields`, nothing written:
/// a game dir the list did not hold that is or lies in a dot folder
/// (resolved where it exists, `~` expanded; one already listed stays),
/// and whatever `Config::validate` refuses (ranges, folder forms, unknown
/// experimental keys, a host name with an underscore, `web.port` in a
/// port block). `game_dirs` replaces the list, duplicates dropped in
/// order; `experimental` changes only the keys it names. A changed
/// `web.port` that another program holds is `Code::PortBusy`, nothing
/// written ([`web_port_free`]).
///
/// A change that names `web.access_requests` runs under the auth store
/// lock ([`switch_on`], [`switch_off`]).
///
/// The patch fields only a local caller sends, in the order of
/// `desktop::Local`: the `local_only` lists of the contract's
/// `WebSettingsPatch` and `AppSettingsPatch`, as `<object>.<field>`. A
/// test holds the two equal: a field listed in one only is refused by the
/// service but shown to a device by the page, or the reverse.
pub const LOCAL_FIELDS: [&str; 4] = [
    "web.lan",
    "app.game_dirs",
    "app.login_start",
    "app.menu_entry",
];

/// `web.lan`, `app.game_dirs`, `app.login_start` and `app.menu_entry` from
/// a device are `Code::LocalOnly`, nothing written: the game folders are
/// host paths that bound what a device's game edits and the file browser
/// reach. From a local caller the unit fields go
/// to the unit and the entries once the config is written; a failed unit
/// write is `Code::UnitFailed` and puts the patch back (see
/// `desktop::Local::apply`).
pub fn patch(ctx: &Ctx, caller: Caller, patch: SettingsPatch) -> Result<Settings> {
    patch_serving(ctx, caller, patch, None)
}

/// [`patch`] from the process that serves the web UI on TCP port
/// `serving`. A `web.port` moved to that port is not probed: the service
/// holds it itself, and the probe would refuse the one repair of a config
/// whose port differs from the served one (a hand edit, a fallback after a
/// lost bind, `serve --port`).
pub fn patch_serving(
    ctx: &Ctx,
    caller: Caller,
    patch: SettingsPatch,
    serving: Option<u16>,
) -> Result<Settings> {
    let local = desktop::Local::of(&patch);
    local.refuse_device(&caller)?;
    let (mut settings, undo) = match patch.web.access_requests {
        None => write(ctx, &local, patch, serving),
        Some(true) => switch_on(ctx, &local, patch, serving),
        Some(false) => switch_off(ctx, &local, patch, serving),
    }?;
    local.apply(ctx, undo)?;
    desktop::fill(ctx, &mut settings.app)?;
    Ok(settings)
}

/// Adds `dir`, absolute or `~/...`, to `app.game_dirs`: stored resolved,
/// as `~/...` inside the home, once. A dot folder is refused as by
/// [`patch`], a device with `Code::LocalOnly` before anything is read.
/// The list is read and written in one update: a list read before it
/// drops a change made in between, silently.
pub fn add_game_dir(ctx: &Ctx, caller: Caller, dir: &str) -> Result<()> {
    super::local_only(&caller, "a change of the game folders")?;
    let dir = stored_dir(ctx, dir)?;
    config::update(ctx, |cfg| {
        let mut list = cfg.app.game_dirs.clone();
        list.push(dir);
        set_game_dirs(&ctx.paths, cfg, list)
    })
}

/// Removes `dir`, named as [`add_game_dir`] takes it, in one update;
/// `Code::NotFound` when the list does not hold it, `Code::LocalOnly` for
/// a device.
pub fn remove_game_dir(ctx: &Ctx, caller: Caller, dir: &str) -> Result<()> {
    super::local_only(&caller, "a change of the game folders")?;
    let dir = stored_dir(ctx, dir)?;
    config::update(ctx, |cfg| {
        let mut list = cfg.app.game_dirs.clone();
        if !list.contains(&dir) {
            return Err(Error::new(
                Code::NotFound,
                format!("{dir} is not in the list"),
            ));
        }
        list.retain(|d| d != &dir);
        set_game_dirs(&ctx.paths, cfg, list)
    })
}

/// The form of `dir` the list stores.
fn stored_dir(ctx: &Ctx, dir: &str) -> Result<String> {
    let roots = Roots::resolve(&ctx.paths);
    let path = PathBuf::from(roots.expand(dir)?);
    if !path.is_absolute() {
        return Err(config::field("dir", "an absolute path or ~/..."));
    }
    Ok(home_relative(&roots, &fsx::canonicalize_lax(&path)))
}

fn set_game_dirs(paths: &Paths, cfg: &mut Config, list: Vec<String>) -> Result<()> {
    let patch = SettingsPatch {
        app: AppPatch {
            game_dirs: Some(list),
            ..AppPatch::default()
        },
        ..SettingsPatch::default()
    };
    apply(paths, cfg, patch)
}

const HINTS_SCHEMA: u32 = 1;

/// `state/hints.json` (`Paths::hints_file`). `schema` is read first by value: a file of another
/// schema counts as no dismissal, so the hint shows again rather than
/// being hidden by a layout this program does not know.
#[derive(Debug, Serialize, Deserialize)]
struct Hints {
    schema: u32,
    old_config_dismissed: bool,
}

/// True while the config file of 0.10 and older exists and the hint of it
/// was not dismissed: every surface then says that this version starts
/// with its own empty settings and where the migration guide is. Only the
/// existence of the old file is looked at (`config::old_config_present`),
/// its content never. A state file that cannot be read or does not parse
/// is no dismissal and reads as "not dismissed" without a log line: the
/// hint is advice, showing it twice costs less than hiding it for good by a
/// damaged file, and a poll of the state calls this every few seconds.
/// [`dismiss_hint`] replaces the file and logs once that it did not parse.
pub fn hint(ctx: &Ctx, _caller: Caller) -> Result<bool> {
    if !config::old_config_present(ctx) || holds_settings(ctx) {
        return Ok(false);
    }
    match fsx::read_json_strict::<Hints>(&ctx.paths.hints_file()) {
        Ok(Some(h)) => Ok(!(h.schema == HINTS_SCHEMA && h.old_config_dismissed)),
        Ok(None) => Ok(true),
        Err(_) => Ok(true),
    }
}

/// `podstage.toml` holds a sandbox or a game: the settings were carried
/// or set up again. False for a file that does not load.
fn holds_settings(ctx: &Ctx) -> bool {
    config::load(ctx).is_ok_and(|c| !c.sandboxes.is_empty() || !c.games.is_empty())
}

/// Hides the hint for good. Written through `fsx::write_atomic`, also
/// while no old config exists (a later one then stays hidden) and again
/// when it is dismissed already. Every caller may dismiss it. A file that
/// is there and does not parse is replaced and logged once.
pub fn dismiss_hint(ctx: &Ctx, _caller: Caller) -> Result<()> {
    if let Err(e) = fsx::read_json_strict::<Hints>(&ctx.paths.hints_file()) {
        log::warn!("the hints file did not parse and is replaced: {e}");
    }
    let hints = Hints {
        schema: HINTS_SCHEMA,
        old_config_dismissed: true,
    };
    let bytes = serde_json::to_vec_pretty(&hints)
        .map_err(|e| Error::new(Code::Internal, format!("cannot write the hints: {e}")))?;
    fsx::write_atomic(&ctx.paths.hints_file(), &bytes)
}

/// The settings as written, and what a put-back of the local fields needs.
type Written = (Settings, Option<desktop::Undo>);

fn write(
    ctx: &Ctx,
    local: &desktop::Local,
    patch: SettingsPatch,
    serving: Option<u16>,
) -> Result<Written> {
    config::update(ctx, |cfg| patched(ctx, local, cfg, patch, serving))
}

/// `patch` on `cfg` inside an update, and the answer (`serving` as
/// [`patch_serving`] takes it); with a local field
/// also what a put-back needs, read here under the same lock and before
/// anything is written. A config read outside the lock could be older
/// than the one the patch changes, and the put-back would revert another
/// writer's change, silently.
fn patched(
    ctx: &Ctx,
    local: &desktop::Local,
    cfg: &mut Config,
    patch: SettingsPatch,
    serving: Option<u16>,
) -> Result<Written> {
    let undo = local.undo(ctx, cfg)?;
    let moved = patch.web.port.filter(|p| *p != cfg.web.port);
    apply(&ctx.paths, cfg, patch)?;
    if let Some(port) = moved {
        // After the values: a port the rules refuse answers `invalid`.
        cfg.validate_for(&ctx.paths)?;
        if Some(port) != serving {
            web_port_free(ctx, port)?;
        }
    }
    // Answered inside the update: a refusal here writes nothing.
    let settings = of(ctx, cfg)?;
    Ok((settings, undo.map(|u| u.patched(cfg))))
}

/// A `web.port` a patch moves to must bind now: the TCP listener follows
/// the config without a restart, and a port another program holds leaves
/// the web UI on the bind served before until the config changes again,
/// and makes the next start refuse with `port_busy`. Probed on every
/// address with no listen through `ctx.procs`, as the doctor probes the
/// web port ([`ports::probe_on`]): a test table answers in place of a real
/// bind. Held is `Code::PortBusy` with `port` and `proto`, nothing
/// written. The probe judges this moment: a port taken between it and the
/// rebind is the rebind's to fall back from. A probe that cannot make a
/// socket passes with a log line; the bind then tells.
fn web_port_free(ctx: &Ctx, port: u16) -> Result<()> {
    let tcp = [Port {
        proto: Proto::Tcp,
        port,
    }];
    match ports::probe_on(&*ctx.procs, &tcp, Duration::ZERO) {
        Ok(()) => Ok(()),
        Err(e) if e.code == Code::PortBusy => Err(Error::new(
            Code::PortBusy,
            format!("TCP port {port} is in use; the web UI stays on the port it has"),
        )
        .with("port", port)
        .with("proto", Proto::Tcp.as_str())),
        Err(e) => {
            log::warn!("web.port {port} not probed: {}", e.detail);
            Ok(())
        }
    }
}

/// The switch-on is the gate for the requests filed before a switch-off.
/// Under the store lock: when the stored switch is off, every pending
/// request is denied before the config is written. A busy lock or a
/// failed deny refuses the patch with that error and writes nothing, so
/// the owner sees that the switch did not turn on.
///
/// The switch is written by a settings patch under the store lock, by a
/// switch-off whose store lock could not be taken without it, and by
/// hand. So the closure checks under the config lock what the read under
/// the store lock found: on there and off now means a switch-off came in
/// between and nothing was denied for it. The patch is then refused with
/// `busy` and writes nothing; nothing of `auth` runs under the config
/// lock, so the deny cannot be made up there. A switch-on made outside a
/// settings patch (a hand edit, a deleted line or file: the default is
/// on) denies nothing; it defeats the gate only after a switch-off whose
/// deny failed or that was itself a hand edit.
///
/// A patch whose other keys are refused after the deny writes nothing,
/// and the denied requests stay denied: a request pending while the
/// switch is off is a leftover of a failed deny.
fn switch_on(
    ctx: &Ctx,
    local: &desktop::Local,
    patch: SettingsPatch,
    serving: Option<u16>,
) -> Result<Written> {
    let held = requests::hold(ctx)?;
    let was_on = config::load(ctx)?.web.access_requests;
    if !was_on {
        held.deny_all(ctx)?;
    }
    config::update(ctx, |cfg| {
        if was_on && !cfg.web.access_requests {
            return Err(Error::new(
                Code::Busy,
                "access requests were switched off meanwhile; switch them on again",
            ));
        }
        patched(ctx, local, cfg, patch, serving)
    })
}

/// The switch must always be able to go off. Under the store lock the
/// config is written, then every pending request is denied, also when
/// the switch was off already (a retry the owner can trigger). A failed
/// deny is logged and the patch stands; so is a store lock that cannot
/// be taken, and the config is written without it. Both are safe: the
/// next switch-on denies what still waits and is refused when it cannot.
/// A patch whose other keys are refused writes nothing and denies
/// nothing.
fn switch_off(
    ctx: &Ctx,
    local: &desktop::Local,
    patch: SettingsPatch,
    serving: Option<u16>,
) -> Result<Written> {
    let held = requests::hold(ctx);
    if let Err(e) = &held {
        log::warn!("access requests switched off without the auth store lock: {e}");
    }
    let settings = write(ctx, local, patch, serving)?;
    if let Ok(held) = &held
        && let Err(e) = held.deny_all(ctx)
    {
        log::warn!("access requests switched off, the pending ones not denied: {e}");
    }
    Ok(settings)
}

fn of(ctx: &Ctx, cfg: &Config) -> Result<Settings> {
    Ok(Settings {
        host: cfg.host.clone(),
        host_name: cfg.host.name_in_use(ctx),
        web: cfg.web.clone(),
        app: AppSettings {
            language: cfg.app.language,
            game_dirs: cfg.app.game_dirs.clone(),
            tray_load: cfg.app.tray_load,
            notifications: cfg.app.notifications,
            build_image: cfg.app.build_image,
            login_start_offered: cfg.app.login_start_offered,
            // Not in the config: `desktop::fill` reads them before any
            // answer leaves.
            login_start: LoginStart::Off,
            menu_entry: false,
            appimage: AppImageState::None,
        },
        experimental: EXPERIMENTAL
            .iter()
            .map(|e| (e.key.to_owned(), cfg.experimental.contains(e.key)))
            .collect(),
        sandbox_root: cfg.sandbox_root(&ctx.paths)?,
    })
}

fn apply(paths: &Paths, cfg: &mut Config, patch: SettingsPatch) -> Result<()> {
    let SettingsPatch {
        host,
        web,
        app,
        experimental,
    } = patch;
    if let Some(dirs) = app.game_dirs {
        if let Some(k) = dirs
            .iter()
            .position(|d| !cfg.app.game_dirs.contains(d) && in_dot_folder(paths, d))
        {
            let key = format!("app.game_dirs[{k}]");
            let mut fields = Map::new();
            fields.insert(key.clone(), Value::String(HIDDEN.to_owned()));
            return Err(Error::new(Code::Invalid, format!("{key}: {HIDDEN}"))
                .with("fields", Value::Object(fields)));
        }
        let mut seen = BTreeSet::new();
        cfg.app.game_dirs = dirs
            .into_iter()
            .filter(|d| seen.insert(d.clone()))
            .collect();
    }
    let h = &mut cfg.host;
    // Empty asks for the machine's name: the key leaves the file.
    if let Some(name) = host.name {
        h.name = Some(name).filter(|n| !n.is_empty());
    }
    set(&mut h.port_base, host.port_base);
    set(&mut h.max_sessions, host.max_sessions);
    set(&mut h.same_account, host.same_account);
    set(&mut h.close_desktop_steam, host.close_desktop_steam);
    set(
        &mut h.close_desktop_steam_remote,
        host.close_desktop_steam_remote,
    );
    set(&mut h.mouse_keyboard, host.mouse_keyboard);
    set(&mut h.perf_metrics, host.perf_metrics);
    set(&mut h.session_lan, host.session_lan);
    set(&mut h.guide_hold_ms, host.guide_hold_ms);
    set(&mut h.preview_keep_last, host.preview_keep_last);
    set(&mut cfg.web.lan, web.lan.map(Some));
    set(&mut cfg.web.port, web.port);
    set(&mut cfg.web.access_requests, web.access_requests);
    set(&mut cfg.app.language, app.language);
    set(&mut cfg.app.tray_load, app.tray_load);
    set(&mut cfg.app.notifications, app.notifications);
    set(&mut cfg.app.build_image, app.build_image);
    set(&mut cfg.app.login_start_offered, app.login_start_offered);
    // An unknown key goes in whatever its value, so the validation of the
    // update refuses it with every other problem; removed, a `false` for
    // it would pass without a word.
    for (key, on) in experimental {
        let known = EXPERIMENTAL.iter().any(|e| e.key == key);
        if on || !known {
            cfg.experimental.insert(key);
        } else {
            cfg.experimental.remove(&key);
        }
    }
    Ok(())
}

fn set<T>(field: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *field = value;
    }
}

const HIDDEN: &str = "is or lies in a hidden folder";

/// True when `dir` is or lies in a folder whose name starts with a dot,
/// as written (below `~/` for a home form) and, where it exists, resolved
/// with `~` expanded: a link into a dot folder is in it. Such a folder is
/// never a listable root of the game file browser.
fn in_dot_folder(paths: &Paths, dir: &str) -> bool {
    let dotted = |p: &Path| {
        p.components()
            .any(|c| matches!(c, Component::Normal(n) if n.as_encoded_bytes().starts_with(b".")))
    };
    let written = Path::new(dir.strip_prefix("~/").unwrap_or(dir));
    if dotted(written) {
        return true;
    }
    paths
        .expand_home(dir)
        .ok()
        .filter(|p| p.is_absolute())
        .and_then(|p| fs::canonicalize(p).ok())
        .is_some_and(|real| dotted(&real))
}

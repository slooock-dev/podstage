//! Sandboxes for the CLI and the service: complete rows, add and
//! adoption, settings, rename, delete, overlay clear, sizes, the root
//! move, provisioning of one app and the host login. The rules live in
//! `sandbox`; this maps the requests of the contract onto it and adds the
//! caller rules: a device may adopt only a folder [`adoptable`] lists, by
//! the same string, and never reaches the host login. What a session
//! mounts from the host changes only from a local caller: a device that
//! sets `extra_mounts` or `library_rw` (the host libraries plain rw in
//! place of overlay lowerdirs) or moves the sandbox root is refused
//! `local_only` before anything is read or written; it still reads all
//! three.

use std::path::{Path, PathBuf};

use podstage_proto::api::{
    AdoptCheck, Adoptable, AdoptableList, Empty, HomeRoot, HomeRootMove, HostLoginDone,
    HostLoginFinish, HostLoginLaunch, HostLoginPrepare, Sandbox, SandboxDelete, SandboxDeleted,
    SandboxList, SandboxNew, SandboxPatch, SandboxRename, Sizes, SteamApp, SteamLibrary,
};
use podstage_proto::{Blocker, Code, Sid};

use crate::config::{self, Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::podman::calls;
use crate::run::{Caller, Ctx, Progress, Silent};
use crate::sandbox::{self, adopt, hostlogin, hostlogin_run, provision as prov, sizes};
use crate::session::way;
use crate::steam::{libraries, orders};

/// Every sandbox as a complete row: its settings, its folder, its Steam
/// login and whether its session runs. Reads only; nothing is created.
/// `running` is podman's answer; when podman does not answer, every row
/// reads not running and the log says so (a guard never decides on this
/// value, it asks `sandbox::require_stopped`). A loaded config holds no
/// HOME the folder rule refuses: the load refuses the file.
pub fn list(ctx: &Ctx, _caller: Caller) -> Result<SandboxList> {
    let cfg = config::load(ctx)?;
    let live = live(ctx);
    let sandboxes = cfg
        .sandboxes
        .iter()
        .map(|sc| row(ctx, &cfg, sc, &live))
        .collect::<Result<_>>()?;
    Ok(SandboxList { sandboxes })
}

/// Adds a sandbox (`sandbox::add`); `home` adopts an existing folder. A
/// device caller may name only a path [`adoptable`] lists, by string
/// equality, else `Code::Forbidden` with `path`, and neither an
/// `extra_mounts` entry nor `library_rw` true (`Code::LocalOnly`; the
/// defaults, an empty list and false, pass).
pub fn add(ctx: &Ctx, caller: Caller, req: SandboxNew) -> Result<Sandbox> {
    if req.extra_mounts.as_ref().is_some_and(|m| !m.is_empty()) {
        mounts_local(&caller)?;
    }
    if req.library_rw == Some(true) {
        library_local(&caller)?;
    }
    if let Some(home) = &req.home {
        device_reach(ctx, &caller, home)?;
    }
    let entry = sandbox::add(ctx, &req)?;
    let cfg = config::load(ctx)?;
    row(ctx, &cfg, &entry, &[])
}

/// The folders a device may adopt: directly below the sandbox root, no
/// configured sandbox's HOME. Every caller may read it.
pub fn adoptable(ctx: &Ctx, _caller: Caller) -> Result<AdoptableList> {
    adopt::candidates(ctx)
}

/// What the folder `req.path` holds (`sandbox::adopt::check`). A local
/// caller names any absolute path, a device caller only one [`adoptable`]
/// lists, by string equality, else `Code::Forbidden` with `path`.
pub fn adopt_check(ctx: &Ctx, caller: Caller, req: AdoptCheck) -> Result<Adoptable> {
    device_reach(ctx, &caller, &req.path)?;
    adopt::check(ctx, Path::new(&req.path))
}

/// Changes the settings the patch names (`sandbox::patch`); a device that
/// names `extra_mounts` or `library_rw` is `Code::LocalOnly`, nothing
/// written.
pub fn patch(ctx: &Ctx, caller: Caller, sid: &Sid, req: SandboxPatch) -> Result<Sandbox> {
    if req.extra_mounts.is_some() {
        mounts_local(&caller)?;
    }
    if req.library_rw.is_some() {
        library_local(&caller)?;
    }
    let entry = way::aside(ctx, &Silent, || sandbox::patch(ctx, sid, &req))?;
    let cfg = config::load(ctx)?;
    row(ctx, &cfg, &entry, &live(ctx))
}

/// Renames a sandbox (`sandbox::rename`). The renamed sandbox does not
/// run: the rename refuses while it may.
pub fn rename(ctx: &Ctx, _caller: Caller, sid: &Sid, req: SandboxRename) -> Result<Sandbox> {
    let Ok(new) = Sid::parse(&req.name) else {
        return Err(config::field("name", sandbox::NAME_RULE));
    };
    // Until the orders have the new name nobody works on them: under the old
    // one their sandbox is gone.
    let _way = orders::any(ctx)
        .then(|| way::first(ctx, &Silent))
        .transpose()?;
    let entry = way::aside(ctx, &Silent, || sandbox::rename(ctx, sid, &new))?;
    if let Err(e) = orders::rename(ctx, sid, &new) {
        log::warn!("the orders for Steam's games of {sid} are lost: {e}");
    }
    let cfg = config::load(ctx)?;
    row(ctx, &cfg, &entry, &[])
}

/// The refusals of [`delete`] that change nothing, for a front end to ask
/// before its confirmation (`sandbox::check_delete`).
pub fn check_delete(ctx: &Ctx, _caller: Caller, sid: &Sid, req: &SandboxDelete) -> Result<()> {
    way::overlook(ctx, || {
        sandbox::check_delete(ctx, sid, req.delete_data).map(drop)
    })
}

/// Removes a sandbox, with `delete_data` its folder and overlay storage
/// first (`sandbox::delete`); the job log says so once the guards passed.
pub fn delete(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    req: SandboxDelete,
    progress: &dyn Progress,
) -> Result<SandboxDeleted> {
    way::aside(ctx, progress, || {
        sandbox::delete(ctx, sid, req.delete_data, progress)
    })
}

/// Removes the sandbox's overlay storage (`sandbox::clear_overlay`).
pub fn clear_overlay(
    ctx: &Ctx,
    _caller: Caller,
    sid: &Sid,
    progress: &dyn Progress,
) -> Result<Empty> {
    way::aside(ctx, progress, || sandbox::clear_overlay(ctx, sid, progress)).map(|()| Empty {})
}

/// The refusals of [`clear_overlay`] that change nothing
/// (`sandbox::check_clear_overlay`).
pub fn check_clear_overlay(ctx: &Ctx, _caller: Caller, sid: &Sid) -> Result<()> {
    way::overlook(ctx, || sandbox::check_clear_overlay(ctx, sid).map(drop))
}

/// `Code::NotFound` unless `sid` is a sandbox, for a front end to ask
/// before [`measure`] or before it shows a measurement.
pub fn check_exists(ctx: &Ctx, _caller: Caller, sid: &Sid) -> Result<()> {
    sandbox::find(&config::load(ctx)?, sid).map(drop)
}

/// Bytes of the sandbox's folder and overlay storage
/// (`sandbox::sizes::measure`).
pub fn measure(ctx: &Ctx, _caller: Caller, sid: &Sid, progress: &dyn Progress) -> Result<Sizes> {
    sizes::measure(ctx, sid, progress)
}

/// Moves the sandbox root (`sandbox::move_root`). Local only. `path`: not
/// empty, no control character, absolute once a `~` form is expanded,
/// else `Code::Invalid` with field `path`.
pub fn move_root(
    ctx: &Ctx,
    caller: Caller,
    req: HomeRootMove,
    progress: &dyn Progress,
) -> Result<HomeRoot> {
    root_local(&caller)?;
    let target = root_path(ctx, &req.path)?;
    let moved = way::aside(ctx, progress, || sandbox::move_root(ctx, &target, progress))?;
    Ok(HomeRoot {
        path: moved.to_string_lossy().into_owned(),
    })
}

/// The refusals of [`move_root`] that change nothing
/// (`sandbox::check_move_root`). Local only.
pub fn check_move_root(ctx: &Ctx, caller: Caller, req: &HomeRootMove) -> Result<()> {
    root_local(&caller)?;
    let target = root_path(ctx, &req.path)?;
    way::overlook(ctx, || sandbox::check_move_root(ctx, &target))
}

/// The installed games of the desktop Steam, tools left out, by name.
/// What cannot be read is logged and left out.
pub fn steam_library(ctx: &Ctx, _caller: Caller) -> Result<SteamLibrary> {
    let found = libraries::host(ctx)?;
    for u in &found.unreadable {
        log::warn!("desktop Steam: {}: {}", u.path.display(), u.detail);
    }
    Ok(SteamLibrary {
        apps: found
            .games()
            .into_iter()
            .map(|g| SteamApp {
                appid: g.appid,
                name: g.name,
            })
            .collect(),
    })
}

/// Makes Steam app `appid` of the desktop Steam available in sandbox
/// `sid` (`sandbox::provision::app`), for the CLI's `provision`.
pub fn provision(ctx: &Ctx, _caller: Caller, sid: &Sid, appid: u32) -> Result<prov::Shared> {
    way::aside(ctx, &Silent, || prov::app(ctx, sid, appid))
}

/// The host login's gates without a lock (`sandbox::hostlogin::check`),
/// for the service before it starts the prepare job: `session_running`,
/// `other_session`, `no_answer` and `invalid` come at once. Local only.
pub fn host_login_check(
    ctx: &Ctx,
    caller: Caller,
    sid: &Sid,
    req: &HostLoginPrepare,
) -> Result<Vec<Blocker>> {
    local_only(&caller)?;
    way::overlook(ctx, || hostlogin::check(ctx, sid, &caller, req))
}

/// What refuses the prepare job before it starts: the refusals of
/// [`host_login_check`], and `Code::Blocked` with its blockers.
pub fn host_login_gate(ctx: &Ctx, caller: Caller, sid: &Sid, req: &HostLoginPrepare) -> Result<()> {
    blocked(sid, host_login_check(ctx, caller, sid, req)?)
}

/// What refuses the host login job before it starts: the refusals of
/// [`host_login_run_check`], and `Code::Blocked` with its blockers.
pub fn host_login_run_gate(ctx: &Ctx, caller: Caller, sid: &Sid) -> Result<()> {
    blocked(sid, host_login_run_check(ctx, caller, sid)?)
}

fn blocked(sid: &Sid, blockers: Vec<Blocker>) -> Result<()> {
    if blockers.is_empty() {
        return Ok(());
    }
    Err(Error::new(Code::Blocked, format!("the host login of {sid} is blocked")).blockers(blockers))
}

/// The refusal of [`host_login_finish`] a front end answers before it
/// starts the job (`sandbox::hostlogin::check_finish`). Local only.
pub fn host_login_finish_check(
    ctx: &Ctx,
    caller: Caller,
    sid: &Sid,
    req: &HostLoginFinish,
) -> Result<()> {
    local_only(&caller)?;
    hostlogin::check_finish(ctx, sid, req)
}

/// Everything before the sandbox's Steam opens on the host
/// (`sandbox::hostlogin::prepare`); the caller starts the Steam it
/// answers and calls [`host_login_finish`] after its exit. Local only.
pub fn host_login_prepare(
    ctx: &Ctx,
    caller: Caller,
    sid: &Sid,
    req: HostLoginPrepare,
    progress: &dyn Progress,
) -> Result<HostLoginLaunch> {
    local_only(&caller)?;
    way::aside(ctx, progress, || {
        hostlogin::prepare(ctx, sid, &caller, &req, progress)
    })
}

/// After the host login's Steam exited (`sandbox::hostlogin::finish`).
/// Local only.
pub fn host_login_finish(
    ctx: &Ctx,
    caller: Caller,
    sid: &Sid,
    req: HostLoginFinish,
    progress: &dyn Progress,
) -> Result<HostLoginDone> {
    local_only(&caller)?;
    hostlogin::finish(ctx, sid, &req, progress)
}

/// The refusals of [`host_login_run`] a front end answers before it starts
/// the job (`sandbox::hostlogin_run::check`). Local only.
pub fn host_login_run_check(ctx: &Ctx, caller: Caller, sid: &Sid) -> Result<Vec<Blocker>> {
    local_only(&caller)?;
    way::overlook(ctx, || hostlogin_run::check(ctx, sid))
}

/// The host login as one job: prepare, the sandbox's Steam as a unit of the
/// user manager, its end, the finish (`sandbox::hostlogin_run::run`).
/// Local only.
pub fn host_login_run(
    ctx: &Ctx,
    caller: Caller,
    sid: &Sid,
    progress: &dyn Progress,
) -> Result<HostLoginDone> {
    local_only(&caller)?;
    way::aside(ctx, progress, || hostlogin_run::run(ctx, sid, progress))
}

fn local_only(caller: &Caller) -> Result<()> {
    super::local_only(caller, "the host login")
}

fn mounts_local(caller: &Caller) -> Result<()> {
    super::local_only(caller, "a change of extra_mounts")
}

fn library_local(caller: &Caller) -> Result<()> {
    super::local_only(caller, "a change of library_rw")
}

fn root_local(caller: &Caller) -> Result<()> {
    super::local_only(caller, "a move of the sandbox root")
}

fn root_path(ctx: &Ctx, path: &str) -> Result<PathBuf> {
    let refuse = |message: &str| {
        Error::new(Code::Invalid, format!("path: {message}"))
            .with("fields", serde_json::json!({ "path": message }))
    };
    if path.is_empty() {
        return Err(refuse("must not be empty"));
    }
    if path.chars().any(char::is_control) {
        return Err(refuse("must not contain control characters"));
    }
    match ctx.paths.expand_home(path) {
        Ok(p) if p.is_absolute() => Ok(p),
        Ok(_) => Err(refuse("must be an absolute path or a ~ form")),
        Err(e) => Err(refuse(&e.detail)),
    }
}

/// Refuses a device caller a folder that [`adoptable`] does not list by
/// this very string.
fn device_reach(ctx: &Ctx, caller: &Caller, path: &str) -> Result<()> {
    if matches!(caller, Caller::Local) {
        return Ok(());
    }
    let listed = adopt::candidates(ctx)?;
    if listed.folders.iter().any(|f| f.path == path) {
        return Ok(());
    }
    Err(Error::new(
        Code::Forbidden,
        "a device may adopt only a folder the adoptable list names",
    )
    .with("path", path))
}

/// The sandboxes whose session container is live; empty when podman does
/// not answer, logged.
fn live(ctx: &Ctx) -> Vec<Sid> {
    match calls::running(ctx) {
        Ok(now) => way::played(ctx, now).sids(),
        Err(e) => {
            log::warn!("sandbox rows read as not running: {e}");
            Vec::new()
        }
    }
}

/// The row of `sc`.
fn row(ctx: &Ctx, cfg: &Config, sc: &SandboxConfig, live: &[Sid]) -> Result<Sandbox> {
    let home = cfg.home_dir(&ctx.paths, sc)?;
    Ok(Sandbox {
        name: sc.name.clone(),
        home: sc.home.clone(),
        home_dir: home.to_string_lossy().into_owned(),
        resolution: sc.resolution.clone(),
        dynamic_resolution: sc.dynamic_resolution,
        port_base: sc.port_base,
        apps: sc.apps.clone(),
        preview_interval_s: sc.preview_interval_s,
        extra_mounts: sc.extra_mounts.clone(),
        library_rw: sc.library_rw,
        steam: sc.steam,
        surface: sandbox::surface_out(sc.surface),
        fec_percent: sc.fec_percent,
        keyboard_layout: sc.keyboard_layout.clone(),
        keyboard_variant: sc.keyboard_variant.clone(),
        disconnect_grace_min: sc.disconnect_grace_min,
        autostart_game: sc.autostart_game.clone(),
        autostart_app: sc.autostart_app,
        hidden_games: sc.hidden_games.clone(),
        login: sandbox::login_state(&home),
        running: live.contains(&sc.name),
    })
}

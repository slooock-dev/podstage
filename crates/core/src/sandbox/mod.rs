//! Sandboxes: add (or adopt), change, rename, delete, the root move, the
//! guards every change of a sandbox's folders passes, and the overlay
//! storage. Locks as 0.11 design 6.8: rename, delete and clear overlay
//! take the sandbox's session lock (`locks::sandbox`), the root move the
//! global lock exclusive; add and a patch of unguarded keys take only
//! the config file's lock.
//!
//! Nothing here creates a sandbox HOME but [`make_home`]: a read never
//! does, and add only writes the config. The HOME appears at the first
//! host login or start.

pub mod adopt;
pub mod compat;
pub mod hostlogin;
pub mod hostlogin_run;
mod moves;
pub mod overlay;
pub mod provision;
mod remove;
mod rename;
mod retract;
mod root;
mod settings;
pub mod sizes;
mod upper;

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_proto::api::{LoginState, SandboxNew, SandboxPatch};
use podstage_proto::{Code, Sid};

use crate::config::{self, Config, Problems, SandboxConfig, field};
use crate::error::{Error, Result};
use crate::fsx;
use crate::lease;
use crate::locks;
use crate::paths::{self, Paths};
use crate::podman::calls::{self, OLD_CONTAINER, Running};
use crate::run::Ctx;
use crate::steam::{Fact, login};

pub use remove::{
    check_clear_overlay, check_delete, check_delete_before_stop, clear_overlay, delete,
};
pub use rename::rename;
pub use root::{check_move_root, move_root};
pub use settings::{
    ASK, PORT_BASE_FIRST, PORT_BASE_STEP, PRESETS, dimensions, extra_mount, free_port_base,
    surface_in, surface_out,
};

/// What a sandbox name must be.
pub const NAME_RULE: &str = "must be 1 to 64 letters, digits, - and _, starting with a letter or \
                         digit, and no reserved name";

/// A new sandbox as a request names it: `home` adopts an existing folder.
pub type NewSandbox = SandboxNew;

/// The extra of [`make_home`]'s refusal naming the HOME's missing folder:
/// a device launch words it ([`crate::ops::play::failure`]).
pub const HOME_FOLDER: &str = "home_folder";

/// Makes the sandbox HOME `home` when nothing is at its path: the HOME
/// alone, mode 0700, by name in its parent, so a link put at its name is
/// never followed. An entry already there stays as it is, its mode
/// included: a HOME holds a logged-in Steam and the saves. Every start and
/// the host login call it before they stage into the HOME; without it a
/// sandbox that never ran fails its first start at the staging.
///
/// The parent must exist, but for the default sandbox root
/// ([`Paths::default_sandbox_root`]), which is made as a folder this
/// program owns. A missing parent is `Code::Invalid` with `fields` (the
/// HOME's config `keys`, [`Config::home_keys`]), `path` (the HOME) and
/// [`HOME_FOLDER`] (the missing parent), nothing made: an adopted HOME on
/// a disk that is not mounted would otherwise appear empty below the
/// mount point, and a start would run a logged-out Steam with none of its
/// saves, silently but for the login. Not `Code::NotFound`: a device
/// launch reads that as a session that stopped.
pub fn make_home(paths: &Paths, home: &Path, keys: &[String]) -> Result<()> {
    let failed = |e: std::io::Error| Error::io("create", home, &e);
    let (Some(parent), Some(name)) = (home.parent(), home.file_name()) else {
        return Err(failed(std::io::ErrorKind::InvalidInput.into()));
    };
    let opened = if parent == paths.default_sandbox_root() {
        fsx::Folder::own(parent)
    } else {
        fsx::Folder::open_beneath(parent, &[], false)
    };
    let folder = match opened {
        Ok(folder) => folder,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let message = format!(
                "its folder {} is missing (a disk that is not mounted?): mount or make that \
                 folder, or change the sandbox's HOME",
                parent.display()
            );
            let fields: serde_json::Map<String, serde_json::Value> = keys
                .iter()
                .map(|key| (key.clone(), message.clone().into()))
                .collect();
            return Err(Error::new(
                Code::Invalid,
                format!(
                    "the HOME {} is not there: {message}; nothing was created",
                    home.display()
                ),
            )
            .with("fields", fields)
            .with("path", home.to_string_lossy().into_owned())
            .with(HOME_FOLDER, parent.to_string_lossy().into_owned()));
        }
        Err(e) => return Err(failed(e)),
    };
    if folder.lstat(name).map_err(failed)?.is_some() {
        return Ok(());
    }
    match folder.mkdir(name, 0o700) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        made => made.map_err(failed),
    }
}

/// The entry of `sid`; `Code::NotFound` without one.
pub fn find<'a>(cfg: &'a Config, sid: &Sid) -> Result<&'a SandboxConfig> {
    cfg.sandboxes
        .iter()
        .find(|s| s.name == *sid)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no sandbox {sid}")))
}

/// The Steam login of the HOME `home` as a front end shows it: logged in
/// when an account is known, bootstrapped when Steam ran there once, else
/// none. A fact that cannot be read shows as the lower state; no guard
/// decides on this.
pub fn login_state(home: &Path) -> LoginState {
    if login::logged_in(home) == Fact::Yes {
        LoginState::LoggedIn
    } else if login::bootstrapped(home) == Fact::Yes {
        LoginState::Bootstrapped
    } else {
        LoginState::None
    }
}

/// Refuses while a session may use sandbox `sid`: its own container
/// (`Code::SessionRunning` with `sandboxes`), a session of unknown owner,
/// the 0.10 container or this version's `_runtime` session, either of
/// which may mount any HOME, also while the runtime session's lock is
/// held (a start that has no container yet) (`Code::OtherSession` with
/// `container`), and
/// a podman that does not answer or is missing (`Code::NoAnswer`): no
/// answer is never "nothing runs". The caller holds `sid`'s session lock,
/// so no start of `sid` begins after the check. A caller that holds the
/// runtime session's lock itself is refused too: the probe counts its own
/// hold as a start of the runtime session.
pub fn require_stopped(ctx: &Ctx, sid: &Sid) -> Result<()> {
    runtime_idle(ctx)?;
    require_stopped_in(ctx, sid, &running(ctx)?)
}

/// [`require_stopped`] judged on `now`, a listing the caller took under
/// `sid`'s session lock (a start: the one of its gates), so a start lists
/// podman once (T-RUN-02). A session of another version that starts after
/// that listing is not seen, as in 0.10.
pub(crate) fn require_stopped_in(ctx: &Ctx, sid: &Sid, now: &Running) -> Result<()> {
    runtime_idle(ctx)?;
    refuse_unknown_owner(ctx, now)?;
    if now.sessions.iter().any(|row| row.sid == *sid) {
        return Err(Error::new(
            Code::SessionRunning,
            format!("the session of sandbox {sid} runs; stop it first"),
        )
        .with("sandboxes", vec![sid.as_str()]));
    }
    Ok(())
}

/// Refuses while any session runs, as [`require_stopped`] does for one
/// sandbox; `Code::SessionRunning` names every running sandbox. A caller
/// that holds the runtime session's lock itself is refused, as there.
pub fn require_no_session(ctx: &Ctx) -> Result<()> {
    runtime_idle(ctx)?;
    let now = running(ctx)?;
    refuse_unknown_owner(ctx, &now)?;
    if !now.sessions.is_empty() {
        let sids: Vec<&str> = now.sessions.iter().map(|r| r.sid.as_str()).collect();
        return Err(Error::new(
            Code::SessionRunning,
            format!("a session runs ({}); stop it first", sids.join(", ")),
        )
        .with("sandboxes", sids));
    }
    Ok(())
}

/// Refuses while the session lock of `_runtime` is held, by this thread
/// too: a runtime start that has no container yet is not in podman's
/// list, and the runtime session may mount any HOME.
pub(crate) fn runtime_idle(ctx: &Ctx) -> Result<()> {
    if locks::sandbox_busy(ctx, &Sid::RUNTIME) {
        return Err(Error::new(
            Code::OtherSession,
            "the runtime session is starting or stopping and may use any sandbox HOME; \
             try again once it settled",
        )
        .with("container", ctx.paths.container_name(&Sid::RUNTIME)));
    }
    Ok(())
}

/// podman's answer; a missing podman reads as no answer.
fn running(ctx: &Ctx) -> Result<Running> {
    calls::running(ctx).map_err(|e| match e.code {
        Code::NotFound => Error::new(
            Code::NoAnswer,
            "podman is not installed; whether a session runs cannot be told",
        ),
        _ => e,
    })
}

fn refuse_unknown_owner(ctx: &Ctx, now: &Running) -> Result<()> {
    if now.foreign {
        return Err(Error::new(
            Code::OtherSession,
            format!(
                "a session of an older podstage runs ({OLD_CONTAINER}) and may use any \
                 sandbox; stop it first"
            ),
        )
        .with("container", OLD_CONTAINER));
    }
    if now.sessions.iter().any(|r| r.sid == Sid::RUNTIME) {
        return Err(Error::new(
            Code::OtherSession,
            "the runtime session runs and may use any sandbox HOME; stop it first",
        )
        .with("container", ctx.paths.container_name(&Sid::RUNTIME)));
    }
    Ok(())
}

/// Refuses while the Steam of sandbox `sid` (HOME `home`) runs on the
/// host or cannot be told apart, and while a host login lease of `sid`
/// waits for its Steam or cannot be read (`Code::SandboxSteamOpen`), as
/// the start gates read both ([`lease::steam_use`]): that Steam writes
/// into the folders a delete, clear, rename or root move changes.
pub(crate) fn steam_closed(ctx: &Ctx, sid: &Sid, home: &Path) -> Result<()> {
    let used = lease::steam_use(ctx, sid, Some(home));
    if used.open.possible() {
        return Err(Error::new(
            Code::SandboxSteamOpen,
            format!("the Steam of sandbox {sid} is open on the host; close it first"),
        ));
    }
    if used.waiting.possible() {
        return Err(Error::new(
            Code::SandboxSteamOpen,
            format!(
                "a host login of sandbox {sid} is under way and its Steam may start at any \
                 moment; finish the login first"
            ),
        ));
    }
    Ok(())
}

/// Why the folder of `home`, the HOME of sandbox `sid`, may not be removed
/// or moved; None when it may. It is, lies in or holds another sandbox's
/// HOME ([`home_clash`]), it is, lies in or holds a desktop Steam folder
/// of `steam` ([`adopt::steam_problem`]), or it is or holds a mount point
/// ([`mount_problem`]). Delete with data, rename and the root move ask
/// here for the HOME they remove or move.
pub(crate) fn folder_problem(
    paths: &Paths,
    cfg: &Config,
    sid: &Sid,
    home: &Path,
    steam: &[PathBuf],
) -> Option<String> {
    home_clash(paths, cfg, home, sid)
        .or_else(|| adopt::steam_problem(steam, home).map(str::to_owned))
        .or_else(|| mount_problem(home))
}

/// Refuses a start or a host login of `sid` while a rename or root move
/// of it was cut short and the config does not hold its outcome
/// (`Code::MoveUnfinished`, saying which operation to run again): its HOME
/// may stand at the place the config does not name, and either would make
/// a new one there.
pub(crate) fn require_no_unfinished_move(ctx: &Ctx, cfg: &Config, sid: &Sid) -> Result<()> {
    moves::unfinished(ctx, cfg, sid)
}

/// Why a sandbox HOME must not be a mount point.
pub(crate) const MOUNT_POINT: &str =
    "must not be a mount point: a delete with its data would empty the drive";

/// Why the HOME `home` may not be removed or moved as a mount point
/// ([`fsx::mount_point`]) or as a folder that holds one
/// ([`fsx::mounts_below`]): a delete with data would empty the drive, a
/// root move across file systems would copy it whole. Asked before the
/// first unlink: the removal itself stops at a mount
/// ([`fsx::Folder::remove_all`]), but only after the entries listed
/// before it are gone. A missing folder is none; one whose device or
/// mount table cannot be read counts as a mount point.
fn mount_problem(home: &Path) -> Option<String> {
    let unknown = |e: std::io::Error| {
        format!("counts as a mount point: whether it is one cannot be told ({e})")
    };
    match fsx::mount_point(home) {
        Ok(false) => {}
        Ok(true) => return Some(MOUNT_POINT.to_owned()),
        Err(e) => return Some(unknown(e)),
    }
    match fsx::mounts_below(home) {
        Ok(below) => below.first().map(|m| {
            format!(
                "must not hold a mount point ({}): a delete with its data would empty that drive",
                m.display()
            )
        }),
        Err(e) => Some(unknown(e)),
    }
}

/// Why sandbox `sid`'s folder is not moved: it is a link. Moved, a
/// relative link would point elsewhere, silently.
fn link_problem(sid: &Sid, folder: &Path) -> Option<String> {
    fs::symlink_metadata(folder)
        .is_ok_and(|m| m.file_type().is_symlink())
        .then(|| format!("the folder of sandbox {sid} is a link: move it by hand"))
}

/// Adds a sandbox and returns its entry as written.
///
/// Every value is checked first, one message per field (`Code::Invalid`
/// with `fields`), and nothing is written then. `name`: a sandbox id that
/// no sandbox has, not reserved. `home` adopts an existing folder,
/// absolute or a `~` form, as [`adopt::check`] allows it; nothing in it
/// changes. A folder directly below the sandbox root is filed by its name
/// (empty when that is the sandbox's name), so it follows a root move;
/// any other keeps its path. Without `home` the sandbox lives in
/// `<sandbox root>/<name>`, refused when that is, lies in or holds
/// another sandbox's HOME. Without `port_base` the lowest free base of
/// [`free_port_base`]. Name, folder and port rules run on the file under
/// its lock. A folder `<sandbox root>/<name>` that exists already is
/// taken over as an adoption of it would be: [`adopt::check`]'s rules
/// apply to it (field `name`). The HOME never is, lies in or holds the
/// desktop Steam's folder or one of its library folders
/// ([`adopt::steam_problem`]); a library list that cannot be read
/// refuses with the read's code. Before the config write the name leaves
/// every device list that holds it while no sandbox has it
/// (`auth::devices::forget_unknown`); a register that cannot be read or
/// written refuses the add with its code, nothing written: the new
/// sandbox would open for a device that was never given it.
pub fn add(ctx: &Ctx, new: &NewSandbox) -> Result<SandboxConfig> {
    let mut bad = Problems::default();
    let parsed = Sid::parse(&new.name);
    if parsed.is_err() {
        bad.add("name", NAME_RULE);
    }
    let wanted = settings::of_new(new);
    settings::check(&wanted, &mut bad);
    let adopted = match new.home.as_deref() {
        None => None,
        Some(h) if h.chars().any(char::is_control) => {
            bad.add("home", "must not contain control characters");
            None
        }
        Some(h) => match ctx.paths.expand_home(h) {
            Ok(dir) if dir.is_absolute() => Some((h.to_owned(), dir)),
            Ok(_) => {
                bad.add("home", "must be an absolute path or a ~ form");
                None
            }
            Err(e) => {
                bad.add("home", e.detail);
                None
            }
        },
    };
    bad.into_result()?;
    let Ok(name) = parsed else {
        return Err(field("name", NAME_RULE));
    };
    // Before the config names it: no device list may open the new sandbox
    // through a name a crash left behind.
    crate::auth::devices::forget_unknown(ctx, &name)?;
    let steam = adopt::desktop_folders(ctx)?;
    // Asked before the update: podman must not run under the config lock.
    let own_head = match wanted.port_base {
        Some(_) => Vec::new(),
        None => settings::own_head_ports(ctx, &config::load(ctx)?),
    };
    config::update(ctx, |cfg| {
        let mut bad = Problems::default();
        if cfg.sandboxes.iter().any(|s| s.name == name) {
            bad.add("name", "a sandbox of this name exists");
        }
        let mut entry = SandboxConfig::new(name.clone(), wanted.port_base.unwrap_or(0));
        if let Some((written, dir)) = &adopted {
            if let Some(problem) = adopt::refusal(&ctx.paths, cfg, dir)? {
                bad.add("home", problem);
            }
            entry.home = home_value(&ctx.paths, cfg, &name, written, dir)?;
        }
        settings::apply(&mut entry, &wanted);
        settings::check_against(cfg, &entry, &wanted, &mut bad);
        let home_key = if adopted.is_some() { "home" } else { "name" };
        match cfg.home_dir(&ctx.paths, &entry) {
            Ok(home) => {
                if adopted.is_none() {
                    if let Some(problem) = home_clash(&ctx.paths, cfg, &home, &name) {
                        bad.add("name", problem);
                    }
                    // A folder of the name is adopted, never silently.
                    if fs::symlink_metadata(&home).is_ok()
                        && let Some(problem) = adopt::refusal(&ctx.paths, cfg, &home)?
                    {
                        bad.add("name", problem);
                    }
                }
                if let Some(problem) = adopt::steam_problem(&steam, &home) {
                    bad.add(home_key, problem);
                }
            }
            Err(e) => bad.add(home_key, e.detail),
        }
        if wanted.port_base.is_none() {
            match settings::free_port_base_beside(ctx, cfg, &own_head) {
                Some(base) => entry.port_base = base,
                None => bad.add("port_base", "no free port block left"),
            }
        }
        bad.into_result()?;
        cfg.sandboxes.push(entry.clone());
        Ok(entry)
    })
}

/// The `home` value of an adopted folder: its name when it lies directly
/// below the sandbox root (empty for the sandbox's own name), else the
/// path as written, normalized when absolute.
fn home_value(
    paths: &Paths,
    cfg: &Config,
    name: &Sid,
    written: &str,
    dir: &Path,
) -> Result<String> {
    let root = paths::normalize(&cfg.sandbox_root(paths)?);
    let dir = paths::normalize(dir);
    if dir.parent() == Some(root.as_path())
        && let Some(folder) = dir.file_name().and_then(|f| f.to_str())
    {
        return Ok(if folder == name.as_str() {
            String::new()
        } else {
            folder.to_owned()
        });
    }
    if written.starts_with('~') {
        return Ok(written.to_owned());
    }
    Ok(dir.to_string_lossy().into_owned())
}

/// Why `home` cannot be the HOME of sandbox `name` beside the others of
/// `cfg`: it is, lies in or holds another sandbox's HOME, as written or
/// resolved.
pub(crate) fn home_clash(paths: &Paths, cfg: &Config, home: &Path, name: &Sid) -> Option<String> {
    let mine = config::folders::spellings(home);
    for s in cfg.sandboxes.iter().filter(|s| s.name != *name) {
        let Ok(other) = cfg.home_dir(paths, s) else {
            continue;
        };
        let theirs = config::folders::spellings(&other);
        let nested = mine
            .iter()
            .any(|m| theirs.iter().any(|t| m.starts_with(t) || t.starts_with(m)));
        if nested {
            return Some(format!(
                "its folder is, lies in or holds the HOME of sandbox {}",
                s.name
            ));
        }
    }
    None
}

/// Why `name` cannot be given to a sandbox: the runtime session's id or a
/// reserved route name.
pub(crate) fn name_problem(name: &Sid) -> Option<&'static str> {
    (*name == Sid::RUNTIME || Sid::RESERVED.contains(&name.as_str()))
        .then_some("is a reserved name")
}

/// Changes the settings `p` names on sandbox `sid` and returns the entry
/// as written. Every value is checked before anything is written
/// (`Code::Invalid` with `fields`): the value checks, `dynamic_resolution`
/// true on a sandbox that asks for its resolution, `surface` on a sandbox
/// without Steam, and a port block that holds `web.port` or overlaps
/// another sandbox's. A change of `steam` or `surface` to a new value,
/// decided on the file under its lock, is written under the sandbox's
/// session lock and refused while a session may use the sandbox
/// ([`require_stopped`]): the running session keeps the old one and would
/// no longer match its entry.
pub fn patch(ctx: &Ctx, sid: &Sid, p: &SandboxPatch) -> Result<SandboxConfig> {
    let mut bad = Problems::default();
    settings::check(p, &mut bad);
    bad.into_result()?;
    // Set by a guarded change without the lock: nothing is written then
    // (the update fails), the lock is taken and the update runs again.
    let needs_lock = Cell::new(false);
    let mut lock = None;
    loop {
        let written = config::update(ctx, |cfg| {
            let entry = find(cfg, sid)?.clone();
            let mut bad = Problems::default();
            settings::check_against(cfg, &entry, p, &mut bad);
            bad.into_result()?;
            // Unguarded: the rest, `library_rw` and `extra_mounts` too,
            // which apply at the next start; the session task judges a
            // running session by what it started with.
            let guarded = p.steam.is_some_and(|v| v != entry.steam)
                || p.surface.is_some_and(|v| surface_in(v) != entry.surface);
            if guarded && lock.is_none() {
                needs_lock.set(true);
                return Err(Error::new(
                    Code::Busy,
                    "the change needs the sandbox's session lock",
                ));
            }
            let slot = cfg
                .sandboxes
                .iter_mut()
                .find(|s| s.name == *sid)
                .ok_or_else(|| Error::new(Code::NotFound, format!("no sandbox {sid}")))?;
            settings::apply(slot, p);
            Ok(slot.clone())
        });
        match written {
            Err(_) if needs_lock.replace(false) => {}
            written => return written,
        }
        lock = Some(locks::sandbox(ctx, sid, locks::SESSION_WAIT)?);
        require_stopped(ctx, sid)?;
    }
}

//! Delete a sandbox and clear its overlay storage. Both need a stopped
//! sandbox and a closed sandbox Steam, under the sandbox's session lock.
//!
//! A reported success with files left would keep a Steam login on disk:
//! every removal is checked by looking again, and every failure raises.
//! A deleted sandbox leaves every device list (`auth::devices::drop_sandbox`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::SandboxDeleted;
use podstage_proto::{Code, Sid};

use crate::auth::devices;
use crate::config::{self, Config, field};
use crate::error::{Error, Result};
use crate::fsx;
use crate::locks;
use crate::paths;
use crate::run::{Cmd, Ctx, Outcome, Progress};
use crate::steam::installed::Steamapps;
use crate::steam::shared::Place;

use super::moves::{self, remove_all};
use super::{adopt, find, folder_problem, overlay, require_stopped, steam_closed};

/// What one `podman unshare rm -rf` may take.
const UNSHARE_TIMEOUT: Duration = Duration::from_secs(120);

/// Every refusal of [`delete`] that changes nothing, for a front end to
/// ask before its confirmation: an unknown sandbox (`Code::NotFound`), a
/// rename or root move of it cut short, an old copy a root move left of
/// it, a stopped prefix change that names it (each `Code::MoveUnfinished`),
/// a session that may use it ([`require_stopped`]), its Steam open on the
/// host or a host login of it under way (`Code::SandboxSteamOpen`) and,
/// with `data`, saves of it a stop could not bring to the host or a
/// session that ended without its stop left in a sandbox vault
/// (`Code::SavePending`, `saves::pending`) and a HOME [`delete`] may not
/// remove (`Code::Invalid`, field `delete_data`). Returns the HOME,
/// None when it cannot be resolved (only a delete without data passes
/// then). The caller holds no lock: the answer can be stale by the time
/// [`delete`] runs, which checks again.
pub fn check_delete(ctx: &Ctx, sid: &Sid, data: bool) -> Result<Option<PathBuf>> {
    let cfg = config::load(ctx)?;
    checks(ctx, &cfg, sid, data, true).map(|found| found.map(|(home, _)| home))
}

/// [`check_delete`] with `data` (the folder goes too), letting a session
/// of `sid` pass: for the uninstall, which stops every session before it
/// removes anything and checks each sandbox again with [`check_delete`]
/// once they stopped.
pub fn check_delete_before_stop(ctx: &Ctx, sid: &Sid) -> Result<Option<PathBuf>> {
    let cfg = config::load(ctx)?;
    checks(ctx, &cfg, sid, true, false).map(|found| found.map(|(home, _)| home))
}

/// The HOME of `sid` and, with `data`, the resolved folder that may be
/// removed and the resolved sandbox root it lies directly in. `session`:
/// a session of `sid` refuses ([`require_stopped`]).
fn checks(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    data: bool,
    session: bool,
) -> Result<Option<(PathBuf, Option<Removable>)>> {
    let stopped = || match session {
        true => require_stopped(ctx, sid),
        false => Ok(()),
    };
    let sc = find(cfg, sid)?;
    moves::unfinished(ctx, cfg, sid)?;
    moves::copies_left(ctx, sid)?;
    // Deleted, the journal's rows would name no sandbox, the game would
    // stay left out, and a source prefix in the HOME would go with it.
    if let Some(game) = crate::prefix::unfinished_naming(ctx, sid.as_str()) {
        return Err(Error::new(
            Code::MoveUnfinished,
            format!(
                "{game}: a change of its prefix stopped half way and names {sid}; finish it \
                 (run the same change again) before the delete"
            ),
        ));
    }
    let home = match cfg.home_dir(&ctx.paths, sc) {
        Ok(home) => home,
        Err(e) if data => return Err(e),
        Err(_) => return stopped().map(|()| None),
    };
    stopped()?;
    steam_closed(ctx, sid, &home)?;
    if !data {
        return Ok(Some((home, None)));
    }
    // Saves a stop could not bring to the host are in this HOME only. A
    // session that may still run is stopped first and checked again: its
    // vault markers are its live games.
    match session {
        true => crate::saves::pending::refuse(ctx, sid)?,
        false => crate::saves::pending::refuse_recorded(ctx, sid)?,
    }
    let steam = adopt::steam_folders(ctx, cfg)?;
    if let Some(problem) = folder_problem(&ctx.paths, cfg, sid, &home, &steam) {
        return Err(field("delete_data", problem));
    }
    let removable = deletable(ctx, cfg, &home).map_err(|problem| field("delete_data", problem))?;
    Ok(Some((home, Some(removable))))
}

/// Removes sandbox `sid` from the config; with `data` first its HOME and
/// its overlay storage. Under the sandbox's session lock, all checks of
/// [`check_delete`] again first; `progress` hears of the removal once
/// they passed. Data goes first, the entry last: a failed removal answers
/// `Code::DeleteFailed` with the entry kept, so the folder with its Steam
/// login stays listed and a retry is one call.
///
/// A HOME is removed only when it is a real folder directly below the
/// sandbox root (both resolved), never the root, is, lies in or holds no
/// other sandbox's HOME and no desktop Steam folder, and is no mount point
/// ([`folder_problem`]): a HOME that is a link is refused, whatever it
/// points to, and nothing below the HOME is followed out of it.
///
/// Files a container wrote under a sub-uid need the user namespace: on
/// `PermissionDenied` the removal is tried again as `podman unshare rm
/// -rf`. When files stay, `Code::DeleteFailed` names the folder left as
/// the sandbox row shows it (the overlay storage by its sandbox) and that
/// files in it belong to another user. The delete never elevates.
///
/// Once the entry is gone, `sid` leaves every device list, written after
/// the config lock is released (the auth store lock comes before it). A
/// register that cannot be written then is logged and the delete stands:
/// a sandbox added later under the same name would open for those
/// devices.
pub fn delete(ctx: &Ctx, sid: &Sid, data: bool, progress: &dyn Progress) -> Result<SandboxDeleted> {
    let _lock = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    let cfg = config::load(ctx)?;
    let found = checks(ctx, &cfg, sid, data, true)?;
    let shown = match &found {
        Some((home, _)) => home.to_string_lossy().into_owned(),
        None => find(&cfg, sid)?.home.clone(),
    };
    if let Some((_, Some(removable))) = &found {
        progress.step(&format!("deleting the folder of {sid}"));
        remove_data(ctx, sid, removable, progress).map_err(|mut e| {
            e.code = Code::DeleteFailed;
            e.detail = format!("{}; sandbox {sid} kept, its data is at {shown}", e.detail);
            e
        })?;
    }
    let removed = config::update(ctx, |cfg| {
        let before = cfg.sandboxes.len();
        cfg.sandboxes.retain(|s| s.name != *sid);
        if cfg.sandboxes.len() == before {
            return Err(Error::new(Code::NotFound, format!("no sandbox {sid}")));
        }
        Ok(())
    });
    if let Err(mut e) = removed {
        if data {
            e.detail = format!(
                "{}; the folder of sandbox {sid} is removed, its entry is kept: delete it again",
                e.detail
            );
        }
        return Err(e);
    }
    if let Err(e) = devices::drop_sandbox(ctx, sid) {
        log::warn!("{sid} deleted; device rights still name it: {e}");
    }
    Ok(SandboxDeleted {
        name: sid.clone(),
        home: shown,
        data_deleted: data,
    })
}

/// Removes the overlay storage of sandbox `sid`: its writes onto the
/// shared libraries; the host libraries stay untouched and Steam applies
/// its updates again in the next session, from the version the host has
/// ([`Steamapps::forget_shares`]). Under the sandbox's session
/// lock, after [`require_stopped`] and the Steam check; `progress` hears
/// of the removal once they passed. `Code::Invalid` while another sandbox
/// has the same HOME (the storage is theirs too), `Code::DeleteFailed`
/// when anything stays.
pub fn clear_overlay(ctx: &Ctx, sid: &Sid, progress: &dyn Progress) -> Result<()> {
    let _lock = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    let key = check_clear_overlay(ctx, sid)?;
    progress.step(&format!("clearing the overlay storage of {sid}"));
    clear_storage(ctx, &overlay::root_of_key(ctx, &key), &storage_of(sid))?;
    let cfg = config::load(ctx)?;
    let sandbox = find(&cfg, sid)?;
    if sandbox.library_rw {
        // It wrote the host's files, and only its manifests name their
        // version.
        return Ok(());
    }
    Steamapps::of(&Place::Home, &cfg.home_dir(&ctx.paths, sandbox)?).forget_shares()
}

/// Every refusal of [`clear_overlay`] that changes nothing, for a front
/// end to answer before it starts the removal; returns the overlay key of
/// the storage. The caller holds no lock: [`clear_overlay`] checks again.
pub fn check_clear_overlay(ctx: &Ctx, sid: &Sid) -> Result<String> {
    let cfg = config::load(ctx)?;
    let home = cfg.home_dir(&ctx.paths, find(&cfg, sid)?)?;
    let key = overlay::key(&paths::resolve(&home));
    let sharing = cfg.sandboxes.iter().filter(|s| s.name != *sid).find(|s| {
        cfg.home_dir(&ctx.paths, s)
            .is_ok_and(|h| overlay::key(&paths::resolve(&h)) == key)
    });
    if let Some(other) = sharing {
        return Err(Error::new(
            Code::Invalid,
            format!(
                "sandbox {} has the same HOME, so the overlay storage is its too",
                other.name
            ),
        ));
    }
    require_stopped(ctx, sid)?;
    steam_closed(ctx, sid, &home)?;
    Ok(key)
}

/// How a message names the overlay storage of `sid`: by the sandbox, not
/// by its path in the data folder.
fn storage_of(sid: &Sid) -> String {
    format!("the overlay storage of sandbox {sid}")
}

/// A HOME [`deletable`] passed: the resolved folder, the resolved sandbox
/// root it lies directly in, and the HOME as the sandbox row shows it.
struct Removable {
    folder: PathBuf,
    root: PathBuf,
    shown: String,
}

/// The folder `home` names, resolved, when it may be removed: a real
/// folder (or missing) whose resolved parent is the resolved sandbox root;
/// else why not.
fn deletable(ctx: &Ctx, cfg: &Config, home: &Path) -> std::result::Result<Removable, String> {
    let Ok(root) = cfg.sandbox_root(&ctx.paths) else {
        return Err("the sandbox root cannot be resolved".to_owned());
    };
    match fs::symlink_metadata(home) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(
                "the sandbox folder is a link; only a real folder is deleted, \
                        remove the link and its target by hand"
                    .to_owned(),
            );
        }
        Ok(meta) if !meta.is_dir() => return Err("the sandbox folder is no folder".to_owned()),
        _ => {}
    }
    let removable = Removable {
        folder: paths::resolve(home),
        root: paths::resolve(&root),
        shown: home.to_string_lossy().into_owned(),
    };
    if removable.folder.parent() != Some(removable.root.as_path()) {
        return Err(
            "only a folder directly below the sandbox root is deleted with its data".to_owned(),
        );
    }
    Ok(removable)
}

/// The overlay storage first, then the HOME. The folder is the one
/// [`deletable`] checked; before the storage goes and again right before
/// each removal of the folder ([`in_place`]) it must still be that real
/// folder, reached through no link: a link swapped in for it or for a
/// folder above it would be followed to its target. Messages name the
/// HOME as the sandbox row shows it.
fn remove_data(ctx: &Ctx, sid: &Sid, removable: &Removable, progress: &dyn Progress) -> Result<()> {
    let folder = &removable.folder;
    in_place(removable)?;
    // Keyed by the folder as checked: resolved again after a swap, the key
    // would name the storage of the link's target.
    let storage = overlay::root_of_key(ctx, &overlay::key(folder));
    clear_storage(ctx, &storage, &storage_of(sid))?;
    if !in_place(removable)? {
        return Ok(());
    }
    let removed = fsx::failpoint::step("sandbox removal").and_then(|()| remove_all(folder));
    match removed {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
        Err(e) => {
            return Err(Error::new(
                Code::DeleteFailed,
                format!("cannot delete {}: {e}", removable.shown),
            ));
        }
    }
    progress.step(&format!(
        "files of another user stay in the folder of {sid}; removing them in the user namespace"
    ));
    let answered = !in_place(removable)? || unshare_rm(ctx, folder);
    left(folder, &removable.shown, answered)
}

/// True while the folder of `removable` is a real folder at its resolved
/// path in the root, false once it is gone; `Code::DeleteFailed` when it
/// is a link or no folder now, or a folder above it resolves elsewhere.
fn in_place(removable: &Removable) -> Result<bool> {
    let folder = &removable.folder;
    let changed = || {
        Error::new(
            Code::DeleteFailed,
            format!(
                "{} changed since it was checked: it or a folder above it is no folder \
                 in the sandbox root now; nothing more is deleted",
                removable.shown
            ),
        )
    };
    if paths::resolve(folder) != *folder || folder.parent() != Some(removable.root.as_path()) {
        return Err(changed());
    }
    match fs::symlink_metadata(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Ok(meta) if meta.is_dir() => Ok(true),
        _ => Err(changed()),
    }
}

/// Removes the overlay storage `storage`, named `what` in messages; the
/// kernel creates `work/work` owned by the container root's sub-uid,
/// which needs the user namespace (`podman unshare rm -rf`). Only a
/// refused permission goes there, as for the HOME: a removal that stopped
/// at a mount or another file system below is no case for it, `rm`
/// enters a bind mount on the same device. `Code::DeleteFailed` when it
/// stays.
fn clear_storage(ctx: &Ctx, storage: &Path, what: &str) -> Result<()> {
    if fs::symlink_metadata(storage).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        return Ok(());
    }
    let answered = match remove_all(storage) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => unshare_rm(ctx, storage),
        Err(e) => {
            return Err(Error::new(
                Code::DeleteFailed,
                format!("cannot delete {what}: {e}"),
            ));
        }
    };
    left(storage, what, answered)
}

/// `Code::DeleteFailed` naming `what` while `path` is there after both
/// removals; `answered` false: `podman unshare` gave no answer. A look
/// that fails for another reason than "not there" counts as left: a
/// reported success with files left would keep a Steam login on disk.
fn left(path: &Path, what: &str, answered: bool) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(Error::new(
                Code::DeleteFailed,
                format!("{what} may be left: it cannot be looked at ({e})"),
            ));
        }
        Ok(_) => {}
    }
    let why = if answered {
        "files in it belong to another user or lie on another file system, and neither \
         this user nor podman unshare could remove them"
            .to_owned()
    } else {
        format!(
            "podman unshare gave no answer within {} s; what it removed so far is gone",
            UNSHARE_TIMEOUT.as_secs()
        )
    };
    Err(Error::new(
        Code::DeleteFailed,
        format!("{what} is left: {why}"),
    ))
}

/// `rm -rf` inside the rootless user namespace, where a container's
/// sub-uid files belong to this user: no root step. `--one-file-system`:
/// a folder on another file system below `path` is not entered, as
/// [`remove_all`] refuses it. False when podman gave no answer (not
/// installed, or past [`UNSHARE_TIMEOUT`]); whatever its exit status, the
/// caller looks again.
fn unshare_rm(ctx: &Ctx, path: &Path) -> bool {
    let cmd = Cmd::new("podman")
        .args(["unshare", "rm", "-rf", "--one-file-system", "--"])
        .arg(path)
        .timeout(UNSHARE_TIMEOUT);
    matches!(ctx.run.run(&cmd), Outcome::Ran { .. })
}

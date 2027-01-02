//! Rename a sandbox. Its port base, its place in the file and its other
//! keys stay. A sandbox whose `home` is empty lives in
//! `<sandbox root>/<name>`: its folder follows the name, and its overlay
//! storage moves to the key of the new path in the same step (the
//! reference pinned `home` to the old name instead; design 6.16 moves
//! it). A set `home` stays where it is. Vaults (`saves/<name>`) and own
//! copies (`own/<name>`) are filed by name and follow too, and so do the
//! device rights that list it (`auth::devices::rename_sandbox`).

use std::fs;
use std::path::Path;

use podstage_proto::{Code, Sid};

use crate::auth::devices;
use crate::config::{self, Config, SandboxConfig, field};
use crate::error::{Error, Result};
use crate::locks;
use crate::paths;
use crate::run::Ctx;

use super::moves::{self, Done, Journal, failed_move};
use super::{
    adopt, find, folder_problem, home_clash, link_problem, name_problem, overlay, require_stopped,
    steam_closed,
};

/// Renames sandbox `sid` to `new` and returns the entry as written.
///
/// `Code::Invalid` (field `name`) for a reserved name, a name another
/// sandbox has, and, before anything moves, a folder of the new name in
/// the sandbox root (for a sandbox that follows its name), a vault or own
/// copies under the new name, a HOME that moves and is a link (moved by
/// hand: a relative link would point elsewhere) or that a delete with
/// data would refuse ([`folder_problem`]), or a new HOME that is, lies in
/// or holds another sandbox's HOME or a desktop Steam folder; a desktop
/// library list that cannot be read refuses with the read's code. Under
/// the sandbox's session lock, refused while a session may use the
/// sandbox ([`require_stopped`]), saves of it are pending
/// (`Code::SavePending`, `saves::pending`), its Steam is open on the host
/// or a host login of it is under way. The steps: HOME folder, overlay storage, the paths
/// of the prefix records, vault, own copies, and the config last; a
/// failed step undoes the ones before it (`Code::MoveFailed`), so the
/// sandbox stays usable under its old name, unless the config names the
/// new one already (a write that failed at its folder sync): then the
/// rename holds and its record stays until the next operation on the
/// sandbox finishes it ([`Journal::conclude`]). A rename of `sid` that was cut
/// short (its record left, `moves::intent`) is undone from what is on
/// disk first, or finished when the config already holds it;
/// `Code::MoveUnfinished` when it cannot be undone, while a root move cut
/// short names `sid` (renamed, the config would name a HOME the move left
/// behind), and while a prefix change that stopped half way names `sid`
/// (renamed, it could not be finished: its rows name sandboxes of the
/// config).
///
/// Once the config names the new name, every device list that names
/// `sid` names `new`, written after the config lock is released (the
/// auth store lock comes before it). A register that cannot be written
/// then is logged and the rename stands: the lists keep the old name and
/// the device loses the renamed sandbox. A sandbox that takes the old name
/// later, by an add or a rename, drops it from the lists first
/// (`auth::devices::forget_unknown`).
pub fn rename(ctx: &Ctx, sid: &Sid, new: &Sid) -> Result<SandboxConfig> {
    if let Some(problem) = name_problem(new) {
        return Err(field("name", problem));
    }
    let _lock = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    let cfg = config::load(ctx)?;
    moves::settle(
        ctx,
        &cfg,
        |r| matches!(&r.outcome, Done::Renamed { from, to } if from == sid || to == sid),
    )?;
    let cfg = config::load(ctx)?;
    let old = find(&cfg, sid)?.clone();
    moves::unfinished(ctx, &cfg, sid)?;
    // As for an add: no device list may open the sandbox through a name a
    // crash left behind.
    devices::forget_unknown(ctx, new)?;
    if new == sid {
        return Ok(old);
    }
    moves::copies_left(ctx, sid)?;
    let plan = plan(ctx, &cfg, &old, new)?;
    if let Some(game) = crate::prefix::unfinished_naming(ctx, sid.as_str()) {
        return Err(Error::new(
            Code::MoveUnfinished,
            format!(
                "{game}: a change of its prefix stopped half way and names {sid}; finish it \
                 (run the same change again) before the rename"
            ),
        ));
    }
    require_stopped(ctx, sid)?;
    // The record of pending saves is filed by name and does not follow.
    crate::saves::pending::refuse(ctx, sid)?;
    steam_closed(ctx, sid, &plan.old_home)?;
    let outcome = Done::Renamed {
        from: sid.clone(),
        to: new.clone(),
    };
    let mut journal =
        Journal::new(ctx, vec![sid.clone(), new.clone()], outcome).map_err(failed_move)?;
    let entry = match steps(ctx, &mut journal, &plan, sid, new).map_err(failed_move) {
        Ok(entry) => {
            journal.commit(&Unwatched);
            entry
        }
        Err(e) => {
            let cfg = journal.conclude(e)?;
            find(&cfg, new).cloned()?
        }
    };
    if let Err(e) = devices::rename_sandbox(ctx, sid, new) {
        log::warn!("{sid} renamed to {new}; device rights still name {sid}: {e}");
    }
    Ok(entry)
}

/// The progress of a rename's commit: a rename copies nothing, so the
/// commit has nothing to say.
struct Unwatched;

impl crate::run::Progress for Unwatched {
    fn step(&self, _line: &str) {}
}

/// Where the HOME of a rename is and goes, decided before anything moves.
struct Plan {
    old_home: std::path::PathBuf,
    new_home: std::path::PathBuf,
    /// The overlay key of the old HOME, resolved before it moves.
    old_key: String,
}

fn plan(ctx: &Ctx, cfg: &Config, old: &SandboxConfig, new: &Sid) -> Result<Plan> {
    if cfg.sandboxes.iter().any(|s| s.name == *new) {
        return Err(field("name", "a sandbox of this name exists"));
    }
    let old_home = cfg.home_dir(&ctx.paths, old)?;
    let mut renamed = old.clone();
    renamed.name = new.clone();
    let mut after = cfg.clone();
    after.sandboxes.retain(|s| s.name != old.name);
    let new_home = after
        .home_dir(&ctx.paths, &renamed)
        .map_err(|e| field("name", e.detail))?;
    if new_home != old_home {
        if fs::symlink_metadata(&new_home).is_ok() {
            return Err(field(
                "name",
                "the sandbox root holds a folder of this name already",
            ));
        }
        if let Some(problem) = link_problem(&old.name, &old_home) {
            return Err(field("name", problem));
        }
        // The folder that moves passes what a delete of it would, and
        // where it goes is no other HOME and no desktop Steam folder.
        let steam = adopt::steam_folders(ctx, cfg)?;
        let problem = folder_problem(&ctx.paths, cfg, &old.name, &old_home, &steam)
            .or_else(|| home_clash(&ctx.paths, &after, &new_home, &old.name))
            .or_else(|| adopt::steam_problem(&steam, &new_home).map(str::to_owned));
        if let Some(problem) = problem {
            return Err(field("name", problem));
        }
    }
    for (dir, what) in [
        (ctx.paths.saves_dir(), "a save vault"),
        (ctx.paths.own_dir(), "own copies"),
    ] {
        if fs::symlink_metadata(dir.join(new.as_str())).is_ok() {
            return Err(field("name", format!("{what} of this name exist already")));
        }
    }
    Ok(Plan {
        old_key: overlay::key(&paths::resolve(&old_home)),
        old_home,
        new_home,
    })
}

fn steps(
    ctx: &Ctx,
    journal: &mut Journal,
    plan: &Plan,
    sid: &Sid,
    new: &Sid,
) -> Result<SandboxConfig> {
    if plan.new_home != plan.old_home {
        let old_resolved = paths::resolve(&plan.old_home);
        if fs::symlink_metadata(&plan.old_home).is_ok() {
            journal.rename(&plan.old_home, &plan.new_home)?;
        }
        let new_resolved = paths::resolve(&plan.new_home);
        journal.rekey(&plan.old_key, &overlay::key(&new_resolved))?;
        journal.rebase(
            &paths::normalize(&plan.old_home),
            &paths::normalize(&plan.new_home),
        )?;
        if old_resolved != paths::normalize(&plan.old_home) {
            journal.rebase(&old_resolved, &new_resolved)?;
        }
    }
    for dir in [ctx.paths.saves_dir(), ctx.paths.own_dir()] {
        let from = dir.join(sid.as_str());
        if exists(&from) {
            journal.rename(&from, &dir.join(new.as_str()))?;
        }
    }
    config::update(ctx, |cfg| {
        if cfg.sandboxes.iter().any(|s| s.name == *new) {
            return Err(field("name", "a sandbox of this name exists"));
        }
        let entry = cfg
            .sandboxes
            .iter_mut()
            .find(|s| s.name == *sid)
            .ok_or_else(|| Error::new(Code::NotFound, format!("no sandbox {sid}")))?;
        entry.name = new.clone();
        Ok(entry.clone())
    })
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

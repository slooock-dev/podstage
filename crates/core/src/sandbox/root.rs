//! Move the sandbox root: the HOMEs the config derives from it, each with
//! its overlay storage under the key of its new HOME and the paths of the
//! prefix records, and the config last. Nothing else in the old root
//! moves.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::Sid;

use crate::config::{self, Config, field, folders};
use crate::error::{Error, Result};
use crate::locks::{self, Mode};
use crate::paths;
use crate::run::{Ctx, Progress};

use super::moves::{self, Done, Journal, failed_move};
use super::{
    adopt, folder_problem, home_clash, link_problem, overlay, require_no_session, steam_closed,
};

/// Points the sandbox root at `new_root` (absolute, resolved here) and
/// moves the HOMEs the config derives from the old root there; returns the
/// new root as written to the config.
///
/// A HOME is derived when its entry sets no absolute or `~` `home`: it is
/// `<root>/<name>` or `<root>/<home>`. Each moves on its own: a rename, on
/// another file system a copy (`cp -a`) whose source goes once everything
/// else holds. Nothing else below the old root is touched: a sandbox whose
/// `home` is set keeps it, wherever it lies, and every other entry stays.
/// The old root goes when it is empty afterwards (a failed `rmdir` is no
/// error); else `progress` says how many entries stayed in it.
///
/// Under the global lock exclusive (taken unless this thread holds it
/// so), refused while any session may run ([`require_no_session`]) or the
/// Steam of a sandbox whose HOME moves is open on the host or reserved by
/// a host login (`Code::SandboxSteamOpen`). `Code::Invalid` (field
/// `path`), with nothing moved, for a relative path, a root the folder
/// rule refuses ([`folders::root_problem`]), a new or old root that is,
/// lies in or holds a desktop Steam folder ([`adopt::steam_problem`]; a
/// library list that cannot be read refuses with the read's code), a new
/// root inside the old one, a HOME that moves and that a delete with data
/// would refuse ([`folder_problem`]) or whose folder is a link (moved by
/// hand: a relative link would point elsewhere), a new HOME that
/// `Config::home_dir` refuses, that is, lies in or holds another sandbox's
/// HOME after the move or a desktop Steam folder, and an entry at a new
/// HOME: every HOME is checked before the first move, else the ones moved
/// before a clash would vanish from every list. The same root, as
/// resolved, moves nothing.
///
/// Every step that fails is undone, the earlier ones too
/// (`Code::MoveFailed`), and the config is written last: a failed move
/// leaves every sandbox usable at its old place. A config write that
/// failed at its folder sync has the new root in place: the move holds
/// then, and its record and the sources of copies stay until the next
/// root move finishes them ([`Journal::conclude`]). A rename or root move
/// that was cut short (its record left, `moves::intent`) is undone from
/// what is on disk first, or finished when the config already holds it;
/// `Code::MoveUnfinished` when it cannot be undone.
pub fn move_root(ctx: &Ctx, new_root: &Path, progress: &dyn Progress) -> Result<PathBuf> {
    acceptable(ctx, new_root)?;
    let _global = match locks::global_held_here() {
        Some(Mode::Exclusive) => None,
        _ => Some(locks::global(ctx, Mode::Exclusive, locks::SESSION_WAIT)?),
    };
    // Every record: the exclusive global lock keeps every rename and start
    // out.
    moves::settle(ctx, &config::load(ctx)?, |_| true)?;
    let (old_root, plan) = match checked(ctx, new_root)? {
        Checked::Stays(target) => {
            progress.step("the sandbox root stays where it is");
            let text = utf8(&target)?;
            config::update(ctx, |c| {
                c.app.sandbox_root.clone_from(&text);
                Ok(())
            })?;
            return Ok(target);
        }
        Checked::Moves(old_root, plan) => (old_root, plan),
    };
    let target = plan.target.clone();
    let sids = plan.moves.iter().map(|m| m.sid.clone()).collect();
    let outcome = Done::Root {
        root: plan.target_text.clone(),
    };
    let mut journal = Journal::new(ctx, sids, outcome).map_err(failed_move)?;
    match steps(ctx, &mut journal, &plan, progress).map_err(failed_move) {
        Ok(()) => journal.commit(progress),
        Err(e) => {
            journal.conclude(e)?;
        }
    }
    leave(&old_root, progress);
    progress.step(&format!("the sandbox root is {}", target.display()));
    Ok(target)
}

/// Every refusal of [`move_root`] that changes nothing, for a front end
/// to answer before it starts the move. The caller holds no lock:
/// [`move_root`] checks again.
pub fn check_move_root(ctx: &Ctx, new_root: &Path) -> Result<()> {
    acceptable(ctx, new_root)?;
    checked(ctx, new_root).map(drop)
}

/// The refusals the path alone decides.
fn acceptable(ctx: &Ctx, new_root: &Path) -> Result<()> {
    if !new_root.is_absolute() {
        return Err(field("path", "must be an absolute path"));
    }
    if let Some(problem) = folders::root_problem(&ctx.paths, new_root) {
        return Err(field("path", problem));
    }
    Ok(())
}

fn utf8(target: &Path) -> Result<String> {
    target
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| field("path", "must be UTF-8"))
}

/// What a move that passed every refusal is.
enum Checked {
    /// The root resolves to the one configured: only its spelling is written.
    Stays(PathBuf),
    /// The resolved old root and the moves.
    Moves(PathBuf, Plan),
}

/// Every refusal that reads the config, the sessions and the folders.
fn checked(ctx: &Ctx, new_root: &Path) -> Result<Checked> {
    require_no_session(ctx)?;
    let cfg = config::load(ctx)?;
    let configured = paths::normalize(&cfg.sandbox_root(&ctx.paths)?);
    let old_root = paths::resolve(&configured);
    let target = paths::resolve(new_root);
    let target_text = utf8(&target)?;
    let steam = adopt::steam_folders(ctx, &cfg)?;
    if let Some(problem) = adopt::steam_problem(&steam, new_root) {
        return Err(field("path", problem));
    }
    if adopt::steam_problem(&steam, &configured).is_some() {
        return Err(field(
            "path",
            "the sandbox root now is, lies in or holds the desktop Steam's folder or one of \
             its library folders: its sandboxes are not moved",
        ));
    }
    if target == old_root {
        return Ok(Checked::Stays(target));
    }
    if target.starts_with(&old_root) {
        return Err(field("path", "lies inside the sandbox root"));
    }
    let plan = plan(
        ctx,
        &cfg,
        &configured,
        &old_root,
        &target,
        &target_text,
        &steam,
    )?;
    for m in &plan.moves {
        steam_closed(ctx, &m.sid, &m.home)?;
    }
    Ok(Checked::Moves(old_root, plan))
}

struct Plan {
    target: PathBuf,
    target_text: String,
    moves: Vec<Move>,
}

/// One derived HOME that moves.
struct Move {
    sid: Sid,
    /// The HOME as the config names it now.
    home: PathBuf,
    /// Its entry in the old root, resolved root, and as configured.
    from: PathBuf,
    written: PathBuf,
    /// Its place in the new root.
    to: PathBuf,
    /// The overlay key of the HOME now, resolved before it moves.
    old_key: String,
}

fn plan(
    ctx: &Ctx,
    cfg: &Config,
    configured: &Path,
    old_root: &Path,
    target: &Path,
    target_text: &str,
    steam: &adopt::SteamFolders,
) -> Result<Plan> {
    match fs::symlink_metadata(target) {
        Ok(meta) if !meta.is_dir() => return Err(field("path", "names a file")),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io("look at", target, &e)),
    }
    let mut after = cfg.clone();
    after.app.sandbox_root = target_text.to_owned();
    let mut moves = Vec::new();
    for (s, moved) in cfg.sandboxes.iter().zip(&after.sandboxes) {
        if s.home.starts_with('/') || s.home.starts_with('~') {
            continue;
        }
        let folder = if s.home.is_empty() {
            s.name.as_str()
        } else {
            s.home.as_str()
        };
        let home = cfg.home_dir(&ctx.paths, s)?;
        let new_home = after
            .home_dir(&ctx.paths, moved)
            .map_err(|e| field("path", e.detail))?;
        let from = old_root.join(folder);
        if let Some(problem) = link_problem(&s.name, &from) {
            return Err(field("path", problem));
        }
        let refuse =
            |problem: String| field("path", format!("the HOME of sandbox {}: {problem}", s.name));
        if let Some(problem) = folder_problem(&ctx.paths, cfg, &s.name, &home, steam) {
            return Err(refuse(problem));
        }
        // Checked against the config after the move: a clash is between a
        // new HOME and another new one or one that stays.
        let problem = home_clash(&ctx.paths, &after, &new_home, &s.name)
            .or_else(|| adopt::steam_problem(steam, &new_home).map(str::to_owned));
        if let Some(problem) = problem {
            return Err(refuse(format!("at the new root {problem}")));
        }
        let to = target.join(folder);
        match fs::symlink_metadata(&to) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io("look at", &to, &e)),
            Ok(_) => {
                return Err(refuse(
                    "the new root holds an entry of its folder's name already".to_owned(),
                ));
            }
        }
        moves.push(Move {
            sid: s.name.clone(),
            old_key: overlay::key(&paths::resolve(&home)),
            home,
            from,
            written: configured.join(folder),
            to,
        });
    }
    Ok(Plan {
        target: target.to_owned(),
        target_text: target_text.to_owned(),
        moves,
    })
}

fn steps(ctx: &Ctx, journal: &mut Journal, plan: &Plan, progress: &dyn Progress) -> Result<()> {
    for m in &plan.moves {
        if fs::symlink_metadata(&m.from).is_ok() {
            journal.create_dir(&plan.target)?;
            progress.step(&format!(
                "moving the HOME of {} to {}",
                m.sid,
                m.to.display()
            ));
            journal.relocate(&m.from, &m.to, progress)?;
        }
        journal.rekey(&m.old_key, &overlay::key(&paths::resolve(&m.to)))?;
        journal.rebase(&m.from, &m.to)?;
        if m.written != m.from {
            journal.rebase(&m.written, &m.to)?;
        }
    }
    config::update(ctx, |c| {
        c.app.sandbox_root.clone_from(&plan.target_text);
        Ok(())
    })
}

/// Removes the old root when the moves left it empty; else says how many
/// entries stay in it. A root that is gone or cannot be read says nothing.
fn leave(old_root: &Path, progress: &dyn Progress) {
    match fs::read_dir(old_root).map(Iterator::count) {
        Ok(0) => {
            // A failure leaves an empty folder, which harms nothing.
            let _ = fs::remove_dir(old_root);
        }
        Ok(1) => progress.step(&format!("1 other entry stays in {}", old_root.display())),
        Ok(n) => progress.step(&format!("{n} other entries stay in {}", old_root.display())),
        Err(_) => {}
    }
}

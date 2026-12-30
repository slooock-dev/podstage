//! The detach of a game from the desktop's prefix (R-PFX-05): a copy of
//! the desktop's folder at S, from a journal like every switch of
//! `prefix::switch`, and the check of an entry not written yet.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use podstage_proto::session_files::paths::{SAVES_DIR, VAULT_STATE};
use podstage_proto::session_files::{JournalOp, MoveMethod, Ordered};
use podstage_proto::{Code, GameId};

use super::checks::{env_free, no_users, pairs_inside, refused, switchable, vaults_settled};
use super::folders::World;
use super::gamedir::GameDir;
use super::journal;
use super::resume::{Carry, base_journal, finish, resume, started};
use super::steps::{self, Steps};
use super::survey::{ordered, pin_of, replaced_names};
use super::switch::{Switched, open};
use super::{backups, copy, desktop, guard, rows};
use crate::config::RawGame;
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::games::model::{Game, PrefixMode};
use crate::locks::GlobalGuard;
use crate::run::{Ctx, Progress};

/// Gives a game in the desktop's prefix a copy of it at S, copied and
/// verified, never moved: the desktop's folder is only read and never
/// listed as a backup. The vaults merge into the shared one; `own_files`
/// inside the folder are re-rooted into the copy and each sandbox's own
/// copy is renamed to the new key; the config drops the desktop's folder
/// and pins Proton, `desktop_appid` and `source` stay. A folder without a
/// Wine prefix gives an empty start.
///
/// Refused as `to_shared_with`, and with `LockBusy` while a game runs on
/// the desktop's prefix and `DesktopUsesPrefix` for a desktop process the
/// game's `host_lock` or the folder names; also with `carry`'s error.
/// `carry` runs under the guard after the refusals, before the copy is
/// planned (a `Carry` that returns no lines runs none). A detach that
/// stopped half way is finished by the same call.
pub fn detach_with(
    ctx: &Ctx,
    game: &GameId,
    carry: Carry,
    progress: &dyn Progress,
) -> Result<Switched> {
    let global = guard::global(ctx)?;
    detach_under(ctx, &global, game, carry, progress)
}

/// What [`detach_with`] of `raw`, an entry not in the config yet, would refuse
/// now, as if the config held it: a batch add asks before it writes the
/// entry in place, so a refused copy adds nothing. Takes no lock and
/// writes nothing; the detach after the write asks every question again
/// under its guard. A stopped change of the id refuses (`MoveUnfinished`).
pub fn check_detach(ctx: &Ctx, raw: &RawGame) -> Result<()> {
    let world = World::load_with(ctx, raw)?;
    let g = world.game(&raw.id)?;
    if let Some(why) = super::left_out(ctx, g) {
        return Err(refused(Code::MoveUnfinished, format!("{}: {why}", g.name)));
    }
    switchable(g, PrefixMode::Desktop)?;
    env_free(g)?;
    let desk = desktop_of(&world, g)?;
    let s_path = world.s(&g.id);
    guard::check_switch(ctx, &world, &[s_path.clone(), desk.clone()])?;
    if let Some(dir) = GameDir::open(ctx, &g.id, false)? {
        backups::read(&dir)?;
    }
    in_use(ctx, &world, g, &desk, &s_path)?;
    has_prefix(&world, g, &desk).map(|_| ())
}

/// The desktop's folder of `g`: `PrefixChangeFailed` for one that may not
/// be used, `NotSwitchable` for a game in a prefix of its own.
fn desktop_of(world: &World, g: &Game) -> Result<PathBuf> {
    rows::desktop_folder(world, g)
        .map_err(|why| {
            Error::new(
                Code::PrefixChangeFailed,
                format!("{}: the desktop's folder {why}; nothing moved", g.name),
            )
        })?
        .ok_or_else(|| {
            refused(
                Code::NotSwitchable,
                format!("{} runs in a prefix of its own", g.name),
            )
        })
}

/// The refusals of a detach over who uses the folders: a pair outside the
/// prefix, vaults not settled, a desktop process in the desktop's folder,
/// a process in S.
fn in_use(ctx: &Ctx, world: &World, g: &Game, desk: &Path, s_path: &Path) -> Result<()> {
    pairs_inside(g)?;
    vaults_settled(world, g)?;
    if let Some(hit) = desktop::hits(ctx, &[g]).first() {
        return Err(refused(
            Code::DesktopUsesPrefix,
            format!(
                "a desktop process uses {} (pid {})",
                desk.display(),
                hit.pid
            ),
        ));
    }
    no_users(ctx, &[s_path.to_path_buf()])
}

/// The desktop's folder holds a Wine prefix to copy; `PrefixChangeFailed`
/// for one that cannot be read.
fn has_prefix(world: &World, g: &Game, desk: &Path) -> Result<bool> {
    let cannot = |why: String| {
        refused(
            Code::PrefixChangeFailed,
            format!("the desktop's prefix {} {why}", desk.display()),
        )
    };
    match world.open_walked(&g.id, desk).map_err(cannot)? {
        Some(f) => copy::has_prefix(&f).map_err(|e| cannot(format!("cannot be read ({e})"))),
        None => Ok(false),
    }
}

fn detach_under(
    ctx: &Ctx,
    global: &GlobalGuard,
    game: &GameId,
    carry: Carry,
    progress: &dyn Progress,
) -> Result<Switched> {
    let (world, dir) = open(ctx, game)?;
    let g = world.game(game)?;
    if let Some(j) = started(ctx, &dir, g, JournalOp::Detach)? {
        return resume(ctx, global, &world, g, &dir, j, progress);
    }
    switchable(g, PrefixMode::Desktop)?;
    env_free(g)?;
    let desk = desktop_of(&world, g)?;
    let s_path = world.s(game);
    let _held = guard::for_switch(ctx, global, &world, &[s_path.clone(), desk.clone()])?;
    backups::read(&dir)?;
    in_use(ctx, &world, g, &desk, &s_path)?;
    let carried = carry(&world.cfg, g)?;
    let has = has_prefix(&world, g, &desk)?;
    let stamp = super::stamp(ctx);
    let (replaced, vault_replaced) = replaced_names(&world, &dir, game, &stamp);
    let mut vaults = Vec::new();
    let mut roots = Vec::new();
    let mut newest: Option<(std::time::SystemTime, String)> = None;
    let root = g.prefix().root().unwrap_or_default().to_owned();
    for place in &world.places {
        let n = place.sid.to_string();
        vaults.push((n.clone(), world.v(&n, game).to_string_lossy().into_owned()));
        roots.push((n.clone(), root.clone()));
        let parts = [
            OsStr::new(SAVES_DIR),
            OsStr::new(n.as_str()),
            OsStr::new(game.as_str()),
        ];
        if let Ok(v) = Folder::open_beneath(&world.data, &parts, false)
            && let Ok(Some(meta)) = v.lstat(OsStr::new(VAULT_STATE))
            && newest.as_ref().is_none_or(|(t, _)| meta.mtime > *t)
        {
            newest = Some((meta.mtime, n.clone()));
        }
    }
    let (own, own_files) = steps::own_moves(ctx, &world, g, &desk);
    let mut j = base_journal(ctx, g, JournalOp::Detach, stamp);
    j.sandbox = Some(String::new());
    j.source = Some(desk.to_string_lossy().into_owned());
    j.method = Some(if has {
        MoveMethod::Copy
    } else {
        MoveMethod::Empty
    });
    j.replaced = Some(replaced);
    j.vault_replaced = Some(vault_replaced);
    j.others = Some(Ordered(Vec::new()));
    j.vaults = Some(ordered(vaults));
    j.roots = Some(ordered(roots));
    j.new_root = Some(world.new_root(game));
    j.pin = Some(pin_of(ctx, &world, g, None)?);
    j.count = Some(u64::from(has));
    j.state_from = Some(newest.map(|(_, n)| n).unwrap_or_default());
    j.own = Some(own);
    j.own_files = Some(own_files);
    journal::begin(&dir, g, &j)?;
    super::say(
        progress,
        game,
        &if has {
            format!("copying the desktop's prefix {}", desk.display())
        } else {
            format!(
                "{} holds no Wine prefix, the shared prefix starts empty",
                desk.display()
            )
        },
    );
    finish(
        &Steps {
            ctx,
            world: &world,
            game: g,
            dir: &dir,
            progress,
        },
        j,
        false,
        carried,
    )
}

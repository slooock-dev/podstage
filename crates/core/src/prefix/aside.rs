//! The set-aside of a listed backup at a sandbox's own prefix: renamed to
//! `<P(n)>.backup-<stamp>` and listed there, so the sandbox runs a prefix
//! of its own and the backup stays.

use super::backups::{locked, present, read, spot, write};
use super::folders::{World, aside_of};
use super::gamedir::GameDir;
use super::journal::{self};
use super::rows;
use crate::error::{Error, Result};
use crate::games::model::Game;
use crate::run::Ctx;
use podstage_proto::session_files::{JournalOp, JournalStep, Ordered, SwitchFile};
use podstage_proto::{Code, Sid};
use std::ffi::OsStr;
use std::io;
use std::path::Path;

/// Sets the backup of `game` listed at its own prefix P(n) of `sandbox`
/// aside before a carry moves the game's prefix there (R-PFX-05): a
/// finished `carry` journal first, then the rename to `<P(n)>.backup-T`,
/// then the list names the new place. A kill after the rename is finished
/// by the next call from that journal; a listed backup whose folder is
/// gone leaves the list. Returns the new path, None when nothing is
/// listed there. The caller holds the guard of the sandbox's prefixes.
pub fn set_aside(ctx: &Ctx, game: &Game, sandbox: &Sid) -> Result<Option<String>> {
    let world = World::load(ctx)?;
    let place = world
        .place(sandbox.as_str())
        .ok_or_else(|| Error::new(Code::NotFound, format!("no sandbox {sandbox}")))?;
    let Some(own) = world.p(&place.home, game) else {
        return Ok(None);
    };
    let Some(dir) = GameDir::open(ctx, &game.id, false)? else {
        return Ok(None);
    };
    let _lock = locked(&dir)?;
    relist_carries(&dir, &world, game)?;
    let mut entries = read(&dir)?;
    let own_text = own.to_string_lossy().into_owned();
    // Resolved, as the carry asks: the list may spell the HOME through a link.
    let own_real = crate::fsx::canonicalize_lax(&own);
    let Some(at) = entries
        .iter()
        .position(|e| crate::fsx::canonicalize_lax(Path::new(&e.path)) == own_real)
    else {
        return Ok(None);
    };
    let stamp = super::stamp(ctx);
    let new = aside_of(&own, &stamp);
    let new_text = new.to_string_lossy().into_owned();
    let j = SwitchFile {
        op: JournalOp::Carry,
        game: game.id.to_string(),
        sandbox: Some(sandbox.to_string()),
        source: None,
        method: None,
        step: JournalStep::Done,
        stamp,
        replaced: None,
        vault_replaced: None,
        others: None,
        kept: None,
        kept_why: None,
        vaults: None,
        roots: None,
        new_root: None,
        pin: None,
        kind: super::kind_text(game.kind).to_owned(),
        count: None,
        at: Some(super::now_iso(ctx)),
        state_from: None,
        own: None,
        own_files: None,
        aside: Some(Ordered(vec![(own_text.clone(), new_text.clone())])),
        save_sync: None,
        copier: None,
        error: None,
        busy: None,
        extra: Default::default(),
    };
    journal::archive(&dir, &j)?;
    let spot = spot(&place.home, &own).ok_or_else(|| Error::new(Code::Internal, "no spot"))?;
    let parent = match spot.parent() {
        Ok(p) => Some(p),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(Error::io("open", &own, &e)),
    };
    let new_name = OsStr::new(new.file_name().unwrap_or_default());
    match parent {
        Some(parent) if parent.lstat(spot.name()).ok().flatten().is_some() => {
            parent
                .rename(spot.name(), &parent, new_name)
                .map_err(|e| Error::io("rename", &own, &e))?;
            parent.sync().map_err(|e| Error::io("sync", &own, &e))?;
            entries[at].path = new_text.clone();
            write(&dir, &entries)?;
            Ok(Some(new_text))
        }
        _ => {
            entries.remove(at);
            write(&dir, &entries)?;
            Ok(None)
        }
    }
}

/// Finishes the set-asides of earlier carries whose list was not written:
/// an entry still at a carry journal's key whose new name exists moves to
/// that name. The entry and the key compare resolved, as [`set_aside`]
/// compares: missed for a list that spells the HOME through a link, the
/// entry stays at P(n), where the carry put the live prefix, and the next
/// set-aside renames that prefix aside.
pub(super) fn relist_carries(dir: &GameDir, world: &World, game: &Game) -> Result<()> {
    let mut entries = read(dir)?;
    let mut changed = false;
    for j in journal::history(dir, &game.id)
        .iter()
        .filter(|j| j.op == JournalOp::Carry)
    {
        for (key, value) in rows::carry_asides(j, world, game) {
            let key_real = crate::fsx::canonicalize_lax(Path::new(&key));
            let Some(at) = entries
                .iter()
                .position(|e| crate::fsx::canonicalize_lax(Path::new(&e.path)) == key_real)
            else {
                continue;
            };
            // A target that cannot be looked at refuses: read as absent,
            // the set-aside would rename the carried live prefix aside.
            let exists = match world
                .places
                .iter()
                .find_map(|p| spot(&p.home, Path::new(&value)))
            {
                Some(s) => present(&s).map_err(|e| Error::io("look at", &s.path(), &e))?,
                None => false,
            };
            if exists {
                entries[at].path = value.clone();
                changed = true;
            }
        }
    }
    if changed {
        write(dir, &entries)?;
    }
    Ok(())
}

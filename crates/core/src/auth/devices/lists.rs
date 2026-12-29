//! The lists of the register following the sandboxes they name: a rename,
//! a delete and an add of a sandbox. Each runs after (rename, delete) or
//! before (add) its config write, outside the config lock (the store lock
//! comes before it).
//!
//! With a store, every look at the lists is under the store lock: a
//! rights edit holds it from its config read to its write, so a rename or
//! a delete waits for it and then sees the name it saved. A look without
//! the lock would miss that name, and the list would keep a stale name
//! (opening a sandbox created later under it) or lose the renamed one,
//! silently. Without a store no list exists and nothing is locked or
//! created: a delete without data touches nothing of the state.

use std::fs;
use std::io;

use podstage_proto::{Code, Sid};

use super::super::rights::Sandboxes;
use super::{FILE, Store, load, save};
use crate::config;
use crate::error::{Error, Result};
use crate::run::Ctx;

/// Renames sandbox `old` to `new` in every device's list; a list that
/// holds both keeps one. Called by the sandbox rename after its config
/// write committed: a crash in between leaves `old` in the lists, a name
/// that matches nothing until a sandbox takes it again, and the add drops
/// it then ([`forget_unknown`]). Writes nothing when no list names `old`.
pub fn rename_sandbox(ctx: &Ctx, old: &Sid, new: &Sid) -> Result<()> {
    each_list(ctx, |list| {
        let Some(at) = list.iter().position(|s| s == old) else {
            return false;
        };
        if list.contains(new) {
            list.remove(at);
        } else {
            list[at] = new.clone();
        }
        true
    })
}

/// Drops sandbox `name` from every device's list; a list left empty opens
/// none, never every sandbox. Called by the sandbox delete after its
/// config write committed, with the crash case of [`rename_sandbox`].
/// Writes nothing when no list names it.
pub fn drop_sandbox(ctx: &Ctx, name: &Sid) -> Result<()> {
    each_list(ctx, |list| dropped(list, name))
}

/// Drops `name` from every list while no sandbox has it: called by the
/// sandbox add before its config write, so a new sandbox opens only for
/// the devices given it afterwards and for every device that opens all.
/// A list names a sandbox that does not exist only after a crash between
/// a rename's or a delete's config write and its register write. Judged
/// under the store lock against the config as it is then: a rights edit
/// checks its list against the config under the same lock, so none saves
/// the name in between, and an add of the same name that committed first
/// keeps the rights given to it since.
pub fn forget_unknown(ctx: &Ctx, name: &Sid) -> Result<()> {
    if !stored(ctx)? {
        return Ok(());
    }
    let _lock = super::super::lock(ctx)?;
    if config::load(ctx)?.sandboxes.iter().any(|s| &s.name == name) {
        return Ok(());
    }
    let mut store = load(ctx)?;
    if changed(&mut store, &|list| dropped(list, name)) {
        save(ctx, &store)
    } else {
        Ok(())
    }
}

fn dropped(list: &mut Vec<Sid>, name: &Sid) -> bool {
    let before = list.len();
    list.retain(|s| s != name);
    list.len() != before
}

/// Runs `change` on every device's list under the store lock and writes
/// the store when one of them reports a change.
fn each_list(ctx: &Ctx, change: impl Fn(&mut Vec<Sid>) -> bool) -> Result<()> {
    if !stored(ctx)? {
        return Ok(());
    }
    let _lock = super::super::lock(ctx)?;
    let mut store = load(ctx)?;
    if changed(&mut store, &change) {
        save(ctx, &store)
    } else {
        Ok(())
    }
}

/// `devices.json` exists. Only a missing file is false: a file that cannot
/// be looked at is the lock's or the read's error, never "no store".
fn stored(ctx: &Ctx) -> Result<bool> {
    match fs::symlink_metadata(super::super::file(ctx, FILE)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::new(
            Code::Internal,
            format!("devices.json cannot be looked at: {e}"),
        )),
    }
}

fn changed(store: &mut Store, change: &impl Fn(&mut Vec<Sid>) -> bool) -> bool {
    let mut any = false;
    for record in &mut store.devices {
        if let Sandboxes::Only(list) = &mut record.sandboxes {
            any |= change(list);
        }
    }
    any
}

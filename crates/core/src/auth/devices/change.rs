//! What changes a device of the register or ends it: its name, its right and
//! its sandboxes, a removal and a sign-out, each under the store lock.
//!
//! A managing device that ends or gets less takes the open ways in with it
//! ([`end_grants`]).

use std::collections::HashSet;

use podstage_proto::DeviceId;
use podstage_proto::api::{DeviceKind, DeviceRight};

use super::super::rights::Sandboxes;
use super::super::{Hash, handover, invite, lock, requests};
use super::{Device, Record, load, not_found, save, valid_name};
use crate::config;
use crate::error::Result;
use crate::run::Ctx;

/// Ends what lets somebody in without another word of the host: the live
/// invite, the invites of a handover and every allowed request nobody picked
/// up. None names its giver, so one the host made ends as well. Called under the store lock
/// and before the register is written: a failure in between keeps the
/// device and no way in.
fn end_grants(ctx: &Ctx) -> Result<()> {
    invite::end(ctx)?;
    handover::invites::end(ctx)?;
    requests::end_allowed(ctx)
}

/// Removes device `id` and with it every token and its certificate, and
/// with a device that only plays the Moonlight devices it paired, in one
/// write; the next `verify` of any token and `by_cert` of a
/// certificate are None. What another podstage left for it goes too
/// (`handover::offers`). With one that manages the open ways in go too
/// ([`end_grants`]). `Code::NotFound` when no device has this id.
pub fn revoke(ctx: &Ctx, id: &DeviceId) -> Result<()> {
    remove(ctx, |all| all.iter().position(|d| &d.id == id))
}

/// As [`revoke`] for the device whose id is `key`, else the one named
/// `key`. Both are looked up under the lock: a name looked up before it
/// may name another device by the time the store is written.
pub fn revoke_by_id_or_name(ctx: &Ctx, key: &str) -> Result<()> {
    remove(ctx, |all| by_id_or_name(all, key))
}

fn by_id_or_name(all: &[Record], key: &str) -> Option<usize> {
    all.iter()
        .position(|d| d.id.as_str() == key)
        .or_else(|| all.iter().position(|d| d.name == key))
}

/// Removes the device `pick` finds in the store, under the lock.
fn remove(ctx: &Ctx, pick: impl FnOnce(&[Record]) -> Option<usize>) -> Result<()> {
    let _lock = lock(ctx)?;
    let mut store = load(ctx)?;
    let i = pick(&store.devices).ok_or_else(not_found)?;
    if store.drop_device(i) {
        end_grants(ctx)?;
    }
    handover::offers::keep_known(ctx, &store)?;
    save(ctx, &store)
}

/// Gives device `id` the name `name`, under the rules of a new device's
/// name; another device's name gets a suffix, the device's own does not.
/// `Code::BadDevice` for a refused name, `Code::NotFound` for an unknown
/// id.
pub fn rename(ctx: &Ctx, id: &DeviceId, name: &str) -> Result<Device> {
    patch(
        ctx,
        id,
        Change {
            name: Some(name),
            ..Change::default()
        },
    )
}

/// Sets the sandboxes the device whose id is `key`, else the one named
/// `key`, may open (both looked up under the lock). A list names
/// configured sandboxes only, repeats dropped: `Code::Invalid` (field
/// `sandboxes`) for another name, so a list cannot grant a sandbox
/// created later under a name it held. `Code::NotFound` when `key` names
/// no device.
pub fn set_sandboxes(ctx: &Ctx, key: &str, sandboxes: Sandboxes) -> Result<Device> {
    let change = Change {
        sandboxes: Some(sandboxes),
        ..Change::default()
    };
    edit(ctx, |all| by_id_or_name(all, key), change)
}

/// Sets the right of the device whose id is `key`, else the one named
/// `key`. Who may raise one is the caller's to check (`ops::devices`).
pub fn set_right(ctx: &Ctx, key: &str, right: DeviceRight) -> Result<Device> {
    let change = Change {
        right: Some(right),
        ..Change::default()
    };
    edit(ctx, |all| by_id_or_name(all, key), change)
}

/// What [`patch`] changes; None keeps a field.
#[derive(Debug, Clone, Default)]
pub struct Change<'a> {
    pub name: Option<&'a str>,
    pub sandboxes: Option<Sandboxes>,
    pub right: Option<DeviceRight>,
}

/// Changes device `id` in one write, under the rules of [`rename`],
/// [`set_sandboxes`] and [`set_right`]; a refused field writes none.
/// `Code::Invalid` (field `right`) for a Moonlight device that shall
/// manage. A device that managed and does less afterwards, in its right or
/// its sandboxes, leaves no way in open ([`end_grants`]) and loses what
/// another podstage offers it (`handover::offers`).
pub fn patch(ctx: &Ctx, id: &DeviceId, change: Change) -> Result<Device> {
    edit(ctx, |all| all.iter().position(|d| &d.id == id), change)
}

fn edit(
    ctx: &Ctx,
    pick: impl FnOnce(&[Record]) -> Option<usize>,
    change: Change,
) -> Result<Device> {
    let Change {
        name,
        sandboxes,
        right,
    } = change;
    let name = name.map(valid_name).transpose()?;
    let _lock = lock(ctx)?;
    let mut store = load(ctx)?;
    let i = pick(&store.devices).ok_or_else(not_found)?;
    // Read under the store lock, which comes before the config's: a
    // sandbox renamed or removed after this read is followed by its rename
    // or delete, which takes this lock before it looks at a list (`lists`).
    let sandboxes = sandboxes.map(|s| configured(ctx, s)).transpose()?;
    let name = name.map(|n| store.unique_name(&n, Some(&store.devices[i].id)));
    let record = &mut store.devices[i];
    let (managed, opened) = (record.right().manages(), record.sandboxes.clone());
    if let Some(right) = right {
        if record.kind == DeviceKind::Web {
            record.set_right(right);
        } else if right.manages() {
            return Err(config::field("right", "a Moonlight device only plays"));
        }
    }
    if let Some(name) = name {
        record.name = name;
    }
    if let Some(sandboxes) = sandboxes {
        record.sandboxes = sandboxes;
    }
    if managed && !(record.right().manages() && record.sandboxes.covers(&opened)) {
        handover::offers::end_of(ctx, &record.id)?;
        end_grants(ctx)?;
    }
    let device = store.public(&store.devices[i]);
    save(ctx, &store)?;
    Ok(device)
}

/// `sandboxes` with every name a configured sandbox and no repeats;
/// `Code::Invalid` (field `sandboxes`) names the others.
pub(crate) fn configured(ctx: &Ctx, sandboxes: Sandboxes) -> Result<Sandboxes> {
    let Sandboxes::Only(list) = sandboxes else {
        return Ok(Sandboxes::All);
    };
    let cfg = config::load(ctx)?;
    let mut seen = HashSet::new();
    let mut unknown = Vec::new();
    let mut kept = Vec::new();
    for sid in list {
        if !cfg.sandboxes.iter().any(|s| s.name == sid) {
            unknown.push(sid.to_string());
        } else if seen.insert(sid.clone()) {
            kept.push(sid);
        }
    }
    if !unknown.is_empty() {
        return Err(config::field(
            "sandboxes",
            format!("no sandbox {}", unknown.join(", ")),
        ));
    }
    Ok(Sandboxes::Only(kept))
}

/// `sandboxes` without the names no sandbox has any more: for a list
/// [`configured`] passed before a wait. Emptied, it opens none.
pub(crate) fn still_configured(ctx: &Ctx, sandboxes: Sandboxes) -> Result<Sandboxes> {
    let Sandboxes::Only(mut list) = sandboxes else {
        return Ok(Sandboxes::All);
    };
    let cfg = config::load(ctx)?;
    list.retain(|sid| cfg.sandboxes.iter().any(|s| &s.name == sid));
    Ok(Sandboxes::Only(list))
}

/// Ends the sign-in of `token` alone: the device's other tokens (a linked
/// client) stay valid, and the device goes with its last token, as by
/// [`revoke`]. A token no device holds changes nothing.
pub fn sign_out(ctx: &Ctx, token: &str) -> Result<()> {
    let want = Hash::of(token);
    let _lock = lock(ctx)?;
    let mut store = load(ctx)?;
    let Some(i) = store
        .devices
        .iter()
        .position(|d| d.hashes.iter().any(|h| want.matches(h)))
    else {
        return Ok(());
    };
    store.devices[i].hashes.retain(|h| !want.matches(h));
    if store.devices[i].hashes.is_empty() {
        if store.drop_device(i) {
            end_grants(ctx)?;
        }
        handover::offers::keep_known(ctx, &store)?;
    }
    save(ctx, &store)
}

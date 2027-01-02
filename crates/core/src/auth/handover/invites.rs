//! The invites a podstage makes for the devices it takes over:
//! `handover_invites.json`.
//!
//! An invite is a code of 256 random bits, stored as its hash, good for one
//! sign-in within 30 days. Many are open at once, and none counts tries: no
//! guess reaches 256 bits. They end like the ordinary invite when a device
//! that manages goes or gets less (`devices::end_grants`), and their
//! sandbox lists follow a rename and a removal the same way.

use podstage_proto::Code;
use podstage_proto::api::DeviceRight;
use serde::{Deserialize, Serialize};

use super::{CODE_LEN, DEVICES_MAX, Entry, TTL};
use crate::auth::devices::{self, ListChange, in_list};
use crate::auth::rights::{Grant, Sandboxes};
use crate::auth::{Hash, Secret, invite, lock, new_secret, remove};
use crate::config;
use crate::error::{Error, Result};
use crate::run::Ctx;

pub(in crate::auth) const FILE: &str = "handover_invites.json";

/// An open invite.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    hash: Hash,
    /// The new device's name. Not the one it signs in with: the page that
    /// took it over named this one.
    name: String,
    expires: u64,
    /// The certificate of the podstage the device comes from: taking it over
    /// again replaces its open invite.
    from: Hash,
    /// Written for a device that will manage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    right: Option<DeviceRight>,
    /// Written for a list only.
    #[serde(default, skip_serializing_if = "Sandboxes::is_all")]
    sandboxes: Sandboxes,
}

impl Entry for Record {
    const FILE: &'static str = FILE;

    fn expires(&self) -> u64 {
        self.expires
    }
}

/// A device to take over: its name here and what it gets.
#[derive(Debug, Clone)]
pub struct Wanted {
    pub name: String,
    pub grant: Grant,
}

/// Whether `code` has the form of a handover's invite: its length, which no
/// other code has.
pub(in crate::auth) fn is_code(code: &str) -> bool {
    code.len() == CODE_LEN
}

/// An invite for each of `wanted`, in their order, all or none. `from` is
/// the SHA-256 of the other podstage's certificate. The caller checks who
/// lets a device manage (`ops::handover`); a giver that is gone or only
/// plays by now is refused ([`devices::may_grant`]). `too_many` when more
/// than `handover_devices_max` would be open.
pub fn create(ctx: &Ctx, from: &[u8; 32], wanted: Vec<Wanted>) -> Result<Vec<Secret>> {
    let from = Hash(*from);
    let codes = wanted
        .iter()
        .map(|_| new_secret())
        .collect::<Result<Vec<_>>>()?;
    let _lock = lock(ctx)?;
    let now = ctx.unix_secs();
    let mut open = super::load::<Record>(ctx, now).entries;
    for (wanted, code) in wanted.into_iter().zip(&codes) {
        let Wanted { name, grant } = wanted;
        devices::may_grant(ctx, grant.by.as_ref())?;
        let name = devices::valid_name(&name)?;
        open.retain(|r| r.name != name || !r.from.matches(&from));
        open.push(Record {
            hash: Hash::of(code.as_str()),
            name,
            expires: now + TTL,
            from: from.clone(),
            right: grant.right.manages().then_some(grant.right),
            sandboxes: devices::configured(ctx, grant.sandboxes)?,
        });
    }
    if open.len() > DEVICES_MAX {
        return Err(Error::new(
            Code::TooMany,
            "too many devices have yet to sign in; withdraw their invites first",
        ));
    }
    super::save(ctx, open)?;
    Ok(codes)
}

/// Takes the invites of `codes` back and tells how many of them were open no
/// more: used, or ended since they were made.
pub fn undo(ctx: &Ctx, codes: &[Secret]) -> Result<usize> {
    let gone: Vec<Hash> = codes.iter().map(|c| Hash::of(c.as_str())).collect();
    let _lock = lock(ctx)?;
    let mut open = super::load::<Record>(ctx, ctx.unix_secs()).entries;
    let before = open.len();
    open.retain(|r| !gone.iter().any(|h| h.matches(&r.hash)));
    let back = before - open.len();
    super::save(ctx, open)?;
    Ok(codes.len().saturating_sub(back))
}

/// The token of a new device for `code`, under the store lock its caller
/// holds. `no_invite` for a code that is wrong, used, expired or withdrawn
/// alike; it costs an ordinary invite no try. The invite is spent before the
/// device is written, so the code is good once also when that fails.
pub(in crate::auth) fn redeem(ctx: &Ctx, code: &str) -> Result<Secret> {
    let now = ctx.unix_secs();
    let mut store = devices::load(ctx)?;
    let mut open = super::load::<Record>(ctx, now).entries;
    let want = Hash::of(code);
    // Every hash is compared, as in the token check.
    let mut hit = None;
    for (i, record) in open.iter().enumerate() {
        if want.matches(&record.hash) {
            hit = Some(i);
        }
    }
    let Some(hit) = hit else {
        return Err(invite::no_invite("no invite of a handover has this code"));
    };
    let record = open.remove(hit);
    let token = new_secret()?;
    super::save(ctx, open)?;
    let grant = Grant {
        right: record.right.unwrap_or(DeviceRight::Play),
        sandboxes: record.sandboxes,
        by: None,
    };
    store.add(&record.name, Hash::of(token.as_str()), now, grant)?;
    devices::save(ctx, &store)?;
    Ok(token)
}

/// How many devices have yet to sign in. Takes no lock.
pub fn open(ctx: &Ctx) -> usize {
    super::load::<Record>(ctx, ctx.unix_secs()).entries.len()
}

/// Ends every open invite.
pub fn withdraw(ctx: &Ctx) -> Result<()> {
    let _lock = lock(ctx)?;
    end(ctx)
}

/// [`withdraw`] under the store lock its caller holds.
pub(in crate::auth) fn end(ctx: &Ctx) -> Result<()> {
    remove(ctx, FILE)
}

/// Runs `change` on the lists of the open invites, under the store lock its
/// caller holds.
pub(in crate::auth) fn follow(ctx: &Ctx, change: &ListChange) -> Result<()> {
    let mut open = super::load::<Record>(ctx, ctx.unix_secs()).entries;
    let mut any = false;
    for record in &mut open {
        any |= in_list(&mut record.sandboxes, change);
    }
    if any { super::save(ctx, open) } else { Ok(()) }
}

/// Drops what is expired, under the store lock its caller holds.
pub(super) fn prune(ctx: &Ctx) -> Result<()> {
    let live = super::load::<Record>(ctx, ctx.unix_secs());
    if live.stale {
        super::save(ctx, live.entries)?;
    }
    Ok(())
}

/// A certificate's SHA-256 from its 64 lowercase hex digits; `invalid`
/// (field `cert`) for other text.
pub fn certificate(hex: &str) -> Result<[u8; 32]> {
    crate::fsx::unhex(hex)
        .ok_or_else(|| config::field("cert", "is the SHA-256 of a certificate, 64 hex digits"))
}

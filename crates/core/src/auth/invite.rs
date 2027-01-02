//! The one-time invite: `invite.json`.
//!
//! One invite is live at a time; a new one replaces it. Wrong tries count
//! against the live invite, whatever code they name (a wrong code names
//! none), and the fifth deletes it. An invite file that does not read is
//! no invite: a redeem answers `no_invite` and removes it, a new invite
//! replaces it. Nobody is let in by a file that cannot be read.
//!
//! The codes of a handover are redeemed here too, by their length; they are
//! invites of their own (`handover::invites`).

use podstage_proto::api::{DeviceRight, limits};
use podstage_proto::{Code, DeviceId};
use serde::{Deserialize, Serialize};

use super::devices::{self, ListChange, in_list};
use super::rights::{Grant, Sandboxes};
use super::{Hash, SCHEMA, Secret, handover};
use crate::error::{Error, Result};
use crate::run::Ctx;

pub(super) const FILE: &str = "invite.json";

/// Life of an invite, seconds: the contract's `invite_ttl_s`.
const TTL: u64 = limits::INVITE_TTL_S;

/// Wrong tries that delete the live invite: the contract's `invite_tries`.
const MAX_TRIES: u64 = limits::INVITE_TRIES;

/// The characters of a code: no `I`, `L`, `O`, `0`, `1`, which read alike.
const ALPHABET: &[u8; 31] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

const CODE_LEN: usize = 6;

/// A new invite. `device`: the name of the device a link invite adds a
/// token to; None for an invite of a new device.
#[derive(Debug)]
pub struct Invite {
    pub code: Secret,
    /// Unix seconds.
    pub expires: u64,
    pub device: Option<String>,
}

/// `invite.json`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: u32,
    hash: Hash,
    expires: u64,
    tries: u32,
    /// The device a link invite adds a token to.
    link: Option<DeviceId>,
    /// Written for an invite that lets a device manage; None, also in a
    /// file of 0.11, lets it play.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    right: Option<DeviceRight>,
    /// The sandboxes of the new device; written for a list only.
    #[serde(default, skip_serializing_if = "Sandboxes::is_all")]
    sandboxes: Sandboxes,
}

pub(super) fn no_invite(detail: &str) -> Error {
    Error::new(Code::NoInvite, detail)
}

/// A new code of 6 characters of [`ALPHABET`], each drawn uniformly.
fn new_code() -> Result<String> {
    (0..CODE_LEN)
        .map(|_| {
            let i = super::below(ALPHABET.len() as u32)?;
            Ok(char::from(ALPHABET[i as usize]))
        })
        .collect()
}

/// Upper case, spaces and dashes removed: `ab3-k7m` is `AB3K7M`.
fn normalise(code: &str) -> String {
    code.chars()
        .filter(|c| *c != ' ' && *c != '-')
        .collect::<String>()
        .to_uppercase()
}

/// A new invite valid for 900 s; it replaces the live one, and with it
/// its tries. `link` makes it a link invite of that device: its redeem
/// adds a token to the device instead of creating one. The caller passes
/// the id of the device it authenticated, never one from a request body,
/// which would hand that device's access to whoever holds the code.
/// `Code::BadDevice` when no device has the id; a store that cannot be
/// read refuses a link invite. `grant` is what a new device gets; the
/// caller checks who grants manage (`ops::devices`), and a name that is no
/// sandbox refuses (`Code::Invalid`, field `sandboxes`). A link invite
/// takes none: its token gets what the device has. A giver that is gone or
/// only plays by now is refused ([`devices::may_grant`]).
pub fn create(ctx: &Ctx, link: Option<&DeviceId>, grant: Grant) -> Result<Invite> {
    let code = new_code()?;
    let expires = ctx.unix_secs() + TTL;
    let _lock = super::lock(ctx)?;
    devices::may_grant(ctx, grant.by.as_ref())?;
    let device = match link {
        Some(id) => Some(
            devices::load(ctx)?
                .name_of(id)
                .ok_or_else(|| Error::new(Code::BadDevice, "no device with this id"))?,
        ),
        None => None,
    };
    let grant = link.map_or(grant, |_| Grant::of(DeviceRight::Play));
    let record = Record {
        schema: SCHEMA,
        hash: Hash::of(&code),
        expires,
        tries: 0,
        link: link.cloned(),
        right: grant.right.manages().then_some(grant.right),
        sandboxes: devices::configured(ctx, grant.sandboxes)?,
    };
    super::write(ctx, FILE, &record)?;
    Ok(Invite {
        code: Secret(code),
        expires,
        device,
    })
}

/// Exchanges the live invite's code for a new token: of a new device
/// named `device`, or, for a link invite, of the linked device, which
/// keeps its name. A bad device name is refused first (`bad_device`) and
/// spends no try, also for a link invite: the answer must not tell which
/// kind is live. A store that cannot be read refuses before the code is
/// looked at, so it spends no try either. A wrong code spends a try
/// (`bad_code`); a missing, expired or unreadable invite is `no_invite`.
/// Success deletes the invite, and so does a link invite whose device is
/// gone or manages (`no_invite`). The token is in the answer and nowhere
/// else. A code of a handover's length is one of those
/// ([`handover::invites`]) and never touches the live invite.
pub fn redeem(ctx: &Ctx, code: &str, device: &str) -> Result<Secret> {
    let name = devices::valid_name(device)?;
    let _lock = super::lock(ctx)?;
    if handover::invites::is_code(code) {
        return handover::invites::redeem(ctx, code);
    }
    let now = ctx.unix_secs();
    let mut store = devices::load(ctx)?;
    let invite = take(ctx, code, now)?;
    let token = super::new_secret()?;
    let hash = Hash::of(token.as_str());
    // Spent before the device is written or looked up: a code is good
    // once, also when what follows fails.
    super::remove(ctx, FILE)?;
    match invite.link {
        Some(id) => {
            if !store.link(&id, hash) {
                return Err(no_invite("the device of this invite takes no sign-in"));
            }
        }
        None => {
            let grant = Grant {
                right: invite.right.unwrap_or(DeviceRight::Play),
                sandboxes: invite.sandboxes,
                by: None,
            };
            store.add(&name, hash, now, grant)?;
        }
    }
    devices::save(ctx, &store)?;
    Ok(token)
}

/// Ends the live invite, under the store lock its caller holds.
pub(super) fn end(ctx: &Ctx) -> Result<()> {
    super::remove(ctx, FILE)
}

/// Runs `change` on the invite's list, under the store lock its caller
/// holds. An invite that does not read lets nobody in and is left alone.
pub(super) fn follow(ctx: &Ctx, change: &ListChange) -> Result<()> {
    let read = super::read::<Record>(ctx, FILE, |r| r.schema == SCHEMA);
    let Some(mut invite) = read.ok().flatten() else {
        return Ok(());
    };
    if in_list(&mut invite.sandboxes, change) {
        super::write(ctx, FILE, &invite)?;
    }
    Ok(())
}

/// Whether `code` is the live invite's. A wrong code spends a try like a
/// sign-in; the live code spends nothing.
pub fn is_live(ctx: &Ctx, code: &str) -> Result<bool> {
    let _lock = super::lock(ctx)?;
    match take(ctx, code, ctx.unix_secs()) {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.code, Code::BadCode | Code::NoInvite) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Under the store lock: the live invite when `code` is its code. A
/// wrong code spends a try, the fifth deletes the invite; a missing,
/// expired or unreadable invite is removed and refused.
fn take(ctx: &Ctx, code: &str, now: u64) -> Result<Record> {
    let read = super::read::<Record>(ctx, FILE, |r| r.schema == SCHEMA);
    let Some(mut invite) = read
        .ok()
        .flatten()
        .filter(|r| super::live(r.expires, now, TTL))
    else {
        super::remove(ctx, FILE)?;
        return Err(no_invite("no live invite"));
    };
    if !Hash::of(&normalise(code)).matches(&invite.hash) {
        invite.tries = invite.tries.saturating_add(1);
        if u64::from(invite.tries) >= MAX_TRIES {
            super::remove(ctx, FILE)?;
        } else {
            super::write(ctx, FILE, &invite)?;
        }
        return Err(Error::new(Code::BadCode, "wrong code"));
    }
    Ok(invite)
}

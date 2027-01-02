//! Taking over the signed-in devices of another podstage, both sides
//! (`auth::handover`). The old host: another podstage asks ([`ask`]), a
//! local caller allows ([`hand_over`]), the codes arrive ([`accept`]), each
//! device reads its own ([`offers`]) and ends them ([`done`]). The new host:
//! an invite for each device its caller picked ([`take`]).
//!
//! A device taken over only plays here. One that manages at the old host
//! manages here as well where the local caller asks for it.

use podstage_proto::Code;
use podstage_proto::api::{HandedDevice, HandoverCodes, HandoverOffer};

use crate::auth::Secret;
use crate::auth::handover::invites::{self, Wanted};
use crate::auth::handover::{Giving, offers as kept};
use crate::auth::requests::{self, AccessTicket};
use crate::auth::rights::Sandboxes;
use crate::config;
use crate::error::{Error, Result};
use crate::ops::devices::{Ask, grant};
use crate::ops::local_only;
use crate::run::{Caller, Ctx};

pub use crate::auth::handover::{asking_name, checked, host_name, sweep};

/// Open: a podstage named `host` asks for the devices of this one.
pub fn ask(ctx: &Ctx, host: &str, address: &str) -> Result<AccessTicket> {
    requests::ask_handover(ctx, host, address)
}

/// Allows the request of another podstage: it gets the list of the devices.
/// `local_only` for a device, one that manages included, as the allow hands
/// every device to another host. It may deny one (`ops::devices::deny`).
pub fn hand_over(ctx: &Ctx, caller: &Caller, request: &str) -> Result<()> {
    local_only(caller, "a request of another podstage")?;
    requests::hand_over(ctx, request)
}

/// Open: keeps the codes the podstage of `giving` sends from `address`.
pub fn accept(ctx: &Ctx, giving: &Giving, address: &str, sent: &HandoverCodes) -> Result<()> {
    kept::accept(ctx, giving, address, sent)
}

/// The refusal of codes no handover waits for.
pub fn unknown() -> Error {
    kept::unknown()
}

/// The offers of the calling device; none for a local caller.
pub fn offers(ctx: &Ctx, caller: &Caller) -> Vec<HandoverOffer> {
    match caller {
        Caller::Device(id) => kept::of(ctx, id),
        Caller::Local => Vec::new(),
    }
}

/// Ends offer `id` of the calling device.
pub fn done(ctx: &Ctx, caller: &Caller, id: &str) -> Result<()> {
    match caller {
        Caller::Device(device) => kept::done(ctx, device, id),
        Caller::Local => Err(Error::new(Code::Invalid, "the host has no offers")),
    }
}

/// A device to take over and what it gets here; no sandboxes named for one
/// that only plays opens none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub id: String,
    pub ask: Ask,
}

/// An invite for each of `picks`, devices of `listed`, in their order. `from`
/// is the SHA-256 of the other podstage's certificate. `local_only` for a
/// device that asks for manage. `invalid` (field `devices`) for no pick, an id
/// that is not in the list and one named twice, (field `right`) for manage on
/// a device that only plays there, (field `sandboxes`) for a name that is no
/// sandbox and a list for a device that will manage.
pub fn take(
    ctx: &Ctx,
    caller: &Caller,
    from: &[u8; 32],
    listed: &[HandedDevice],
    picks: Vec<Pick>,
) -> Result<Vec<Secret>> {
    if picks.is_empty() {
        return Err(config::field("devices", "names no device"));
    }
    let mut wanted = Vec::with_capacity(picks.len());
    let mut seen: Vec<String> = Vec::with_capacity(picks.len());
    for pick in picks {
        let device = listed
            .iter()
            .find(|d| d.id == pick.id && !seen.contains(&d.id))
            .ok_or_else(|| config::field("devices", "names a device that is not in the list"))?;
        seen.push(pick.id);
        let mut ask = pick.ask;
        let manages = ask.right.is_some_and(|r| r.manages());
        if !manages {
            ask.sandboxes.get_or_insert(Sandboxes::Only(Vec::new()));
        }
        let grant = grant(ctx, caller, ask)?;
        if manages && !device.right.manages() {
            return Err(config::field(
                "right",
                "a device that only plays at the other podstage only plays here",
            ));
        }
        wanted.push(Wanted {
            name: device.name.clone(),
            grant,
        });
    }
    invites::create(ctx, from, wanted)
}

/// Takes invites back whose arrival the other podstage did not confirm, and
/// tells how many were open no more: used, or ended meanwhile.
pub fn undo(ctx: &Ctx, codes: &[Secret]) -> Result<usize> {
    invites::undo(ctx, codes)
}

/// How many devices taken over have yet to sign in.
pub fn open(ctx: &Ctx) -> usize {
    invites::open(ctx)
}

/// Ends every invite of a handover nobody used yet, whoever made it.
pub fn withdraw(ctx: &Ctx) -> Result<()> {
    invites::withdraw(ctx)
}

/// The SHA-256 of a certificate from its hex form.
pub fn certificate(hex: &str) -> Result<[u8; 32]> {
    invites::certificate(hex)
}

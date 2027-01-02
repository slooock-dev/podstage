//! What a podstage keeps for the devices another one took over:
//! `handover_offers.json`.
//!
//! An offer belongs to one device and says where that one can sign in and
//! with which code. The code is readable here, as it has to reach the
//! device; the file is private like its neighbours, no error, log line or
//! `Debug` carries a code, and an offer goes when its device picked it up,
//! left the register, may do less than before or let 30 days pass.
//!
//! The address is the one the codes came from, never one they name, and the
//! host's name is the one the question showed that was allowed.

use podstage_proto::DeviceId;
use podstage_proto::api::{DeviceRight, HandoverCodes, HandoverOffer, limits};
use serde::{Deserialize, Serialize};

use super::{CODE_LEN, DEVICES_MAX, Entry, Giving, TTL};
use crate::auth::{devices, lock, new_id};
use crate::config;
use crate::error::{Error, Result};
use crate::run::Ctx;
use podstage_proto::Code;

pub(in crate::auth) const FILE: &str = "handover_offers.json";

/// Offers one device holds; the one that ends first makes room.
const OFFERS_MAX: usize = limits::HANDOVER_OFFERS_MAX as usize;

/// No `Debug`: it would print the code.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: String,
    device: DeviceId,
    host: String,
    address: String,
    port: u16,
    cert: String,
    code: String,
    expires: u64,
}

impl Entry for Record {
    const FILE: &'static str = FILE;

    fn expires(&self) -> u64 {
        self.expires
    }
}

/// Keeps what the podstage of `giving` sent, which came from `address`. All
/// of it or nothing: `not_found` unless id, poll secret and address are
/// those of the allowed request, `invalid` for a port, certificate, device
/// id or code of a wrong form, for a device named twice and for more than
/// `handover_devices_max`. An offer of the same certificate for the same
/// device is replaced. A device that was removed since the list was given, or
/// managed then and only plays now, gets none.
pub fn accept(ctx: &Ctx, giving: &Giving, address: &str, sent: &HandoverCodes) -> Result<()> {
    if !giving.proven(&sent.id, &sent.poll) || address != giving.address {
        return Err(unknown());
    }
    if sent.port == 0 {
        return Err(config::field("port", "is 1 to 65535"));
    }
    super::invites::certificate(&sent.cert)?;
    if sent.codes.len() > DEVICES_MAX {
        return Err(config::field("codes", "names too many devices"));
    }
    let mut wanted: Vec<(&DeviceId, DeviceRight, &str)> = Vec::new();
    for entry in &sent.codes {
        let (device, right) = giving
            .device(&entry.id)
            .filter(|(d, _)| !wanted.iter().any(|(w, ..)| w == d))
            .ok_or_else(|| config::field("codes", "names a device that is not in the list"))?;
        if entry.code.len() != CODE_LEN || crate::fsx::unhex::<32>(&entry.code).is_none() {
            return Err(config::field("codes", "holds a code of a wrong form"));
        }
        wanted.push((device, right, &entry.code));
    }
    let _lock = lock(ctx)?;
    let known = devices::load(ctx)?;
    let now = ctx.unix_secs();
    let mut kept = super::load::<Record>(ctx, now).entries;
    kept.retain(|r| known.holds(&r.device));
    for (device, listed, code) in wanted {
        if !known.may(device, listed) {
            continue;
        }
        kept.retain(|r| r.device != *device || r.cert != sent.cert);
        while kept.iter().filter(|r| r.device == *device).count() >= OFFERS_MAX {
            let first = kept
                .iter()
                .enumerate()
                .filter(|(_, r)| r.device == *device)
                .min_by_key(|(_, r)| r.expires)
                .map(|(i, _)| i);
            match first {
                Some(i) => kept.remove(i),
                None => break,
            };
        }
        let id = new_id(|id| kept.iter().any(|r| r.id == id))?;
        kept.push(Record {
            id,
            device: device.clone(),
            host: giving.host.clone(),
            address: address.to_owned(),
            port: sent.port,
            cert: sent.cert.clone(),
            code: code.to_owned(),
            expires: now + TTL,
        });
    }
    super::save(ctx, kept)
}

/// No allowed handover has this id, poll secret and address: which of them
/// is wrong is not said.
pub fn unknown() -> Error {
    Error::new(Code::NotFound, "no handover waits for this")
}

/// The offers of `device`, which its caller authenticated. Takes no lock.
pub fn of(ctx: &Ctx, device: &DeviceId) -> Vec<HandoverOffer> {
    super::load::<Record>(ctx, ctx.unix_secs())
        .entries
        .into_iter()
        .filter(|r| r.device == *device)
        .map(|r| HandoverOffer {
            id: r.id,
            host: r.host,
            address: r.address,
            port: r.port,
            cert: r.cert,
            code: r.code,
        })
        .collect()
}

/// Ends offer `id` of `device`. An id that is none of its offers changes
/// nothing and answers the same.
pub fn done(ctx: &Ctx, device: &DeviceId, id: &str) -> Result<()> {
    if !of(ctx, device).iter().any(|o| o.id == id) {
        return Ok(());
    }
    let _lock = lock(ctx)?;
    let mut kept = super::load::<Record>(ctx, ctx.unix_secs()).entries;
    kept.retain(|r| r.device != *device || r.id != id);
    super::save(ctx, kept)
}

/// Drops the offers of devices `known` does not hold, under the store lock
/// its caller holds. A file that does not read goes: the codes in it are of
/// no use to anybody but a reader of the file.
pub(in crate::auth) fn keep_known(ctx: &Ctx, known: &devices::Store) -> Result<()> {
    let live = super::load::<Record>(ctx, ctx.unix_secs());
    let mut kept = live.entries;
    let before = kept.len();
    kept.retain(|r| known.holds(&r.device));
    if live.stale || kept.len() != before {
        super::save(ctx, kept)?;
    }
    Ok(())
}

/// Drops the offers of `device`, under the store lock its caller holds: it
/// may do less here, and the code would let it do there what it could before.
pub(in crate::auth) fn end_of(ctx: &Ctx, device: &DeviceId) -> Result<()> {
    let mut kept = super::load::<Record>(ctx, ctx.unix_secs()).entries;
    let before = kept.len();
    kept.retain(|r| r.device != *device);
    if kept.len() != before {
        super::save(ctx, kept)?;
    }
    Ok(())
}

/// Whether the file holds an offer that is expired or of a device that is
/// gone, or does not read.
pub(super) fn stale(ctx: &Ctx, now: u64) -> Result<bool> {
    let live = super::load::<Record>(ctx, now);
    if live.stale || live.entries.is_empty() {
        return Ok(live.stale);
    }
    let known = devices::load(ctx)?;
    Ok(live.entries.iter().any(|r| !known.holds(&r.device)))
}

pub(super) fn prune(ctx: &Ctx) -> Result<()> {
    keep_known(ctx, &devices::load(ctx)?)
}

//! A podstage that takes over the signed-in devices of another one. Each
//! device signs in at the new host by itself: the new host makes an invite
//! per device ([`invites`]), the old host keeps the codes and gives each
//! device its own ([`offers`]). No token and no device id leaves a host.
//!
//! The new host asks with an access request marked as a handover
//! (`requests`), which a local caller of the old host allows. The poll that
//! picks the allow up answers the devices ([`HandedDevice`]) and leaves a
//! [`Giving`]: what the old host has to remember until the codes arrive. The
//! service keeps it in memory, so a restart ends the flow.
//!
//! Each side writes one file and only for a handover:
//! `handover_invites.json` at the new host, `handover_offers.json` at the
//! old one. A file goes with its last entry; an expired entry is dropped by
//! the next change and by [`sweep`]. A file that does not read holds nothing
//! and is replaced: no entry of it lets anybody in. Neither is known to
//! 0.12, which ignores both.
//!
//! The old host has to hand the codes on, so its file holds them readable,
//! unlike every other secret of the store: until a code is used, whoever
//! reads that file, and the old host itself, can sign in with it.

pub mod invites;
pub mod offers;

use std::fmt;

use podstage_proto::api::{DeviceKind, DeviceRight, HandedDevice, limits};
use podstage_proto::{Code, DeviceId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::devices::{self, Device};
use super::{Hash, SCHEMA};
use crate::error::{Error, Result};
use crate::run::Ctx;

/// Characters of a code: 256 bits as lowercase hex. The length alone tells
/// it from the code of an ordinary invite.
pub(super) const CODE_LEN: usize = 2 * super::SECRET_BYTES;

/// Life of an invite and of the offer that carries it, seconds.
const TTL: u64 = limits::HANDOVER_TTL_S;

/// Devices in one handover, and invites open at once.
const DEVICES_MAX: usize = limits::HANDOVER_DEVICES_MAX as usize;

/// What the old host remembers of an allowed handover until the codes
/// arrive: who may bring them, from where, and which device each random id
/// means, with the right the list gave it. `Debug` shows no poll secret.
pub struct Giving {
    request: String,
    poll: Hash,
    /// The new host's name, as the question that was allowed showed it.
    host: String,
    /// The address the request came from, as the question showed it.
    address: String,
    devices: Vec<(String, DeviceId, DeviceRight)>,
}

impl fmt::Debug for Giving {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Giving")
            .field("request", &self.request)
            .field("host", &self.host)
            .field("address", &self.address)
            .field("devices", &self.devices.len())
            .finish_non_exhaustive()
    }
}

impl Giving {
    /// Whether `poll` is the secret of this handover's request `request`.
    pub fn proven(&self, request: &str, poll: &str) -> bool {
        self.request == request && Hash::of(poll).matches(&self.poll)
    }

    fn device(&self, id: &str) -> Option<(&DeviceId, DeviceRight)> {
        let (_, device, right) = self.devices.iter().find(|(i, ..)| i == id)?;
        Some((device, *right))
    }
}

/// The devices another podstage may take over, with what this host has to
/// remember of them. A Moonlight is paired by its certificate and signs in
/// nowhere, so only the `web` devices are in it. Of more than
/// [`DEVICES_MAX`] those seen last. Each gets a random id: the device's own
/// would tell the other host how this one names it.
pub(super) fn give(
    ctx: &Ctx,
    request: &str,
    poll: &Hash,
    host: &str,
    address: &str,
) -> Result<(Vec<HandedDevice>, Giving)> {
    let mut found: Vec<Device> = devices::list(ctx)?;
    found.retain(|d| d.kind == DeviceKind::Web);
    if found.len() > DEVICES_MAX {
        found.sort_by_key(|d| std::cmp::Reverse(d.last_seen.unwrap_or(d.created)));
        found.truncate(DEVICES_MAX);
    }
    let mut ids: Vec<(String, DeviceId, DeviceRight)> = Vec::new();
    let mut list = Vec::new();
    for device in found {
        let id = super::new_id(|id| ids.iter().any(|(i, ..)| i == id))?;
        ids.push((id.clone(), device.id, device.right));
        list.push(HandedDevice {
            id,
            name: device.name,
            right: device.right,
        });
    }
    let giving = Giving {
        request: request.to_owned(),
        poll: poll.clone(),
        host: host.to_owned(),
        address: address.to_owned(),
        devices: ids,
    };
    Ok((list, giving))
}

/// The list another podstage answered, before anything of it is shown or
/// used: at most [`DEVICES_MAX`] devices, each with an id of the known form
/// that no other has and a name a device may have here. Anything else
/// refuses the whole list.
pub fn checked(list: Vec<HandedDevice>) -> Result<Vec<HandedDevice>> {
    let bad = |why: &str| {
        Err(Error::new(
            Code::NoAnswer,
            format!("the other podstage's device list {why}"),
        ))
    };
    if list.len() > DEVICES_MAX {
        return bad("is too long");
    }
    let mut out: Vec<HandedDevice> = Vec::with_capacity(list.len());
    for device in list {
        if !super::is_id(&device.id) || out.iter().any(|d| d.id == device.id) {
            return bad("names a device by a bad id");
        }
        let Ok(name) = devices::valid_name(&device.name) else {
            return bad("holds a name no device can have");
        };
        out.push(HandedDevice { name, ..device });
    }
    Ok(out)
}

/// A host's name as the name its request carries: cut to the length of a
/// device name. A host name may be longer.
pub fn asking_name(host: &str) -> String {
    let cut: String = host.chars().take(devices::NAME_MAX).collect();
    cut.trim().to_owned()
}

/// The name another podstage gives itself, None for one that is not shown.
pub fn host_name(name: &str) -> Option<String> {
    devices::valid_name(&asking_name(name)).ok()
}

/// Drops what is expired from both files, and offers of devices that are
/// gone. The service runs it now and then: a code must not stay readable
/// past its end because nobody came back. Without a file it reads nothing
/// else and takes no lock.
pub fn sweep(ctx: &Ctx) -> Result<()> {
    let now = ctx.unix_secs();
    let stale = load::<invites::Record>(ctx, now).stale || offers::stale(ctx, now)?;
    if !stale {
        return Ok(());
    }
    let _lock = super::lock(ctx)?;
    invites::prune(ctx)?;
    offers::prune(ctx)
}

/// An entry of one of the two files.
trait Entry: Serialize + DeserializeOwned {
    const FILE: &'static str;

    /// Unix seconds.
    fn expires(&self) -> u64;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored<T> {
    schema: u32,
    entries: Vec<T>,
}

/// The live entries of a file. `stale`: the file holds more than these, or
/// does not read.
struct Live<T> {
    entries: Vec<T>,
    stale: bool,
}

fn load<T: Entry>(ctx: &Ctx, now: u64) -> Live<T> {
    let read = super::read::<Stored<T>>(ctx, T::FILE, |s| s.schema == SCHEMA);
    let (mut entries, unread) = match read {
        Ok(stored) => (stored.map_or_else(Vec::new, |s| s.entries), false),
        Err(_) => (Vec::new(), true),
    };
    let before = entries.len();
    entries.retain(|e| super::live(e.expires(), now, TTL));
    Live {
        stale: unread || entries.len() != before,
        entries,
    }
}

/// Writes the file, or removes it with its last entry. Called under the
/// store lock.
fn save<T: Entry>(ctx: &Ctx, entries: Vec<T>) -> Result<()> {
    if entries.is_empty() {
        return super::remove(ctx, T::FILE);
    }
    let stored = Stored {
        schema: SCHEMA,
        entries,
    };
    super::write(ctx, T::FILE, &stored)
}

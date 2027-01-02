//! What a device may do: its right (play, or play and manage) and the
//! sandboxes it may open. The right decides which routes answer it: the
//! route table names the caller of each (`podstage_proto::api::Caller`)
//! and the service's pipeline compares the two before a handler runs, the
//! one place that does. The sandboxes decide what a play route answers.
//! For a device that only plays both are limits; a managing device may
//! change the sandboxes of every device, its own included, so for it they
//! only order what Play shows. Nobody but the local caller (the CLI, the
//! unix socket, a local web session) raises a device to manage
//! (`ops::devices`); it is no device and opens every sandbox.
//!
//! A device opens every sandbox, also one added later, or the sandboxes
//! of a list. A list follows a renamed sandbox, drops a removed one and
//! never holds the name of a sandbox being added (`devices::rename_sandbox`,
//! `devices::drop_sandbox`, `devices::forget_unknown`); an empty list
//! opens none, and dropping its last name never widens it to all. The list
//! an invite or an allowed request holds for its device ([`Grant`]) follows
//! the same way until the device picks it up, and ends when a device that
//! manages goes or gets less (`devices::end_grants`). An id
//! no record holds (a revoked device, the synthetic caller the shared
//! state build judges the gates as) opens none: a check inside that build
//! would blank every device's blockers, so rights are checked where a
//! request enters, never in the build.

use podstage_proto::api::DeviceRight;
use podstage_proto::{Code, DeviceId, Sid};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::devices::{self, Device};
use crate::error::{Error, Result};
use crate::run::{Caller, Ctx};

/// The sandboxes a device may open. Stored as `"all"` or a list of
/// names; a record of 0.10.5 has none and reads as [`Sandboxes::All`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Sandboxes {
    /// Every sandbox, also one added later.
    #[default]
    All,
    /// These, by name, without repeats.
    Only(Vec<Sid>),
}

impl Sandboxes {
    pub fn is_all(&self) -> bool {
        *self == Sandboxes::All
    }

    pub fn allows(&self, sid: &Sid) -> bool {
        match self {
            Sandboxes::All => true,
            Sandboxes::Only(list) => list.contains(sid),
        }
    }

    /// Whether these open everything `other` opens.
    pub fn covers(&self, other: &Sandboxes) -> bool {
        match (self, other) {
            (Sandboxes::All, _) => true,
            (Sandboxes::Only(_), Sandboxes::All) => false,
            (Sandboxes::Only(_), Sandboxes::Only(list)) => list.iter().all(|sid| self.allows(sid)),
        }
    }

    /// Those of these that `bound` allows too.
    pub fn within(&self, bound: &Sandboxes) -> Sandboxes {
        match (self, bound) {
            (_, Sandboxes::All) => self.clone(),
            (Sandboxes::All, Sandboxes::Only(_)) => bound.clone(),
            (Sandboxes::Only(list), Sandboxes::Only(_)) => {
                Sandboxes::Only(list.iter().filter(|s| bound.allows(s)).cloned().collect())
            }
        }
    }

    /// The contract's form: None for every sandbox.
    pub fn listed(&self) -> Option<Vec<Sid>> {
        match self {
            Sandboxes::All => None,
            Sandboxes::Only(list) => Some(list.clone()),
        }
    }

    /// From the contract's form: None opens every sandbox.
    pub fn from_listed(listed: Option<Vec<Sid>>) -> Sandboxes {
        listed.map_or(Sandboxes::All, Sandboxes::Only)
    }
}

impl Serialize for Sandboxes {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Sandboxes::All => s.serialize_str("all"),
            Sandboxes::Only(list) => list.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for Sandboxes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Sandboxes, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Word(String),
            List(Vec<Sid>),
        }
        match Form::deserialize(d)? {
            Form::Word(word) if word == "all" => Ok(Sandboxes::All),
            Form::Word(_) => Err(serde::de::Error::custom(
                "sandboxes is \"all\" or a list of sandbox names",
            )),
            Form::List(list) => Ok(Sandboxes::Only(list)),
        }
    }
}

/// What a new device gets, chosen where it is let in (`ops::devices`): with
/// the right to manage every sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub right: DeviceRight,
    pub sandboxes: Sandboxes,
    /// The device that gives it; None for the host. Looked up again where
    /// the grant is written ([`devices::may_grant`]), never stored.
    pub by: Option<DeviceId>,
}

impl Grant {
    /// `right` with every sandbox.
    pub fn of(right: DeviceRight) -> Grant {
        Grant {
            right,
            sandboxes: Sandboxes::All,
            by: None,
        }
    }
}

/// What a caller may do, from one read of the register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    pub right: DeviceRight,
    pub sandboxes: Sandboxes,
    /// The device's name in the register, which no two share; none for the
    /// local caller.
    pub name: Option<String>,
}

impl Access {
    /// Of the local caller: everything.
    pub fn local() -> Access {
        Access {
            right: DeviceRight::Manage,
            sandboxes: Sandboxes::All,
            name: None,
        }
    }

    /// Of an id the register does not hold: nothing but playing, in no
    /// sandbox.
    pub fn none() -> Access {
        Access {
            right: DeviceRight::Play,
            sandboxes: Sandboxes::Only(Vec::new()),
            name: None,
        }
    }

    /// The answers of a play route leave out what is not this caller's.
    pub fn plays_only(&self) -> bool {
        !self.right.manages()
    }

    /// Whether this caller may open `sandbox`. The runtime session is no
    /// sandbox to play in: it opens to who manages alone.
    pub fn opens(&self, sandbox: &Sid) -> bool {
        self.sandboxes.allows(sandbox) && (self.right.manages() || *sandbox != Sid::RUNTIME)
    }
}

impl From<Device> for Access {
    fn from(device: Device) -> Access {
        Access {
            right: device.right,
            sandboxes: device.sandboxes,
            name: Some(device.name),
        }
    }
}

/// What `caller` may do: everything for the local caller, the register's
/// record for a device, [`Access::none`] for an id the register does not
/// hold. Reads the register without a lock; a register that cannot be
/// read is its error, never "nothing" or "everything".
pub fn access(ctx: &Ctx, caller: &Caller) -> Result<Access> {
    match caller {
        Caller::Local => Ok(Access::local()),
        Caller::Device(id) => Ok(devices::find(ctx, id)?.map_or_else(Access::none, Access::from)),
    }
}

/// The sandboxes of [`access`].
pub fn of(ctx: &Ctx, caller: &Caller) -> Result<Sandboxes> {
    Ok(access(ctx, caller)?.sandboxes)
}

/// Whether `caller` may open `sandbox` ([`Access::opens`]). The local
/// caller always may; a device also for a name that is no sandbox.
pub fn may_open(ctx: &Ctx, caller: &Caller, sandbox: &Sid) -> Result<bool> {
    Ok(access(ctx, caller)?.opens(sandbox))
}

/// `Code::Forbidden` (no extra) unless `caller` may open `sandbox`. Every
/// play entry that takes a sandbox from a device runs this first, before
/// a lock, a gate or a lookup: a refusal there would tell a device more
/// than that it may not open the sandbox, and a later one would leave
/// work done for a sandbox it may not open.
pub fn require(ctx: &Ctx, caller: &Caller, sandbox: &Sid) -> Result<()> {
    if may_open(ctx, caller, sandbox)? {
        return Ok(());
    }
    Err(Error::new(
        Code::Forbidden,
        format!("this device may not open {sandbox}"),
    ))
}

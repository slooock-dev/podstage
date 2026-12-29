//! Which sandboxes a device may open (design 6.6). Rights are a play
//! filter, not a security boundary: they decide what Play, the client and
//! the head offer and what a play route answers, never what Manage shows
//! or changes; every device may change every device's rights there. The
//! local caller (the CLI, the unix socket, a local web session) is no
//! device and opens every sandbox.
//!
//! A device opens every sandbox, also one added later, or the sandboxes
//! of a list. A list follows a renamed sandbox, drops a removed one and
//! never holds the name of a sandbox being added (`devices::rename_sandbox`,
//! `devices::drop_sandbox`, `devices::forget_unknown`); an empty list
//! opens none, and dropping its last name never widens it to all. An id
//! no record holds (a revoked device, the synthetic caller the shared
//! state build judges the gates as) opens none: a check inside that build
//! would blank every device's blockers, so rights are checked where a
//! request enters, never in the build.

use podstage_proto::{Code, Sid};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::devices;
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
    pub fn allows(&self, sid: &Sid) -> bool {
        match self {
            Sandboxes::All => true,
            Sandboxes::Only(list) => list.contains(sid),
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

/// The rights of `caller`: every sandbox for the local caller, the
/// register's for a device, none for an id the register does not hold.
/// Reads the register without a lock; a register that cannot be read is
/// its error, never "none" or "all".
pub fn of(ctx: &Ctx, caller: &Caller) -> Result<Sandboxes> {
    match caller {
        Caller::Local => Ok(Sandboxes::All),
        Caller::Device(id) => {
            Ok(devices::find(ctx, id)?.map_or(Sandboxes::Only(Vec::new()), |d| d.sandboxes))
        }
    }
}

/// Whether `caller` may open `sandbox` ([`of`]). The local caller always
/// may; a device by its rights, also for a name that is no sandbox.
pub fn may_open(ctx: &Ctx, caller: &Caller, sandbox: &Sid) -> Result<bool> {
    Ok(of(ctx, caller)?.allows(sandbox))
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

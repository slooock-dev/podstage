//! `requests.json` as it is stored: the records, the limits of the
//! addresses, and what of both holds at a moment.

use std::collections::{BTreeMap, HashSet};

use podstage_proto::Code;
use podstage_proto::api::DeviceRight;
use serde::{Deserialize, Serialize};

use super::{ADDRESSES_MAX, FILE, TTL};
use crate::auth::rights::Sandboxes;
use crate::auth::{self, Hash, SCHEMA, Unreadable};
use crate::error::{Error, Result};
use crate::run::Ctx;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum State {
    Pending,
    Allowed,
    Denied,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) address: String,
    pub(super) created: u64,
    pub(super) expires: u64,
    pub(super) poll: Hash,
    pub(super) check: u8,
    pub(super) state: State,
    /// Written with an allow that lets the device manage; None lets it
    /// play.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) right: Option<DeviceRight>,
    /// The sandboxes the allow gives it; written for a list only.
    #[serde(default, skip_serializing_if = "Sandboxes::is_all")]
    pub(super) sandboxes: Sandboxes,
    /// Another podstage asks for the devices of this one; written for such a
    /// request only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) handover: bool,
}

/// `requests.json`. `last`: address to the Unix second until which it
/// may not ask.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Store {
    schema: u32,
    pub(super) requests: Vec<Record>,
    last: BTreeMap<String, u64>,
    /// Set by [`Store::live`] when it dropped an entry the file still
    /// holds, and by [`load_for_deny`] for a file that did not read as a
    /// store. Every writer then saves, also when it changes nothing else:
    /// an expired entry left on disk comes back to life after a jump back
    /// into its lifetime, a pending request included.
    #[serde(skip)]
    pruned: bool,
}

impl Store {
    fn empty() -> Store {
        Store {
            schema: SCHEMA,
            requests: Vec::new(),
            last: BTreeMap::new(),
            pruned: false,
        }
    }

    pub(super) fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        self.schema == SCHEMA
            && self
                .requests
                .iter()
                .all(|r| auth::is_id(&r.id) && (10..=99).contains(&r.check) && ids.insert(&r.id))
    }

    /// What holds at `now`: requests that have not expired and limits
    /// that have not ended. No limit is longer than [`TTL`]; one that ends
    /// further ahead was set before the clock went back and is lifted.
    pub(super) fn live(mut self, now: u64) -> Store {
        let before = (self.requests.len(), self.last.len());
        self.requests.retain(|r| auth::live(r.expires, now, TTL));
        self.last.retain(|_, end| auth::live(*end, now, TTL));
        self.pruned |= before != (self.requests.len(), self.last.len());
        self
    }

    /// The refusal of an ask from `address`: its limit first, then the
    /// one pending slot.
    pub(super) fn refusal(&self, address: &str) -> Option<Error> {
        if self.last.contains_key(address) {
            Some(Error::new(Code::TooMany, "wait before asking again"))
        } else if self.requests.iter().any(|r| r.state == State::Pending) {
            Some(Error::new(
                Code::RequestPending,
                "another device is waiting for an answer",
            ))
        } else {
            None
        }
    }

    /// The record `id` when `poll` is its secret, expired ones included.
    pub(super) fn find(&self, id: &str, poll: &str) -> Option<&Record> {
        let hit = self.requests.iter().find(|r| r.id == id)?;
        Hash::of(poll).matches(&hit.poll).then_some(hit)
    }

    /// `address` may not ask before `until`. Beyond [`ADDRESSES_MAX`] the
    /// other address whose limit ends first is dropped.
    pub(super) fn limit(&mut self, address: &str, until: u64) {
        let end = self.last.entry(address.to_owned()).or_insert(0);
        *end = (*end).max(until);
        while self.last.len() > ADDRESSES_MAX {
            let first = self
                .last
                .iter()
                .filter(|(a, _)| a.as_str() != address)
                .min_by_key(|(_, end)| **end)
                .map(|(a, _)| a.clone());
            match first {
                Some(a) => self.last.remove(&a),
                None => break,
            };
        }
    }
}

/// The file as stored, expired entries included; empty when it is
/// missing, unreadable or no store of this schema.
pub(super) fn load_raw(ctx: &Ctx) -> Store {
    auth::read::<Store>(ctx, FILE, Store::valid)
        .ok()
        .flatten()
        .unwrap_or_else(Store::empty)
}

pub(super) fn load(ctx: &Ctx, now: u64) -> Store {
    load_raw(ctx).live(now)
}

/// The store for [`super::Held::deny_all`], which a switch-on relies on. A file
/// that cannot be read fails: read as empty, the deny would deny nothing
/// and succeed, the switch-on would pass, and the records would be back
/// once the read works again, silently. A file that does not read as a
/// store is empty and marked for the save, so nothing of it can return.
pub(super) fn load_for_deny(ctx: &Ctx) -> Result<Store> {
    match auth::read::<Store>(ctx, FILE, Store::valid) {
        Ok(Some(store)) => Ok(store),
        Ok(None) => Ok(Store::empty()),
        Err(Unreadable::Io(e)) => Err(e),
        Err(Unreadable::Invalid(_)) => {
            let mut store = Store::empty();
            store.pruned = true;
            Ok(store)
        }
    }
}

pub(super) fn save(ctx: &Ctx, store: &Store) -> Result<()> {
    auth::write(ctx, FILE, store)
}

/// Saves `store` when the writer `changed` it or [`Store::live`] dropped
/// an entry.
pub(super) fn save_changed(ctx: &Ctx, store: &Store, changed: bool) -> Result<()> {
    if changed || store.pruned {
        save(ctx, store)
    } else {
        Ok(())
    }
}

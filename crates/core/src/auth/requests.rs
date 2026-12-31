//! Access requests: `requests.json`.
//!
//! A device without a code asks ([`ask`]), the host answers ([`allow`],
//! [`deny`]), and the requester picks the answer up with its poll secret
//! ([`poll`]). The token is minted at that pickup and stored nowhere but
//! as a hash in `devices.json`. One request waits for an answer at a time,
//! so the host never answers one it cannot tell from another. An address
//! may ask again 30 s after its last accepted ask and 300 s after a deny.
//! A request lives 300 s; an allow keeps it alive at least 15 s more for
//! the pickup, since the requester polls every 2 s.
//!
//! A request filed before a switch-off of `[web] access_requests` is
//! never allowed: every switch-off denies what waits, a switch-on from
//! off denies what still waits before it writes the config (the deny at
//! the switch-off may have failed) and is refused when it cannot, and
//! `ask` and `allow` read the switch under the store lock that a change
//! of the switch holds ([`hold`]). A switch-on made outside a settings
//! patch (a hand edit of the config, a deleted line or file: the default
//! is on) denies nothing; it defeats this only after a switch-off whose
//! deny failed or that was itself a hand edit.
//!
//! The file holds nothing a signed-in device needs: one that does not
//! read is read as empty and replaced at the next change, which also
//! forgets its address limits. Only [`Held::deny_all`], which a switch-on
//! relies on, fails on a file it cannot read ([`load_for_deny`]). A
//! refusal of an ask and a poll of a pending request are found without
//! the lock, so a flood of asks and polls cannot hold it from the
//! writers.
//!
//! The address is the caller's string for the connected peer, never a
//! header (the service derives it); here it is an opaque key, cut to 64
//! bytes. At most 64 addresses are kept: a new limit beyond that drops
//! the other address whose limit ends first. Requests need no bound of
//! their own: one waits at a time, and an answered one needs the host.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use podstage_proto::Code;
use podstage_proto::api::{DeviceRight, limits};
use serde::{Deserialize, Serialize};

use super::devices::{self, ListChange, in_list};
use super::rights::{Grant, Sandboxes};
use super::{Hash, SCHEMA, Secret, Unreadable};
use crate::config;
use crate::error::{Error, Result};
use crate::locks::FileGuard;
use crate::run::Ctx;

pub(super) const FILE: &str = "requests.json";

/// Life of a request, and the wait of an address after a deny, seconds:
/// the contract's `request_ttl_s`, which a client counts down with.
const TTL: u64 = limits::REQUEST_TTL_S;

/// Wait of an address after an accepted ask, seconds.
const INTERVAL: u64 = 30;

/// Least life of a request after its allow, seconds.
const PICKUP_GRACE: u64 = 15;

/// Longest address kept, bytes.
const ADDRESS_MAX: usize = 64;

/// Most addresses kept with a limit.
const ADDRESSES_MAX: usize = 64;

/// A new request: `id` is shown on the host, `check` (10 to 99) on both
/// ends, `poll` is for the requester alone. `Debug` shows neither the
/// poll secret nor the check number.
pub struct AccessTicket {
    pub id: String,
    pub poll: Secret,
    pub check: u8,
}

impl fmt::Debug for AccessTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessTicket")
            .field("id", &self.id)
            .field("poll", &self.poll)
            .finish_non_exhaustive()
    }
}

/// The answer of a poll. `Unknown` for a wrong secret, an unknown id and
/// a request already picked up or removed alike: the id is shown on the
/// host and proves nothing. `Allowed` carries the new token, once.
#[derive(Debug)]
pub enum AccessState {
    Pending,
    Allowed { token: Secret },
    Denied,
    Expired,
    Unknown,
}

/// A request waiting for an answer, as the host shows it; never the poll
/// hash. `Debug` leaves out the check number.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessRequest {
    pub id: String,
    pub name: String,
    pub address: String,
    /// Unix seconds.
    pub created: u64,
    pub check: u8,
}

impl fmt::Debug for AccessRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessRequest")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("address", &self.address)
            .field("created", &self.created)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Pending,
    Allowed,
    Denied,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: String,
    name: String,
    address: String,
    created: u64,
    expires: u64,
    poll: Hash,
    check: u8,
    state: State,
    /// Written with an allow that lets the device manage; None lets it
    /// play.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    right: Option<DeviceRight>,
    /// The sandboxes the allow gives it; written for a list only.
    #[serde(default, skip_serializing_if = "Sandboxes::is_all")]
    sandboxes: Sandboxes,
}

/// `requests.json`. `last`: address to the Unix second until which it
/// may not ask.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    schema: u32,
    requests: Vec<Record>,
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

    fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        self.schema == SCHEMA
            && self
                .requests
                .iter()
                .all(|r| super::is_id(&r.id) && (10..=99).contains(&r.check) && ids.insert(&r.id))
    }

    /// What holds at `now`: requests that have not expired and limits
    /// that have not ended. No limit is longer than [`TTL`]; one that ends
    /// further ahead was set before the clock went back and is lifted.
    fn live(mut self, now: u64) -> Store {
        let before = (self.requests.len(), self.last.len());
        self.requests.retain(|r| super::live(r.expires, now, TTL));
        self.last.retain(|_, end| super::live(*end, now, TTL));
        self.pruned |= before != (self.requests.len(), self.last.len());
        self
    }

    /// The refusal of an ask from `address`: its limit first, then the
    /// one pending slot.
    fn refusal(&self, address: &str) -> Option<Error> {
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
    fn find(&self, id: &str, poll: &str) -> Option<&Record> {
        let hit = self.requests.iter().find(|r| r.id == id)?;
        Hash::of(poll).matches(&hit.poll).then_some(hit)
    }

    /// `address` may not ask before `until`. Beyond [`ADDRESSES_MAX`] the
    /// other address whose limit ends first is dropped.
    fn limit(&mut self, address: &str, until: u64) {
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
fn load_raw(ctx: &Ctx) -> Store {
    super::read::<Store>(ctx, FILE, Store::valid)
        .ok()
        .flatten()
        .unwrap_or_else(Store::empty)
}

fn load(ctx: &Ctx, now: u64) -> Store {
    load_raw(ctx).live(now)
}

/// The store for [`Held::deny_all`], which a switch-on relies on. A file
/// that cannot be read fails: read as empty, the deny would deny nothing
/// and succeed, the switch-on would pass, and the records would be back
/// once the read works again, silently. A file that does not read as a
/// store is empty and marked for the save, so nothing of it can return.
fn load_for_deny(ctx: &Ctx) -> Result<Store> {
    match super::read::<Store>(ctx, FILE, Store::valid) {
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

fn save(ctx: &Ctx, store: &Store) -> Result<()> {
    super::write(ctx, FILE, store)
}

/// Saves `store` when the writer `changed` it or [`Store::live`] dropped
/// an entry.
fn save_changed(ctx: &Ctx, store: &Store, changed: bool) -> Result<()> {
    if changed || store.pruned {
        save(ctx, store)
    } else {
        Ok(())
    }
}

/// `address` cut to [`ADDRESS_MAX`] bytes on a character boundary.
fn cut(address: &str) -> &str {
    let mut end = address.len().min(ADDRESS_MAX);
    while !address.is_char_boundary(end) {
        end -= 1;
    }
    &address[..end]
}

fn requests_off() -> Error {
    Error::new(
        Code::RequestsOff,
        "access requests are switched off on the host",
    )
}

/// Reads `[web] access_requests`; a config that does not load refuses.
/// Takes no lock: `config::load` reads the file as written.
fn switched_on(ctx: &Ctx) -> Result<bool> {
    Ok(config::load(ctx)?.web.access_requests)
}

/// A new request by `device` from `address`. Refused: `requests_off`
/// while `[web] access_requests` is false, `bad_device` for a name a new
/// device could not have (nothing stored), `too_many` while the
/// address's limit holds, `request_pending` while another request waits
/// for an answer. The name is made unique at the pickup, not here.
pub fn ask(ctx: &Ctx, device: &str, address: &str) -> Result<AccessTicket> {
    if !switched_on(ctx)? {
        return Err(requests_off());
    }
    let name = devices::valid_name(device)?;
    let address = cut(address);
    if let Some(e) = load(ctx, ctx.unix_secs()).refusal(address) {
        return Err(e);
    }
    let poll = super::new_secret()?;
    let check = u8::try_from(super::below(90)? + 10)
        .map_err(|_| Error::new(Code::Internal, "a check number out of range"))?;
    let _lock = super::lock(ctx)?;
    // The deciding read, under the lock a change of the switch holds
    // across its config write: an ask that read "on" before either lands
    // before that change (and a switch-off denies it) or reads "off" here.
    // Without this read a request filed during a switch-off stays
    // pending, silently.
    if !switched_on(ctx)? {
        return Err(requests_off());
    }
    let now = ctx.unix_secs();
    let mut store = load(ctx, now);
    if let Some(e) = store.refusal(address) {
        save_changed(ctx, &store, false)?;
        return Err(e);
    }
    let id = super::new_id(|id| store.requests.iter().any(|r| r.id == id))?;
    store.requests.push(Record {
        id: id.clone(),
        name,
        address: address.to_owned(),
        created: now,
        expires: now + TTL,
        poll: Hash::of(poll.as_str()),
        check,
        state: State::Pending,
        right: None,
        sandboxes: Sandboxes::All,
    });
    store.limit(address, now + INTERVAL);
    save(ctx, &store)?;
    Ok(AccessTicket { id, poll, check })
}

/// The answer to request `id` for the holder of its poll secret.
/// `Pending` while unanswered, without the lock and without a write.
/// `Denied` and `Expired` remove the request. `Allowed` removes it,
/// creates the device (its name made unique now) and carries its new
/// token: once, as the request is gone before the device is written. A
/// device store that cannot be read refuses and leaves the allow for the
/// next poll. Works while access requests are switched off: the host
/// answered before.
pub fn poll(ctx: &Ctx, id: &str, poll: &str) -> Result<AccessState> {
    if poll.is_empty() || !super::is_id(id) {
        return Ok(AccessState::Unknown);
    }
    let now = ctx.unix_secs();
    match load_raw(ctx).find(id, poll) {
        None => return Ok(AccessState::Unknown),
        Some(r) if r.state == State::Pending && super::live(r.expires, now, TTL) => {
            return Ok(AccessState::Pending);
        }
        Some(_) => {}
    }
    let _lock = super::lock(ctx)?;
    let now = ctx.unix_secs();
    let raw = load_raw(ctx);
    let hit = raw.find(id, poll).cloned();
    let mut store = raw.live(now);
    let Some(hit) = hit else {
        save_changed(ctx, &store, false)?;
        return Ok(AccessState::Unknown);
    };
    if !super::live(hit.expires, now, TTL) {
        save(ctx, &store)?;
        return Ok(AccessState::Expired);
    }
    match hit.state {
        State::Pending => {
            save_changed(ctx, &store, false)?;
            Ok(AccessState::Pending)
        }
        State::Denied => {
            store.requests.retain(|r| r.id != id);
            save(ctx, &store)?;
            Ok(AccessState::Denied)
        }
        State::Allowed => {
            // Read before the request is removed: a refusal here keeps it.
            let mut known = devices::load(ctx)?;
            let name = devices::valid_name(&hit.name)?;
            let token = super::new_secret()?;
            store.requests.retain(|r| r.id != id);
            save(ctx, &store)?;
            let grant = Grant {
                right: hit.right.unwrap_or(DeviceRight::Play),
                sandboxes: hit.sandboxes,
                by: None,
            };
            known.add(&name, Hash::of(token.as_str()), now, grant)?;
            devices::save(ctx, &known)?;
            Ok(AccessState::Allowed { token })
        }
    }
}

/// Answers the pending request `id`: allowed with `grant`, denied without.
fn answer(ctx: &Ctx, id: &str, grant: Option<Grant>) -> Result<()> {
    let _lock = super::lock(ctx)?;
    // The deciding read of the switch for an allow, under the lock a
    // change of the switch holds: an allow that waited for the lock while
    // the switch went off answers `requests_off`.
    if grant.is_some() && !switched_on(ctx)? {
        return Err(requests_off());
    }
    if let Some(grant) = &grant {
        devices::may_grant(ctx, grant.by.as_ref())?;
    }
    let now = ctx.unix_secs();
    let mut store = load(ctx, now);
    let Some(i) = store
        .requests
        .iter()
        .position(|r| r.id == id && r.state == State::Pending)
    else {
        save_changed(ctx, &store, false)?;
        return Err(Error::new(
            Code::NotFound,
            "no pending request with this id",
        ));
    };
    let hit = &mut store.requests[i];
    if let Some(grant) = grant {
        // Refused here, the request goes on waiting.
        hit.sandboxes = devices::configured(ctx, grant.sandboxes)?;
        hit.right = grant.right.manages().then_some(grant.right);
        hit.state = State::Allowed;
        hit.expires = hit.expires.max(now + PICKUP_GRACE);
    } else {
        hit.state = State::Denied;
        // A denied device asking again at once would put the same
        // question back in front of the host.
        let address = hit.address.clone();
        store.limit(&address, now + TTL);
    }
    save(ctx, &store)
}

/// Allows the pending request `id` with what `grant` gives; its next poll
/// mints the token. The caller checks who grants manage (`ops::devices`).
/// `invalid` (field `sandboxes`) for a name that is no sandbox, and a giver
/// that is gone or only plays by now ([`devices::may_grant`]): the request
/// goes on waiting. `requests_off` while `[web] access_requests` is false,
/// read under the store lock only (no earlier read to short-cut it);
/// `not_found` when no live request with this id waits. A request filed
/// before a switch-off is never allowed: the switch-off denies it, and when
/// that deny failed the switch-on does ([`hold`]).
pub fn allow(ctx: &Ctx, id: &str, grant: Grant) -> Result<()> {
    answer(ctx, id, Some(grant))
}

/// Runs `change` on the lists of the allowed requests, under the store lock
/// its caller holds. A file that does not read holds none.
pub(super) fn follow(ctx: &Ctx, change: &ListChange) -> Result<()> {
    let mut store = load_raw(ctx);
    let mut any = false;
    for request in &mut store.requests {
        any |= in_list(&mut request.sandboxes, change);
    }
    if any { save(ctx, &store) } else { Ok(()) }
}

/// Denies every allowed request nobody picked up, under the store lock its
/// caller holds; like [`Held::deny_all`] it blocks no address. A file that
/// does not read goes: one that reads again later would bring its allows
/// back.
pub(super) fn end_allowed(ctx: &Ctx) -> Result<()> {
    let mut store = match super::read::<Store>(ctx, FILE, Store::valid) {
        Ok(Some(store)) => store,
        Ok(None) => return Ok(()),
        Err(_) => return super::remove(ctx, FILE),
    };
    let mut any = false;
    for request in &mut store.requests {
        if request.state == State::Allowed {
            request.state = State::Denied;
            any = true;
        }
    }
    if any { save(ctx, &store) } else { Ok(()) }
}

/// Denies the pending request `id`; its address may not ask again for
/// 300 s. `not_found` when no live request with this id waits.
pub fn deny(ctx: &Ctx, id: &str) -> Result<()> {
    answer(ctx, id, None)
}

/// The store lock, held by a change of `[web] access_requests` across
/// its config write; it comes before the config file's lock. `ask` and
/// `allow` read the switch under it, so neither decides on a value a
/// change is about to replace.
pub struct Held {
    _lock: FileGuard,
}

/// Takes the store lock for a change of the switch. `Code::Busy` after
/// 5 s.
pub fn hold(ctx: &Ctx) -> Result<Held> {
    Ok(Held {
        _lock: super::lock(ctx)?,
    })
}

impl Held {
    /// Denies every pending request and answers how many; saves also when
    /// only expired entries were dropped, and replaces a file that does not
    /// read as a store with an empty one. Fails when the file cannot be
    /// read ([`load_for_deny`]). `ops::settings::patch` calls it
    /// at every switch-off, a repeated one included, and at a switch-on
    /// from off before the config is written: a request filed before a
    /// switch-off is then never offered or allowed again, also when the
    /// deny at the switch-off failed. A waiting device ends at its next
    /// poll. Unlike [`deny`] it blocks no address.
    pub fn deny_all(&self, ctx: &Ctx) -> Result<usize> {
        let mut store = load_for_deny(ctx)?.live(ctx.unix_secs());
        let mut denied = 0;
        for r in store
            .requests
            .iter_mut()
            .filter(|r| r.state == State::Pending)
        {
            r.state = State::Denied;
            denied += 1;
        }
        save_changed(ctx, &store, denied > 0)?;
        Ok(denied)
    }
}

/// The requester withdraws request `id`: removed, which frees the pending
/// slot. Only the holder of its poll secret can. Answers the same whether
/// or not anything was removed: no oracle for ids or secrets.
pub fn cancel(ctx: &Ctx, id: &str, poll: &str) -> Result<()> {
    if poll.is_empty() || !super::is_id(id) || load_raw(ctx).find(id, poll).is_none() {
        return Ok(());
    }
    let _lock = super::lock(ctx)?;
    let raw = load_raw(ctx);
    let found = raw.find(id, poll).is_some();
    let mut store = raw.live(ctx.unix_secs());
    if found {
        store.requests.retain(|r| r.id != id);
    }
    save_changed(ctx, &store, found)
}

/// Every live request that waits for an answer. Takes no lock and writes
/// nothing (it runs on every poll of a host page): an expired request is
/// left out here and dropped by the next change.
pub fn pending(ctx: &Ctx) -> Vec<AccessRequest> {
    load(ctx, ctx.unix_secs())
        .requests
        .into_iter()
        .filter(|r| r.state == State::Pending)
        .map(|r| AccessRequest {
            id: r.id,
            name: r.name,
            address: r.address,
            created: r.created,
            check: r.check,
        })
        .collect()
}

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
//! A podstage that wants the devices of this one asks the same way, with a
//! request marked `handover` ([`ask_handover`]), under the same guards. It is
//! allowed by [`hand_over`] and by nothing else: [`allow`] refuses it, so no
//! path that lets a device in answers another podstage by mistake. Its pickup
//! answers the device list and mints no token. The mark is written for such a
//! request only; 0.12 reads a file that holds one as empty.
//!
//! The address is the caller's string for the connected peer, never a
//! header (the service derives it); here it is an opaque key, cut to 64
//! bytes. At most 64 addresses are kept: a new limit beyond that drops
//! the other address whose limit ends first. Requests need no bound of
//! their own: one waits at a time, and an answered one needs the host.

mod store;

use std::fmt;

use podstage_proto::Code;
use podstage_proto::api::{DeviceRight, HandedDevice, limits};

use super::devices::{self, ListChange, in_list};
use super::rights::{Grant, Sandboxes};
use super::{Hash, Secret, handover};
use crate::config;
use crate::error::{Error, Result};
use crate::locks::FileGuard;
use crate::run::Ctx;
use store::{Record, State, Store, load, load_for_deny, load_raw, save, save_changed};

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
/// host and proves nothing. `Allowed` carries the new token, once;
/// `HandedOver` the answer to a handover, once: the devices, and what this
/// host remembers of them until their codes arrive.
#[derive(Debug)]
pub enum AccessState {
    Pending,
    Allowed {
        token: Secret,
    },
    HandedOver {
        devices: Vec<HandedDevice>,
        giving: handover::Giving,
    },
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
    /// Another podstage asks for the devices of this one.
    pub handover: bool,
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
    file(ctx, device, address, false)
}

/// [`ask`] by a podstage named `host` that wants the devices of this one,
/// under the same guards. The caller takes it over https only.
pub fn ask_handover(ctx: &Ctx, host: &str, address: &str) -> Result<AccessTicket> {
    file(ctx, host, address, true)
}

fn file(ctx: &Ctx, device: &str, address: &str, handover: bool) -> Result<AccessTicket> {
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
        handover,
    });
    store.limit(address, now + INTERVAL);
    save(ctx, &store)?;
    Ok(AccessTicket { id, poll, check })
}

/// The answer to request `id` for the holder of its poll secret.
/// `Pending` while unanswered, without the lock and without a write.
/// `Denied` and `Expired` remove the request. `Allowed` removes it,
/// creates the device (its name made unique now) and carries its new
/// token: once, as the request is gone before the device is written. For a
/// handover `HandedOver` stands in its place and creates nothing. A device
/// store that cannot be read refuses and leaves the allow for the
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
        State::Allowed if hit.handover => {
            let (devices, giving) =
                handover::give(ctx, &hit.id, &hit.poll, &hit.name, &hit.address)?;
            store.requests.retain(|r| r.id != id);
            save(ctx, &store)?;
            Ok(AccessState::HandedOver { devices, giving })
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

/// The host's word on a request.
enum Answer {
    Deny,
    Allow(Grant),
    HandOver,
}

/// Answers the pending request `id`.
fn answer(ctx: &Ctx, id: &str, answer: Answer) -> Result<()> {
    let _lock = super::lock(ctx)?;
    // The deciding read of the switch for an allow, under the lock a
    // change of the switch holds: an allow that waited for the lock while
    // the switch went off answers `requests_off`.
    if !matches!(answer, Answer::Deny) && !switched_on(ctx)? {
        return Err(requests_off());
    }
    if let Answer::Allow(grant) = &answer {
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
    // Refused here, the request goes on waiting.
    match answer {
        Answer::Allow(_) if hit.handover => {
            return Err(config::field(
                "handover",
                "another podstage asks for the devices of this one",
            ));
        }
        Answer::HandOver if !hit.handover => {
            return Err(config::field("handover", "a device asks for access"));
        }
        Answer::Deny => {
            hit.state = State::Denied;
            // A denied device asking again at once would put the same
            // question back in front of the host.
            let address = hit.address.clone();
            store.limit(&address, now + TTL);
        }
        Answer::Allow(grant) => {
            hit.sandboxes = devices::configured(ctx, grant.sandboxes)?;
            hit.right = grant.right.manages().then_some(grant.right);
            allowed(hit, now);
        }
        Answer::HandOver => allowed(hit, now),
    }
    save(ctx, &store)
}

fn allowed(hit: &mut Record, now: u64) {
    hit.state = State::Allowed;
    hit.expires = hit.expires.max(now + PICKUP_GRACE);
}

/// Allows the pending request `id` with what `grant` gives; its next poll
/// mints the token. The caller checks who grants manage (`ops::devices`).
/// `invalid` (field `sandboxes`) for a name that is no sandbox, and a giver
/// that is gone or only plays by now ([`devices::may_grant`]): the request
/// goes on waiting. `requests_off` while `[web] access_requests` is false,
/// read under the store lock only (no earlier read to short-cut it);
/// `not_found` when no live request with this id waits. A request filed
/// before a switch-off is never allowed: the switch-off denies it, and when
/// that deny failed the switch-on does ([`hold`]). `invalid` (field
/// `handover`) for the request of another podstage.
pub fn allow(ctx: &Ctx, id: &str, grant: Grant) -> Result<()> {
    answer(ctx, id, Answer::Allow(grant))
}

/// Allows the pending request `id` of another podstage: its next poll gets
/// the devices of this one. Refused like [`allow`], and `invalid` (field
/// `handover`) for the request of a device. The caller lets nobody but the
/// host itself do it (`ops::devices`).
pub fn hand_over(ctx: &Ctx, id: &str) -> Result<()> {
    answer(ctx, id, Answer::HandOver)
}

/// Whether the live request `id` is one of another podstage. Takes no lock:
/// an id keeps its kind.
pub fn is_handover(ctx: &Ctx, id: &str) -> bool {
    load(ctx, ctx.unix_secs())
        .requests
        .iter()
        .any(|r| r.id == id && r.handover)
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
    answer(ctx, id, Answer::Deny)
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
            handover: r.handover,
        })
        .collect()
}

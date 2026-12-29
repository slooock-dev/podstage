//! The device register: `devices.json`.
//!
//! A `web` device holds the hashes of its tokens: the one it signed in
//! with and one per link invite it redeemed. A `moonlight` device holds no
//! token but its client certificate (PEM) and the certificate's SHA-256,
//! the key the head knows the client by; removing it drops the
//! certificate in the same write. A certificate a device paired names that
//! device (`paired_by`): its stream is that device's own hold. One
//! the host's owner paired, or one without the key, names none. Each
//! record also carries the sandboxes
//! the device may open (`rights`) and when it was last seen. A record of
//! 0.10.5 has neither kind nor rights and reads as `web` with every
//! sandbox: the file was never published, so the defaults stand in for a
//! conversion.
//!
//! A store that cannot be read is an error on every path, the token check
//! included: read as empty, it would admit nobody until the next writer
//! replaced every device with one, and read as "no store" by a careless
//! check, it could admit anyone.

use std::collections::HashSet;
use std::time::Duration;

use podstage_proto::api::DeviceKind;
use podstage_proto::{Code, DeviceId};
use serde::{Deserialize, Serialize};

use super::rights::Sandboxes;
use super::{Hash, SCHEMA, Unreadable, cert};
use crate::config::{self, has_category_c};
use crate::error::{Error, Result};
use crate::run::Ctx;

mod lists;

pub use lists::{drop_sandbox, forget_unknown, rename_sandbox};

const FILE: &str = "devices.json";

/// Longest device name, in characters.
pub(crate) const NAME_MAX: usize = podstage_proto::api::limits::DEVICE_NAME_MAX as usize;

/// The least time between two writes of one device's `last_seen`.
const SEEN_EVERY: u64 = 60;

/// A device as every surface shows it; never a hash or a certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    /// Unix seconds of the sign-in or the pairing.
    pub created: u64,
    pub kind: DeviceKind,
    /// Unix seconds of the last call or launch [`touch`] noted; None
    /// before the first.
    pub last_seen: Option<u64>,
    pub sandboxes: Sandboxes,
}

/// `devices.json`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Store {
    schema: u32,
    devices: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: DeviceId,
    name: String,
    created: u64,
    /// One per token, the first sign-in first; none for `moonlight`.
    #[serde(default)]
    hashes: Vec<Hash>,
    #[serde(default = "web")]
    kind: DeviceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cert: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cert_sha256: Option<Hash>,
    /// `moonlight` only: the device that paired the certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paired_by: Option<DeviceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_seen: Option<u64>,
    #[serde(default)]
    sandboxes: Sandboxes,
}

fn web() -> DeviceKind {
    DeviceKind::Web
}

impl Record {
    fn public(&self) -> Device {
        Device {
            id: self.id.clone(),
            name: self.name.clone(),
            created: self.created,
            kind: self.kind,
            last_seen: self.last_seen,
            sandboxes: self.sandboxes.clone(),
        }
    }

    /// `web` holds no certificate; `moonlight` holds one with its hash and
    /// no token.
    fn consistent(&self) -> bool {
        match self.kind {
            DeviceKind::Web => {
                self.cert.is_none() && self.cert_sha256.is_none() && self.paired_by.is_none()
            }
            DeviceKind::Moonlight => {
                self.cert.is_some() && self.cert_sha256.is_some() && self.hashes.is_empty()
            }
            DeviceKind::Other(_) => false,
        }
    }
}

impl Store {
    /// Schema, unique ids, unique certificates, each record consistent.
    fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        let mut certs = HashSet::new();
        self.schema == SCHEMA
            && self.devices.iter().all(|d| {
                ids.insert(&d.id)
                    && d.consistent()
                    && d.cert_sha256.as_ref().is_none_or(|h| certs.insert(h.0))
            })
    }

    fn find(&self, id: &DeviceId) -> Option<&Record> {
        self.devices.iter().find(|d| &d.id == id)
    }

    /// `name`, which [`valid_name`] passed, made unique among the stored
    /// names, case-blind, by a suffix ` 2`, ` 3` ...; the device `except`
    /// does not count, so a device keeps its own name.
    pub(super) fn unique_name(&self, name: &str, except: Option<&DeviceId>) -> String {
        let taken: HashSet<String> = self
            .devices
            .iter()
            .filter(|d| Some(&d.id) != except)
            .map(|d| fold(&d.name))
            .collect();
        let mut candidate = name.to_owned();
        let mut n = 1;
        while taken.contains(&fold(&candidate)) {
            n += 1;
            let suffix = format!(" {n}");
            let keep: String = name
                .chars()
                .take(NAME_MAX.saturating_sub(suffix.chars().count()))
                .collect();
            candidate = format!("{}{suffix}", keep.trim_end_matches(is_space));
        }
        candidate
    }

    /// True when a stored device has `id` or names it as `paired_by`: a
    /// removed web device's id stays there, and a new device that drew it
    /// would own the login holds of the Moonlight devices it paired.
    fn taken(&self, id: &str) -> bool {
        self.devices
            .iter()
            .any(|d| d.id.as_str() == id || d.paired_by.as_ref().is_some_and(|p| p.as_str() == id))
    }

    /// A new record named `name` (made unique), of kind `web`, every
    /// sandbox open (design D4).
    fn new_record(&self, name: &str, now: u64) -> Result<Record> {
        let id = super::new_id(|id| self.taken(id))?;
        let id = DeviceId::parse(&id)
            .map_err(|e| Error::new(Code::Internal, format!("a new device id: {e}")))?;
        Ok(Record {
            id,
            name: self.unique_name(name, None),
            created: now,
            hashes: Vec::new(),
            kind: DeviceKind::Web,
            cert: None,
            cert_sha256: None,
            paired_by: None,
            last_seen: None,
            sandboxes: Sandboxes::All,
        })
    }

    /// Adds a `web` device named `name` (made unique) holding `token`.
    pub(super) fn add(&mut self, name: &str, token: Hash, now: u64) -> Result<()> {
        let mut record = self.new_record(name, now)?;
        record.hashes.push(token);
        self.devices.push(record);
        Ok(())
    }

    /// Adds `token` to device `id`; false when the device is gone or is a
    /// Moonlight device, which holds no token.
    pub(super) fn link(&mut self, id: &DeviceId, token: Hash) -> bool {
        match self.devices.iter_mut().find(|d| &d.id == id) {
            Some(record) if record.kind == DeviceKind::Web => {
                record.hashes.push(token);
                true
            }
            _ => false,
        }
    }

    pub(super) fn name_of(&self, id: &DeviceId) -> Option<String> {
        self.find(id).map(|d| d.name.clone())
    }
}

/// The store as it is; an empty one when the file does not exist.
/// `Code::StoreInvalid` when it is no store of this schema, `Code::Internal`
/// when it cannot be read.
pub(super) fn load(ctx: &Ctx) -> Result<Store> {
    match super::read::<Store>(ctx, FILE, Store::valid) {
        Ok(Some(store)) => Ok(store),
        Ok(None) => Ok(Store {
            schema: SCHEMA,
            devices: Vec::new(),
        }),
        Err(Unreadable::Io(e)) => Err(e),
        Err(Unreadable::Invalid(detail)) => {
            Err(super::store_invalid(&super::file(ctx, FILE), detail))
        }
    }
}

/// Writes the store. Called under the store lock.
pub(super) fn save(ctx: &Ctx, store: &Store) -> Result<()> {
    super::write(ctx, FILE, store)
}

/// White space a name is stripped of: Unicode white space plus the
/// separators U+001C to U+001F, the set of Python's `str.isspace`.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Case-blind form for the uniqueness check: upper then lower case, so
/// `ß` and `SS` meet as `ss`, as under Python's `casefold`.
fn fold(name: &str) -> String {
    name.to_uppercase().to_lowercase()
}

/// `name` stripped; `Code::BadDevice` when it is empty, longer than 40
/// characters, or holds a character of Unicode category C* (control,
/// format, private use, unassigned): those reach HTML and terminals, a
/// bidi override among them. The detail never repeats the name. A name is
/// display text only, never part of a path: a `/` in it stays text.
pub(super) fn valid_name(name: &str) -> Result<String> {
    let name = name.trim_matches(is_space);
    let len = name.chars().count();
    if len == 0 || len > NAME_MAX {
        return Err(Error::new(
            Code::BadDevice,
            format!("a device name has 1 to {NAME_MAX} characters"),
        ));
    }
    if has_category_c(name) {
        return Err(Error::new(
            Code::BadDevice,
            "a device name holds no control or format character",
        ));
    }
    Ok(name.to_owned())
}

fn not_found() -> Error {
    Error::new(Code::NotFound, "no device with this id")
}

/// Every device, in the order they signed in or paired. Takes no lock.
pub fn list(ctx: &Ctx) -> Result<Vec<Device>> {
    Ok(load(ctx)?.devices.iter().map(Record::public).collect())
}

/// Device `id`, or None. Takes no lock.
pub fn find(ctx: &Ctx, id: &DeviceId) -> Result<Option<Device>> {
    Ok(load(ctx)?.find(id).map(Record::public))
}

/// The device holding `token`, or None. Runs on every API call: reads the
/// store without a lock and writes nothing, so a revoke applies to the
/// next call. Every stored hash is compared, in constant time each, and
/// the walk does not stop at a match. An empty token is None without a
/// read. A store that cannot be read is an error, never None.
pub fn verify(ctx: &Ctx, token: &str) -> Result<Option<Device>> {
    if token.is_empty() {
        return Ok(None);
    }
    let store = load(ctx)?;
    let want = Hash::of(token);
    let mut found = None;
    for record in &store.devices {
        for hash in &record.hashes {
            if want.matches(hash) && found.is_none() {
                found = Some(record);
            }
        }
    }
    Ok(found.map(Record::public))
}

/// Pairs a Moonlight client: a device of kind `moonlight` named `name`
/// (made unique) holding `cert_pem`, every sandbox open (design D4). The
/// certificate's SHA-256 over its DER bytes, the fingerprint the head
/// keys a client by, identifies the device: a certificate paired already
/// answers its device unchanged and writes nothing, so pairing twice
/// makes no second entry. `Code::BadDevice` for a refused name,
/// `Code::Invalid` (field `cert`) for text that is no PEM certificate.
pub fn add_moonlight(ctx: &Ctx, name: &str, cert_pem: &str) -> Result<Device> {
    add_moonlight_if(ctx, name, cert_pem, None, || Ok(Sandboxes::All), |_| Ok(()))
}

/// [`add_moonlight`] by the device `paired_by` (None: the host's owner),
/// with the sandboxes the new device opens (`grant`) and a veto: `admit`
/// sees what [`moonlight`] would answer with the new device. Both run under
/// the store lock and only for a new certificate; an error of either
/// writes nothing. A certificate paired already keeps its rights and its
/// `paired_by`, and asks neither.
pub fn add_moonlight_if(
    ctx: &Ctx,
    name: &str,
    cert_pem: &str,
    paired_by: Option<&DeviceId>,
    grant: impl FnOnce() -> Result<Sandboxes>,
    admit: impl FnOnce(&[(Device, String, String)]) -> Result<()>,
) -> Result<Device> {
    let name = valid_name(name)?;
    let sha = cert::fingerprint(cert_pem).ok_or_else(|| {
        config::field("cert", "is no PEM certificate (BEGIN CERTIFICATE, base64)")
    })?;
    let _lock = super::lock(ctx)?;
    let mut store = load(ctx)?;
    if let Some(known) = store.devices.iter().find(|d| same_cert(d, &sha)) {
        return Ok(known.public());
    }
    let mut record = store.new_record(&name, super::now(ctx))?;
    record.kind = DeviceKind::Moonlight;
    record.cert = Some(cert_pem.to_owned());
    record.cert_sha256 = Some(sha);
    record.paired_by = paired_by.cloned();
    record.sandboxes = grant()?;
    let device = record.public();
    store.devices.push(record);
    admit(&paired(&store))?;
    save(ctx, &store)?;
    Ok(device)
}

fn same_cert(record: &Record, sha: &Hash) -> bool {
    record.cert_sha256.as_ref().is_some_and(|h| h.matches(sha))
}

/// The Moonlight device whose certificate has the SHA-256 `sha256` (64
/// hex digits); None for no such device and for text of another form.
/// Takes no lock.
pub fn by_cert(ctx: &Ctx, sha256: &str) -> Result<Option<Device>> {
    let Some(want) = super::unhex(&sha256.to_ascii_lowercase()).map(Hash) else {
        return Ok(None);
    };
    let store = load(ctx)?;
    Ok(store
        .devices
        .iter()
        .find(|d| same_cert(d, &want))
        .map(Record::public))
}

/// The device that paired the Moonlight certificate with the SHA-256
/// `sha256`; None for one the host's owner paired or one stored
/// without the key, for no such certificate and for text of another form.
/// Takes no lock.
pub fn paired_by(ctx: &Ctx, sha256: &str) -> Result<Option<DeviceId>> {
    let Some(want) = super::unhex(&sha256.to_ascii_lowercase()).map(Hash) else {
        return Ok(None);
    };
    let store = load(ctx)?;
    Ok(store
        .devices
        .iter()
        .find(|d| same_cert(d, &want))
        .and_then(|d| d.paired_by.clone()))
}

/// Every Moonlight device with its certificate (PEM) and the
/// certificate's SHA-256 as 64 lowercase hex digits, in pairing order:
/// what the head is told. Takes no lock.
pub fn moonlight(ctx: &Ctx) -> Result<Vec<(Device, String, String)>> {
    Ok(paired(&load(ctx)?))
}

fn paired(store: &Store) -> Vec<(Device, String, String)> {
    store
        .devices
        .iter()
        .filter_map(|d| match (&d.cert, &d.cert_sha256) {
            (Some(cert), Some(sha)) => Some((d.public(), cert.clone(), super::hex(&sha.0))),
            _ => None,
        })
        .collect()
}

/// Notes that device `id` was seen now: its `last_seen` is written at
/// most once a minute, so the service calls this on every request at the
/// cost of one read. A clock that went back writes at once. An unknown
/// id writes nothing, and so does a store lock another writer holds (the
/// next call writes): a call never waits for the lock here.
pub fn touch(ctx: &Ctx, id: &DeviceId) -> Result<()> {
    let now = super::now(ctx);
    let fresh = |store: &Store| match store.find(id) {
        None => true,
        Some(d) => d
            .last_seen
            .is_some_and(|t| t <= now && now - t < SEEN_EVERY),
    };
    if fresh(&load(ctx)?) {
        return Ok(());
    }
    let _lock = match super::lock_within(ctx, Duration::ZERO) {
        Ok(lock) => lock,
        Err(e) if e.code == Code::Busy => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut store = load(ctx)?;
    if fresh(&store) {
        return Ok(());
    }
    if let Some(record) = store.devices.iter_mut().find(|d| &d.id == id) {
        record.last_seen = Some(now);
    }
    save(ctx, &store)
}

/// Removes device `id` and with it every token and its certificate, in
/// one write; the next [`verify`] of any token and [`by_cert`] of the
/// certificate are None. `Code::NotFound` when no device has this id.
pub fn revoke(ctx: &Ctx, id: &DeviceId) -> Result<()> {
    remove(ctx, |all| all.iter().position(|d| &d.id == id))
}

/// As [`revoke`] for the device whose id is `key`, else the one named
/// `key`. Both are looked up under the lock: a name looked up before it
/// may name another device by the time the store is written.
pub fn revoke_by_id_or_name(ctx: &Ctx, key: &str) -> Result<()> {
    remove(ctx, |all| by_id_or_name(all, key))
}

fn by_id_or_name(all: &[Record], key: &str) -> Option<usize> {
    all.iter()
        .position(|d| d.id.as_str() == key)
        .or_else(|| all.iter().position(|d| d.name == key))
}

/// Removes the device `pick` finds in the store, under the lock.
fn remove(ctx: &Ctx, pick: impl FnOnce(&[Record]) -> Option<usize>) -> Result<()> {
    let _lock = super::lock(ctx)?;
    let mut store = load(ctx)?;
    let i = pick(&store.devices).ok_or_else(not_found)?;
    store.devices.remove(i);
    save(ctx, &store)
}

/// Gives device `id` the name `name`, under the rules of a new device's
/// name; another device's name gets a suffix, the device's own does not.
/// `Code::BadDevice` for a refused name, `Code::NotFound` for an unknown
/// id.
pub fn rename(ctx: &Ctx, id: &DeviceId, name: &str) -> Result<Device> {
    patch(ctx, id, Some(name), None)
}

/// Sets the sandboxes the device whose id is `key`, else the one named
/// `key`, may open (both looked up under the lock). A list names
/// configured sandboxes only, repeats dropped: `Code::Invalid` (field
/// `sandboxes`) for another name, so a list cannot grant a sandbox
/// created later under a name it held. `Code::NotFound` when `key` names
/// no device.
pub fn set_sandboxes(ctx: &Ctx, key: &str, sandboxes: Sandboxes) -> Result<Device> {
    edit(ctx, |all| by_id_or_name(all, key), None, Some(sandboxes))
}

/// Changes the name and the sandboxes of device `id` in one write, under
/// the rules of [`rename`] and [`set_sandboxes`]; a refused field writes
/// neither. None keeps a field.
pub fn patch(
    ctx: &Ctx,
    id: &DeviceId,
    name: Option<&str>,
    sandboxes: Option<Sandboxes>,
) -> Result<Device> {
    edit(
        ctx,
        |all| all.iter().position(|d| &d.id == id),
        name,
        sandboxes,
    )
}

fn edit(
    ctx: &Ctx,
    pick: impl FnOnce(&[Record]) -> Option<usize>,
    name: Option<&str>,
    sandboxes: Option<Sandboxes>,
) -> Result<Device> {
    let name = name.map(valid_name).transpose()?;
    let _lock = super::lock(ctx)?;
    let mut store = load(ctx)?;
    let i = pick(&store.devices).ok_or_else(not_found)?;
    // Read under the store lock, which comes before the config's: a
    // sandbox renamed or removed after this read is followed by its rename
    // or delete, which takes this lock before it looks at a list (`lists`).
    let sandboxes = sandboxes.map(|s| configured(ctx, s)).transpose()?;
    let name = name.map(|n| store.unique_name(&n, Some(&store.devices[i].id)));
    let record = &mut store.devices[i];
    if let Some(name) = name {
        record.name = name;
    }
    if let Some(sandboxes) = sandboxes {
        record.sandboxes = sandboxes;
    }
    let device = record.public();
    save(ctx, &store)?;
    Ok(device)
}

/// `sandboxes` with every name a configured sandbox and no repeats.
fn configured(ctx: &Ctx, sandboxes: Sandboxes) -> Result<Sandboxes> {
    let Sandboxes::Only(list) = sandboxes else {
        return Ok(Sandboxes::All);
    };
    let cfg = config::load(ctx)?;
    let mut seen = HashSet::new();
    let mut unknown = Vec::new();
    let mut kept = Vec::new();
    for sid in list {
        if !cfg.sandboxes.iter().any(|s| s.name == sid) {
            unknown.push(sid.to_string());
        } else if seen.insert(sid.clone()) {
            kept.push(sid);
        }
    }
    if !unknown.is_empty() {
        return Err(config::field(
            "sandboxes",
            format!("no sandbox {}", unknown.join(", ")),
        ));
    }
    Ok(Sandboxes::Only(kept))
}

/// Ends the sign-in of `token` alone: the device's other tokens (a linked
/// client) stay valid, and the device goes with its last token. A token
/// no device holds changes nothing.
pub fn sign_out(ctx: &Ctx, token: &str) -> Result<()> {
    let want = Hash::of(token);
    let _lock = super::lock(ctx)?;
    let mut store = load(ctx)?;
    let Some(i) = store
        .devices
        .iter()
        .position(|d| d.hashes.iter().any(|h| want.matches(h)))
    else {
        return Ok(());
    };
    store.devices[i].hashes.retain(|h| !want.matches(h));
    if store.devices[i].hashes.is_empty() {
        store.devices.remove(i);
    }
    save(ctx, &store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_new_id_is_none_a_paired_by_still_names() {
        let store: Store = serde_json::from_str(
            r#"{"schema": 1, "devices": [{"id": "0000abcd", "name": "tablet",
                "created": 1, "kind": "moonlight", "paired_by": "1111beef"}]}"#,
        )
        .unwrap();
        assert!(store.taken("0000abcd"));
        assert!(store.taken("1111beef"));
        assert!(!store.taken("2222cafe"));
    }
}

//! Who may use the API over TCP: signed-in devices with their tokens, the
//! one-time invite, and the access requests a device sends without a code;
//! the Moonlight devices the head pairs; which sandboxes each device may
//! open (`rights`); and the devices one podstage takes over from another
//! (`handover`).
//!
//! The store is `state/web/` (mode 0700) with `devices.json`,
//! `invite.json` and `requests.json`, after a handover also one file of it
//! (mode 0600 each), and one lock, `auth.lock`. Every change is read-modify-write under that lock through
//! `fsx::write_private`; the CLI and the service are two processes that
//! both edit the store, and a write that skipped the lock would drop what
//! the other wrote in between, silently. The lock file is never unlinked.
//! Reads take no lock: a reader sees the old file or the new one, and the
//! token check on every API call never waits for a writer.
//!
//! A settings change of `[web] access_requests` holds the store lock
//! across its config write ([`requests::hold`]), so the store lock comes
//! before the config file's lock (`locks` lists the order). Under the
//! store lock the core only reads the config (`config::load` takes no
//! lock); no path takes the two the other way round.
//!
//! Tokens, poll secrets and invite codes are secrets. The store holds
//! their SHA-256 only, but for the codes a handover left for the devices of
//! this host to pick up (`handover::offers`); every comparison runs in constant time over the
//! hash, and none of them, nor a check number, ever goes into an error, an
//! extra or a log line. A token leaves the core exactly once: in the
//! answer of the redeem or of the poll that mints it.
//!
//! Time is the wall clock of `ctx.clock`, in whole Unix seconds: every
//! limit is stored and read by two processes, and a monotonic instant
//! means nothing in another process or after a restart. A deadline that
//! lies further ahead than its own lifetime was written before the clock
//! went back and counts as passed: the invite or request is dead, the
//! address limit lifted. A smaller jump back keeps a deadline and so
//! lengthens it in real time, bounded per jump: the deadline then lies at
//! most its bound ahead. An invite or request lives less than twice its
//! lifetime; an address limit holds at most 300 s from the jump, as the
//! store keeps one bound for both limits, so the 30 s limit after an ask
//! holds less than 330 s in all. An expired record still on disk comes
//! back to life after a jump back that lands inside its lifetime, again
//! bounded per jump by one lifetime; the next change of its store file
//! drops it. A jump forward ends deadlines early.

mod cert;
pub use cert::{canonical_pem, key_matches};
pub mod devices;
pub mod handover;
pub mod invite;
pub mod requests;
pub mod rights;

use std::fmt;
use std::fs::{self, DirBuilder, File, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::{Error, Result};
use crate::fsx::{self, hex};
use crate::locks::{self, FileGuard, Rank};
use crate::paths::Paths;
use crate::run::Ctx;

/// The `schema` every store file carries. A file of another schema is
/// read like a corrupt one.
const SCHEMA: u32 = 1;

/// How long a change waits for the store lock before `Code::Busy`.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// Test hooks, per thread: the store lock's wait, so a test of a busy lock
/// does not wait out 5 s, and a channel told when a change reaches the
/// lock, so a test that holds the lock awaits that point instead of a
/// time. With the feature `failpoints` off the wait is always
/// [`LOCK_WAIT`] and nothing is told.
#[cfg(feature = "failpoints")]
pub mod lock_wait {
    use std::cell::{Cell, RefCell};
    use std::sync::mpsc::SyncSender;
    use std::time::Duration;

    thread_local! {
        static WAIT: Cell<Option<Duration>> = const { Cell::new(None) };
        static REACHED: RefCell<Option<SyncSender<()>>> = const { RefCell::new(None) };
    }

    /// Store changes of this thread wait `wait` for the lock; None
    /// restores [`super::LOCK_WAIT`].
    pub fn set(wait: Option<Duration>) {
        WAIT.with(|w| w.set(wait));
    }

    /// Store changes of this thread send on `reached` before they wait for
    /// the lock, and stop there until the test takes it when the channel
    /// holds none; None stops it.
    pub fn note(reached: Option<SyncSender<()>>) {
        REACHED.with(|r| *r.borrow_mut() = reached);
    }

    pub(super) fn get() -> Duration {
        WAIT.with(Cell::get).unwrap_or(super::LOCK_WAIT)
    }

    pub(super) fn reached() {
        REACHED.with(|r| {
            if let Some(reached) = &*r.borrow() {
                let _ = reached.send(());
            }
        });
    }
}

#[cfg(not(feature = "failpoints"))]
mod lock_wait {
    use std::time::Duration;

    #[inline(always)]
    pub(super) fn get() -> Duration {
        super::LOCK_WAIT
    }

    #[inline(always)]
    pub(super) fn reached() {}
}

/// Random bytes in a token and a poll secret: 256 bits.
const SECRET_BYTES: usize = 32;

/// A token, poll secret or invite code on its way out of the core. Its
/// `Debug` prints no character of it, so a derived `Debug` of an answer
/// that holds one cannot put it into a log line.
pub struct Secret(String);

impl Secret {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The SHA-256 of a secret, stored as 64 lowercase hex digits. A plain
/// hash without salt or stretching: a token and a poll secret carry 256
/// random bits, which no guess reaches, so a slow hash would only cost
/// time on every API call. The invite code (about 30 bits) can be guessed
/// back from its hash in seconds: against a reader of the file only the
/// file mode protects it, against guesses over the API its five tries
/// and its 15 minutes. No `PartialEq`: [`Hash::matches`] is the only
/// comparison, so none can take a time that tells how much agreed.
#[derive(Clone)]
struct Hash([u8; 32]);

impl Hash {
    fn of(secret: &str) -> Hash {
        Hash(Sha256::digest(secret.as_bytes()).into())
    }

    /// Equal in constant time: how long it takes says nothing about how
    /// many leading bytes agree.
    fn matches(&self, other: &Hash) -> bool {
        bool::from(self.0.ct_eq(&other.0))
    }
}

impl Serialize for Hash {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&hex(&self.0))
    }
}

impl<'de> Deserialize<'de> for Hash {
    /// The error names no character of the value.
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Hash, D::Error> {
        let text = String::deserialize(d)?;
        fsx::unhex(&text)
            .map(Hash)
            .ok_or_else(|| serde::de::Error::custom("a hash is 64 lowercase hex digits"))
    }
}

/// Fills `buf` from the operating system's generator (getrandom(2)).
pub fn random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("the system random source failed: {e}"),
        )
    })
}

/// A new token or poll secret: 256 random bits as 64 hex digits, safe in
/// a cookie and a JSON string.
fn new_secret() -> Result<Secret> {
    let mut bytes = [0u8; SECRET_BYTES];
    random(&mut bytes)?;
    Ok(Secret(hex(&bytes)))
}

/// A uniform number in `0..n`, `n` at least 1. Values of the last partial
/// span of `u32` are drawn again, so no result is likelier than another.
fn below(n: u32) -> Result<u32> {
    let n = n.max(1);
    let zone = u32::MAX - u32::MAX % n;
    loop {
        let mut bytes = [0u8; 4];
        random(&mut bytes)?;
        let v = u32::from_le_bytes(bytes);
        if v < zone {
            return Ok(v % n);
        }
    }
}

/// A new id of 8 lowercase hex digits that `taken` does not hold.
fn new_id(taken: impl Fn(&str) -> bool) -> Result<String> {
    loop {
        let mut bytes = [0u8; 4];
        random(&mut bytes)?;
        let id = hex(&bytes);
        if !taken(&id) {
            return Ok(id);
        }
    }
}

/// True for 8 lowercase hex digits, the form of device and request ids.
fn is_id(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// True while `now` is before `expires` and `expires` lies at most
/// `lifetime` ahead: a deadline further ahead was set before the clock
/// went back and counts as passed.
fn live(expires: u64, now: u64, lifetime: u64) -> bool {
    now < expires && expires - now <= lifetime
}

/// The files of the store, without its lock: what `setup::selfupdate`
/// copies before another version may change them. A file missing here would
/// stay as the other version left it when it is taken back, silently.
pub(crate) const STORE_FILES: [&str; 5] = [
    devices::FILE,
    invite::FILE,
    requests::FILE,
    handover::offers::FILE,
    handover::invites::FILE,
];

pub(crate) fn store_dir(paths: &Paths) -> PathBuf {
    paths.state_dir().join("web")
}

fn web_dir(ctx: &Ctx) -> PathBuf {
    store_dir(&ctx.paths)
}

fn file(ctx: &Ctx, name: &str) -> PathBuf {
    web_dir(ctx).join(name)
}

/// `state/web/`, created 0700; an existing folder with any group or other
/// bit is set to 0700. The lock file lives in it, so this runs before the
/// lock: `locks` would create the folder with the umask's mode.
fn ensure_dir(ctx: &Ctx) -> Result<PathBuf> {
    let dir = web_dir(ctx);
    let state = ctx.paths.state_dir();
    fs::create_dir_all(&state).map_err(|e| Error::io("create", &state, &e))?;
    match DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(Error::io("create", &dir, &e)),
    }
    let meta = fs::metadata(&dir).map_err(|e| Error::io("read", &dir, &e))?;
    if meta.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(&dir, Permissions::from_mode(0o700))
            .map_err(|e| Error::io("restrict", &dir, &e))?;
    }
    Ok(dir)
}

/// The store lock, `state/web/auth.lock`, within [`LOCK_WAIT`].
fn lock(ctx: &Ctx) -> Result<FileGuard> {
    lock_within(ctx, lock_wait::get())
}

/// The store lock within `wait`; `Code::Busy` once it has passed.
fn lock_within(ctx: &Ctx, wait: Duration) -> Result<FileGuard> {
    let dir = ensure_dir(ctx)?;
    lock_wait::reached();
    locks::file_lock_ranked(&dir.join("auth.lock"), wait, Rank::AuthStore)
}

/// Writes `value` as the store file `name`, 0600. Called under [`lock`].
fn write<T: Serialize>(ctx: &Ctx, name: &str, value: &T) -> Result<()> {
    let path = file(ctx, name);
    let bytes = serde_json::to_vec(value).map_err(|e| {
        Error::new(Code::Internal, format!("cannot encode {name}: {e}"))
            .with("path", path.to_string_lossy().into_owned())
    })?;
    fsx::write_private(&path, &bytes)
}

/// Removes the store file `name` and syncs the folder, so a spent invite
/// does not come back after a power loss; a missing file is fine. Called
/// under [`lock`].
fn remove(ctx: &Ctx, name: &str) -> Result<()> {
    let path = file(ctx, name);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::io("remove", &path, &e)),
    }
    let dir = web_dir(ctx);
    File::open(&dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| Error::io("sync", &dir, &e))
}

/// Whether this version can read who may use the API. The other files of
/// the store live for minutes and read as empty when they do not fit.
pub(crate) fn readable(ctx: &Ctx) -> Result<()> {
    devices::load(ctx).map(drop)
}

/// Why a store file could not be read.
enum Unreadable {
    /// The file could not be opened or read.
    Io(Error),
    /// It is no JSON of the expected shape, or of another schema. The
    /// detail gives the position only, never a value from the file.
    Invalid(String),
}

/// The store file `name` as `T`; None when it does not exist. `valid`
/// adds the checks serde cannot express (schema, unique ids).
fn read<T: DeserializeOwned>(
    ctx: &Ctx,
    name: &str,
    valid: impl Fn(&T) -> bool,
) -> std::result::Result<Option<T>, Unreadable> {
    let path = file(ctx, name);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Unreadable::Io(Error::io("read", &path, &e))),
    };
    match serde_json::from_slice::<T>(&bytes) {
        Ok(value) if valid(&value) => Ok(Some(value)),
        Ok(_) => Err(Unreadable::Invalid(format!(
            "{name} is not a store of schema {SCHEMA}"
        ))),
        Err(e) => Err(Unreadable::Invalid(format!(
            "{name} is invalid at line {} column {}",
            e.line(),
            e.column()
        ))),
    }
}

/// `Code::StoreInvalid` for `path`, with `detail` from [`read`].
fn store_invalid(path: &Path, detail: String) -> Error {
    Error::new(Code::StoreInvalid, detail).with("path", path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;

    use super::STORE_FILES;

    fn names(dir: &Path, found: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                names(&path, found);
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            let named = text.split("const FILE: &str = \"").skip(1);
            found.extend(named.filter_map(|t| Some(t.split_once('"')?.0.to_owned())));
        }
    }

    #[test]
    fn test_every_store_file_is_listed() {
        let mut found = BTreeSet::new();
        names(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/auth"),
            &mut found,
        );
        let listed: BTreeSet<String> = STORE_FILES.iter().map(|f| (*f).to_owned()).collect();
        assert_eq!(found, listed);
    }
}

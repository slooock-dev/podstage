//! The prefix lock (R-PLK-01 to R-PLK-05): one `flock` file per prefix
//! folder that lies outside every sandbox HOME, `DATA_DIR/locks/<first 16
//! hex digits of sha1(realpath)>.lock`. Every entry and every spelling of
//! one folder shares it: two Wine servers on one prefix corrupt it,
//! silently.
//!
//! The runner of a session is the only long holder ([`hold`], which also
//! takes a game's save lock `save-<game>.lock`); the host takes it only
//! for an operation on the folder ([`take`]) and probes it ([`probe`]). A probe never creates the file and counts a file it
//! cannot open or probe as held: "free" would let a switch or a delete
//! act on a prefix a game runs in. Lock files are never removed: a new
//! inode beside a held one would be "the" lock too.
//!
//! The holder record `share_dir/app/locks/<hex>.json` is written by the
//! runner after it took the lock. It is a hint for a person: whether the
//! lock is free is the probe's answer alone, and the record's pid is the
//! session's and is never looked up or signalled on the host.

use std::ffi::{OsStr, OsString};
use std::fs::{File, TryLockError};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::session_files::LockHolderFile;
use podstage_proto::session_files::limits::LOCK_HOLDER_FILE_BYTES;
use podstage_proto::session_files::paths::{APP_SHARE, HOLDER_SUFFIX, LOCK_SUFFIX, SHARE_LOCKS};
use podstage_proto::{Code, Sid};
use sha1::{Digest, Sha1};

use super::gamedir::{Got, poll_lock, read_in};
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::paths;
use crate::run::Ctx;

/// A held prefix lock; dropping it unlocks (an explicit unlock, so a
/// program started meanwhile that holds a copy of the descriptor does not
/// keep it).
#[derive(Debug)]
pub struct PrefixGuard {
    file: File,
    path: PathBuf,
    _order: crate::locks::order::Entered,
}

impl PrefixGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrefixGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// A lock file the runner holds ([`hold`]). Dropped, its descriptor is
/// closed and never unlocked: the lock is released once no copy of the
/// descriptor is open. The runner passes the prefix lock to its game, so a
/// game (or a child of it) that outlives the runner keeps the prefix
/// locked (R-PLK-03). An unlock would release every copy at once, and a
/// second Wine server could start on the prefix the lingering one still
/// writes, silently.
#[derive(Debug)]
pub struct Held {
    file: File,
    path: PathBuf,
}

impl Held {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The descriptor, for the one program that is to keep the lock.
    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

/// What a [`probe`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// No file, or a file nobody holds.
    Free,
    /// Held, or the file could not be opened or probed (`why` says so).
    Held { why: String },
}

impl Probe {
    pub fn held(&self) -> bool {
        matches!(self, Probe::Held { .. })
    }
}

/// The name of the lock file of `prefix`: the first 16 hex digits of the
/// SHA-1 of its path with links resolved, as far as it exists.
pub fn name(prefix: &Path) -> String {
    let real = paths::resolve(prefix);
    let digest = Sha1::digest(real.as_os_str().as_encoded_bytes());
    let mut out = String::with_capacity(16 + LOCK_SUFFIX.len());
    for b in &digest[..8] {
        out.push_str(&format!("{b:02x}"));
    }
    out.push_str(LOCK_SUFFIX);
    out
}

/// `DATA_DIR/locks/<name>.lock` of `prefix`.
pub fn path(ctx: &Ctx, prefix: &Path) -> PathBuf {
    ctx.paths.locks_dir().join(name(prefix))
}

/// Whether someone holds the lock of `prefix`: opened read only beneath
/// the locks folder with no link followed, never created, probed with
/// `LOCK_EX|LOCK_NB` and unlocked at once. No folder or no file: free.
/// A file that is no regular file, cannot be opened or cannot be probed:
/// held, with a log line. The probe holds the lock for an instant; a
/// runner that meets it waits (it polls for a second).
pub fn probe(ctx: &Ctx, prefix: &Path) -> Probe {
    probe_file(ctx, &name(prefix))
}

/// [`probe`] of lock file `file` of the locks folder by its name: a
/// game's save lock (`save-<id>.lock`) as well as a prefix lock.
pub fn probe_file(ctx: &Ctx, file: &str) -> Probe {
    probe_in(
        &ctx.paths.locks_dir(),
        OsStr::new(file),
        ProbeMode::Exclusive,
    )
}

/// How a probe tries a lock for its instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeMode {
    /// `LOCK_EX|LOCK_NB`: the host's own probes ([`probe`]).
    Exclusive,
    /// `LOCK_SH|LOCK_NB`: the save engine's look at the lock a vault names
    /// (`saves::liveness`); two shared probes never read each other as a
    /// holder.
    Shared,
}

/// The one probe of a lock file: `file` of folder `dir`, the folder and
/// the file opened read only with no link followed, never created, tried
/// in `mode` and unlocked at once. No folder or no file: free. A folder or
/// a file that cannot be opened, a file that is no regular file, a probe
/// that fails: held, with a log line, as "free" would let an operation act
/// on a prefix a game runs in.
pub fn probe_in(dir: &Path, file: &OsStr, mode: ProbeMode) -> Probe {
    let at = dir.join(file);
    let held = |why: String| {
        log::warn!("lock {} read as held: {why}", at.display());
        Probe::Held { why }
    };
    let folder = match Folder::open_beneath(dir, &[], false) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Probe::Free,
        Err(e) => return held(format!("its folder cannot be opened ({e})")),
    };
    let opened = match folder.open_lock(file, false) {
        Ok(Some(f)) => f,
        Ok(None) => return Probe::Free,
        Err(e) => return held(format!("cannot be opened ({e})")),
    };
    let tried = match mode {
        ProbeMode::Exclusive => opened.try_lock(),
        ProbeMode::Shared => opened.try_lock_shared(),
    };
    match tried {
        Ok(()) => {
            let _ = opened.unlock();
            Probe::Free
        }
        Err(TryLockError::WouldBlock) => Probe::Held {
            why: "a game runs on the prefix".into(),
        },
        Err(TryLockError::Error(e)) => held(format!("cannot be probed ({e})")),
    }
}

/// The host takes the lock of `prefix` for an operation on the folder
/// (a switch, a delete): the file is made when missing, the lock taken
/// without waiting. `LockBusy` while a game runs there.
pub fn take(ctx: &Ctx, prefix: &Path) -> Result<PrefixGuard> {
    let at = path(ctx, prefix);
    let dir = ctx.paths.locks_dir();
    let folder = Folder::own(&dir).map_err(|e| Error::io("open", &dir, &e))?;
    let file = folder
        .open_lock(OsStr::new(&name(prefix)), true)
        .map_err(|e| Error::io("open", &at, &e))?
        .ok_or_else(|| Error::new(Code::Internal, format!("{} was not made", at.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(PrefixGuard {
            file,
            path: at,
            _order: crate::locks::order::enter(crate::locks::Rank::Prefix),
        }),
        Err(TryLockError::WouldBlock) => Err(busy(ctx, prefix)),
        Err(TryLockError::Error(e)) => Err(Error::io("lock", &at, &e)),
    }
}

/// `LockBusy` while [`probe`] reads the lock of `prefix` as held; takes
/// nothing and makes no file.
pub(crate) fn refuse_held(ctx: &Ctx, prefix: &Path) -> Result<()> {
    if probe(ctx, prefix).held() {
        return Err(busy(ctx, prefix));
    }
    Ok(())
}

/// `LockBusy` for the prefix, naming the holder's session when a record
/// names one.
fn busy(ctx: &Ctx, prefix: &Path) -> Error {
    let who = holder(ctx, prefix)
        .map(|(sid, _)| format!("in the session of {sid}"))
        .unwrap_or_else(|| "in another session".into());
    Error::new(
        Code::LockBusy,
        format!("a game runs on {} {who}", prefix.display()),
    )
}

/// Who the runner of a session is, for its holder record.
#[derive(Debug, Clone)]
pub struct Holder {
    pub game: String,
    /// The holder's sandbox as text, empty for none.
    pub session: String,
    /// The share folder's `locks`, where the record goes.
    pub records: PathBuf,
    /// The time of the take, ISO 8601.
    pub since: String,
}

/// The runner takes the lock file `lock` (a prefix lock the session's
/// games list names, or a game's save lock): opened read only beneath its
/// folder, never created; `LOCK_EX|LOCK_NB` polled every 50 ms until
/// `wait` has passed (the limit `LockFile.wait` of the contract). Then the
/// holder record is written; a record that cannot be written is logged and
/// the lock kept, the record is a hint. A missing file is `NotFound` (the
/// lock folder is not mounted: never run unlocked, never make it); a lock
/// held past the wait is `LockBusy`.
pub fn hold(_ctx: &Ctx, lock: &Path, holder: &Holder, wait: Duration) -> Result<Held> {
    let (dir, file_name) = split(lock)?;
    let missing = || {
        Error::new(
            Code::NotFound,
            format!(
                "the lock {} is missing; the game does not run unlocked",
                lock.display()
            ),
        )
    };
    let folder = match Folder::open_beneath(dir, &[], false) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(missing()),
        Err(e) => return Err(Error::io("open", dir, &e)),
    };
    let file = folder
        .open_lock(file_name, false)
        .map_err(|e| Error::io("open", lock, &e))?
        .ok_or_else(missing)?;
    poll_lock(&file, wait).map_err(|e| {
        if e.kind() == io::ErrorKind::WouldBlock {
            Error::new(
                Code::LockBusy,
                format!("{} is held by another game", lock.display()),
            )
        } else {
            Error::io("lock", lock, &e)
        }
    })?;
    let held = Held {
        file,
        path: lock.to_path_buf(),
    };
    if let Err(e) = write_record(file_name, holder) {
        log::warn!(
            "{} is held without a holder record: {}",
            lock.display(),
            e.detail
        );
    }
    Ok(held)
}

/// Writes the holder record of the lock file `file_name` into
/// `holder.records`.
fn write_record(file_name: &OsStr, holder: &Holder) -> Result<()> {
    let record = LockHolderFile {
        game: holder.game.clone(),
        session: holder.session.clone(),
        since: holder.since.clone(),
        pid: std::process::id(),
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("cannot write the holder record: {e}"),
        )
    })?;
    let name = record_name(file_name);
    let records = Folder::open_beneath(&holder.records, &[], false)
        .or_else(|_| {
            std::fs::create_dir_all(&holder.records)?;
            Folder::open_beneath(&holder.records, &[], false)
        })
        .map_err(|e| Error::io("open", &holder.records, &e))?;
    // Written as `<hex>.json.<pid>` and renamed over the record, as the
    // contract's Atomic says: a reader never sees half a record.
    let mut tmp = name.clone();
    tmp.push(format!(".{}", std::process::id()));
    let written = (|| -> io::Result<()> {
        let _ = records.remove(&tmp);
        let mut f = records.create_file(&tmp, 0o644)?;
        use std::io::Write;
        f.write_all(&bytes)?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        records.replace(&tmp, &name)
    })();
    if let Err(e) = written {
        let _ = records.remove(&tmp);
        return Err(Error::io("write", &holder.records.join(&name), &e));
    }
    Ok(())
}

/// The holder record of the lock of `prefix`, with the sandbox whose share
/// folder holds it, read only while the lock is held: a free lock's record
/// names a past holder. None when free, or when no record reads.
pub fn holder(ctx: &Ctx, prefix: &Path) -> Option<(Sid, LockHolderFile)> {
    holder_file(ctx, &name(prefix))
}

/// [`holder`] of lock file `file` of the locks folder by its name. Of the
/// records in several share folders (one left by an ended session) the
/// one with the newest `since` names the holder; the runner writes it in
/// one ISO 8601 form, which compares as text.
pub fn holder_file(ctx: &Ctx, file: &str) -> Option<(Sid, LockHolderFile)> {
    if !probe_file(ctx, file).held() {
        return None;
    }
    let record = record_name(OsStr::new(file)).to_string_lossy().into_owned();
    let cfg = crate::config::load(ctx).ok()?;
    let mut newest: Option<(Sid, LockHolderFile)> = None;
    for sid in cfg.sandboxes.iter().map(|s| s.name.clone()) {
        let share = ctx.paths.share_dir(&sid);
        let records = [OsStr::new(APP_SHARE), OsStr::new(SHARE_LOCKS)];
        let Ok(folder) = Folder::open_beneath(&share, &records, false) else {
            continue;
        };
        if let Got::Bytes(bytes) = read_in(&folder, &record, LOCK_HOLDER_FILE_BYTES)
            && let Ok(file) = serde_json::from_slice::<LockHolderFile>(&bytes)
            && newest.as_ref().is_none_or(|(_, n)| file.since > n.since)
        {
            newest = Some((sid, file));
        }
    }
    newest
}

/// The holder record's name of the lock file `lock`: `HOLDER_SUFFIX`
/// replaces its `LOCK_SUFFIX` (`<hex>.lock` gives `<hex>.json`), as the
/// contract names it. Writer and reader take it from here; a reader that
/// builds it otherwise finds no record, and a held lock names no holder,
/// silently.
fn record_name(lock: &OsStr) -> OsString {
    let bytes = lock.as_bytes();
    let stem = bytes.strip_suffix(LOCK_SUFFIX.as_bytes()).unwrap_or(bytes);
    let mut name = OsStr::from_bytes(stem).to_owned();
    name.push(HOLDER_SUFFIX);
    name
}

fn split(lock: &Path) -> Result<(&Path, &OsStr)> {
    match (lock.parent(), lock.file_name()) {
        (Some(dir), Some(name)) => Ok((dir, name)),
        _ => Err(Error::new(
            Code::Invalid,
            format!("{} names no lock file", lock.display()),
        )),
    }
}

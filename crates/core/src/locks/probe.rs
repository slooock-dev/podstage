//! Looks at a lock without a hold: one lock file probed, and the session
//! locks of every sandbox listed from the lock folder.

use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;

use podstage_proto::{Code, Sid};
use rustix::fs::{Mode as FileMode, OFlags};
use rustix::io::Errno;

use super::{LOCK_FOLDER_MAX, Mode, runtime};
use crate::error::{Error, Result};
use crate::run::Ctx;

/// True while someone holds `path` in a mode that conflicts with `mode`,
/// this thread included. Takes and drops the lock at once and creates
/// nothing. A missing file is free: nobody can hold it. Every other open
/// or lock error is busy, with a log line.
pub(super) fn probe(path: &Path, mode: Mode) -> bool {
    // Opened for writing: where flock is emulated with POSIX locks, an
    // exclusive lock needs a descriptor open for writing, and a read-only
    // one fails every probe.
    let file = match File::options().append(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
        Err(e) => {
            log::warn!(
                "cannot open {} to probe it, read as busy: {e}",
                path.display()
            );
            return true;
        }
    };
    let tried = match mode {
        Mode::Shared => file.try_lock_shared(),
        Mode::Exclusive => file.try_lock(),
    };
    match tried {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Error(e)) => {
            log::warn!("cannot probe {}, read as busy: {e}", path.display());
            true
        }
    }
}

/// The sandboxes whose session lock is held, by any process and by this
/// thread, ascending; `_runtime` as [`Sid::RUNTIME`]. Every lock file of
/// `data_dir/runtime/locks/` is probed, so a sandbox no config names any
/// more is seen too (lock files are never unlinked); a missing folder
/// holds none. A name that is no `<sid>.lock` is no lock a start takes
/// and is skipped.
///
/// Reads at most [`LOCK_FOLDER_MAX`] entries, creates nothing and follows
/// no link in the folder. `Code::NoAnswer` when the folder cannot be
/// listed or holds more entries, and for a `<sid>.lock` that is no regular
/// file or cannot be opened or probed: a start opens its lock file through
/// a link, so a lock taken there is not seen by a look at the link.
pub fn held_sandboxes(ctx: &Ctx) -> Result<Vec<Sid>> {
    let dir = runtime(ctx).join("locks");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(unprobed(&dir, &e.to_string())),
    };
    let mut held = Vec::new();
    for (n, entry) in entries.enumerate() {
        if n >= LOCK_FOLDER_MAX {
            return Err(unprobed(
                &dir,
                &format!("it holds more than {LOCK_FOLDER_MAX} entries"),
            ));
        }
        let entry = entry.map_err(|e| unprobed(&dir, &e.to_string()))?;
        let Some(sid) = lock_sid(&entry.file_name()) else {
            continue;
        };
        let path = entry.path();
        // The kind as listed, a link not followed.
        let regular = entry
            .file_type()
            .map_err(|e| unprobed(&path, &e.to_string()))?
            .is_file();
        if !regular {
            return Err(unprobed(&path, "it is no regular file"));
        }
        if probe_entry(&path)? {
            held.push(sid);
        }
    }
    held.sort();
    Ok(held)
}

/// The sandbox a lock file name belongs to: `<sid>.lock`.
fn lock_sid(name: &OsStr) -> Option<Sid> {
    let stem = name.to_str()?.strip_suffix(".lock")?;
    if stem == Sid::RUNTIME.as_str() {
        return Some(Sid::RUNTIME);
    }
    Sid::parse(stem).ok()
}

/// True while the lock file at `path` is held exclusive. Opened for
/// writing ([`probe`] says why), without create, without following a link
/// and without blocking on a fifo swapped in since the listing.
fn probe_entry(path: &Path) -> Result<bool> {
    let flags =
        OFlags::WRONLY | OFlags::APPEND | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match rustix::fs::open(path, flags, FileMode::empty()) {
        Ok(fd) => File::from(fd),
        // Gone since the listing: nobody can hold it.
        Err(Errno::NOENT) => return Ok(false),
        Err(e) => return Err(unprobed(path, &io::Error::from(e).to_string())),
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(unprobed(path, "it is no regular file"));
    }
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(unprobed(path, &e.to_string())),
    }
}

fn unprobed(path: &Path, why: &str) -> Error {
    Error::new(
        Code::NoAnswer,
        format!(
            "whether a session is starting or stopping cannot be told: {}: {why}",
            path.display()
        ),
    )
    .with("path", path.to_string_lossy().into_owned())
}

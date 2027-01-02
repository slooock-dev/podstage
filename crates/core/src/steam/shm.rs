//! The shared memory Steam leaves in a session container. Every Steam
//! makes segments `u<uid>-Shm_<hex>` in `/dev/shm`, two of them 25 MB under
//! a new name each time, and removes none at its end. The container's
//! `/dev/shm` holds 1 GB: about 20 starts fill it, and the next Steam dies
//! of SIGBUS seconds after its start, silently but for its exit status.
//!
//! Steam and the games it starts hold their segments open and mapped, and
//! find those of a fixed name by that name: once removed, the next process
//! makes a new, empty one beside the one Steam holds. Hence only without a
//! Steam. A process that outlived its Steam keeps what it holds, and the
//! kernel frees that memory at its end.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

use crate::fsx::{Folder, Kind};
use crate::steam::procs;
use crate::sys::Procs;

/// Where a session's Steam makes its segments: the app sandbox shares the
/// container's.
pub const SHM: &str = "/dev/shm";

/// The digits of a segment's name: a 32-bit number without leading zeros.
const MAX_HEX: usize = 8;

/// Removes the segments an ended Steam of the own user left in `shm` and
/// counts them; None, and nothing removed, while a Steam of any HOME runs
/// or may run. Only regular files of Steam's own name go:
/// `u<uid>-ValveIPCSharedObj-Steam` has one name for good and stays.
pub fn clear(procs: &dyn Procs, shm: &Path) -> io::Result<Option<usize>> {
    if procs::any_steam(procs).possible() {
        return Ok(None);
    }
    let folder = Folder::open_beneath(shm, &[], false)?;
    let prefix = format!("u{}-Shm_", procs.own_uid());
    let mut removed = 0;
    for name in folder.names()? {
        if !segment(&name, &prefix) {
            continue;
        }
        if folder
            .lstat(&name)?
            .is_some_and(|m| m.kind == Kind::Regular)
        {
            folder.remove(&name)?;
            removed += 1;
        }
    }
    Ok(Some(removed))
}

fn segment(name: &OsStr, prefix: &str) -> bool {
    let digits = name.to_str().and_then(|n| n.strip_prefix(prefix));
    digits.is_some_and(|d| {
        (1..=MAX_HEX).contains(&d.len())
            && d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

//! The file system a folder lies on: its free space, and whether the folder
//! is a mount point: its device against its parent's, and this process's
//! mount table for a bind mount, which keeps its parent's device.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::failpoint;

/// The longest mount table read; a longer one counts as one that cannot be
/// read: cut short, it could miss the folder.
const MOUNT_TABLE_MAX: u64 = 4 << 20;

/// Whether the folder `dir` is a mount point, judged on the resolved path:
/// its device differs from its parent's, or this process's mount table
/// (`/proc/self/mountinfo`) names it as a mount point. The table catches a
/// bind mount, which keeps its parent's device. False for `/` and for a
/// path that does not exist; a mount below `dir` does not count. An error
/// when a device or the table cannot be read: the caller decides what that
/// means.
pub fn mount_point(dir: &Path) -> io::Result<bool> {
    let dir = super::canonicalize_lax(dir);
    let Some(parent) = dir.parent() else {
        return Ok(false);
    };
    let own = match device(&dir) {
        Ok(dev) => dev,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if device(parent)? != own {
        return Ok(true);
    }
    Ok(mount_points(&mount_table()?).any(|p| p == dir))
}

/// The mount points of this process's mount table that lie below the
/// folder `dir` (resolved), sorted; `dir` itself is not one of them. A
/// removal of `dir` with its content would empty each of them, a copy
/// would take each whole. An error when the table cannot be read.
pub fn mounts_below(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let dir = super::canonicalize_lax(dir);
    let table = mount_table()?;
    let mut below: Vec<PathBuf> = mount_points(&table)
        .filter(|p| p != &dir && p.starts_with(&dir))
        .collect();
    below.sort();
    below.dedup();
    Ok(below)
}

/// The free bytes of the file system of `dir` for this user.
pub fn free(dir: &Path) -> io::Result<u64> {
    let stat = rustix::fs::statvfs(dir)?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// The device of `path`, links followed; a test sets it with
/// [`failpoint::device`].
fn device(path: &Path) -> io::Result<u64> {
    if let Some(dev) = failpoint::device_of(path) {
        return Ok(dev);
    }
    fs::metadata(path).map(|m| m.dev())
}

/// This process's mount table, at most [`MOUNT_TABLE_MAX`] bytes; a test
/// sets its text with [`failpoint::mount_table`].
fn mount_table() -> io::Result<Vec<u8>> {
    if let Some(table) = failpoint::mount_table_of() {
        return table;
    }
    super::read_capped(File::open("/proc/self/mountinfo")?, MOUNT_TABLE_MAX)?.ok_or_else(|| {
        io::Error::other(format!(
            "the mount table is longer than {MOUNT_TABLE_MAX} bytes"
        ))
    })
}

/// The mount points of a `mountinfo` table: the fifth field of each line
/// with its octal escapes decoded (`\040` is a space). A line with fewer
/// fields names none.
fn mount_points(table: &[u8]) -> impl Iterator<Item = PathBuf> + '_ {
    table
        .split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(4))
        .map(unescape)
}

/// `field` with each `\` and three octal digits replaced by that byte; any
/// other `\` stays as it is.
fn unescape(field: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(field.len());
    let mut i = 0;
    while i < field.len() {
        let byte = field
            .get(i + 1..i + 4)
            .filter(|_| field[i] == b'\\')
            .and_then(|digits| {
                let mut value = 0u32;
                for d in digits {
                    let digit = char::from(*d).to_digit(8)?;
                    value = value * 8 + digit;
                }
                u8::try_from(value).ok()
            });
        match byte {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(field[i]);
                i += 1;
            }
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

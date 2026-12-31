//! What an entry of a [`Folder`] carries beside its bytes: extended
//! attributes, the owner, and overlayfs's whiteout.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use rustix::fs as at;
use rustix::fs::{AtFlags, FileType};
use rustix::io::Errno;

use super::{Folder, check_name};

/// The most bytes the kernel lists of one entry (`XATTR_LIST_MAX`).
const LIST_MAX: usize = 1 << 16;

impl Folder {
    /// The names of the folder's own extended attributes. Empty where the
    /// file system has none.
    pub fn xattrs(&self) -> io::Result<Vec<OsString>> {
        names(|buf| at::flistxattr(&self.fd, buf))
    }

    /// [`Folder::xattrs`] of entry `name`, a link not followed. It is
    /// listed through `/proc/self/fd`, so the entry is not opened and need
    /// not be readable.
    pub fn xattrs_of(&self, name: &OsStr) -> io::Result<Vec<OsString>> {
        check_name(name)?;
        let folder = format!("/proc/self/fd/{}", self.fd.as_raw_fd());
        let path = Path::new(&folder).join(name);
        names(|buf| at::llistxattr(&path, buf))
    }

    /// The user and the group of the folder.
    pub fn owner(&self) -> io::Result<(u32, u32)> {
        let stat = at::fstat(&self.fd)?;
        Ok((stat.st_uid, stat.st_gid))
    }

    /// Whether `name` is overlayfs's whiteout, a character device 0:0.
    pub fn is_whiteout(&self, name: &OsStr) -> io::Result<bool> {
        check_name(name)?;
        let stat = at::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        Ok(kind == FileType::CharacterDevice && stat.st_rdev == 0)
    }
}

/// The names `list` fills a buffer with, each ended by a NUL.
fn names(list: impl Fn(&mut [u8]) -> rustix::io::Result<usize>) -> io::Result<Vec<OsString>> {
    let mut buf = vec![0; 1 << 10];
    let len = match list(&mut buf) {
        Err(Errno::RANGE) => {
            buf.resize(LIST_MAX, 0);
            list(&mut buf)
        }
        other => other,
    };
    match len {
        Ok(len) => Ok(buf[..len]
            .split(|b| *b == 0)
            .filter(|name| !name.is_empty())
            .map(|name| OsStr::from_bytes(name).to_owned())
            .collect()),
        Err(Errno::NOTSUP) => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

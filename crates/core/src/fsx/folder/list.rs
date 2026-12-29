//! The listing of a [`Folder`]: its entries with their kinds.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt;

use rustix::fs as at;
use rustix::fs::FileType;

use super::{Folder, Kind};

/// The entries of a [`Folder`] ([`Folder::entries`]).
pub struct Entries<'a> {
    pub(super) folder: &'a Folder,
    pub(super) dir: at::Dir,
}

impl Iterator for Entries<'_> {
    type Item = io::Result<(OsString, Kind)>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let entry = match self.dir.next()? {
                Ok(entry) => entry,
                Err(e) => return Some(Err(e.into())),
            };
            let bytes = entry.file_name().to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            let name = OsString::from_vec(bytes.to_vec());
            let kind = match entry.file_type() {
                FileType::RegularFile => Kind::Regular,
                FileType::Directory => Kind::Dir,
                FileType::Symlink => Kind::Link,
                // A file system that does not name the kind in the listing.
                FileType::Unknown => match self.folder.lstat(&name) {
                    Ok(Some(meta)) => meta.kind,
                    Ok(None) => continue,
                    Err(e) => return Some(Err(e)),
                },
                _ => Kind::Other,
            };
            return Some(Ok((name, kind)));
        }
    }
}

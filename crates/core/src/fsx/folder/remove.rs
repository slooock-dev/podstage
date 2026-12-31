//! The removal of a [`Folder`]'s entries: one file or link, or a whole
//! tree that stops at a mount point below it; and whether an entry is one.

use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;

use rustix::fs as at;
use rustix::fs::{AtFlags, Mode, OFlags};
use rustix::io::Errno;

use super::{Folder, Kind, Meta, check_name, failpoint};

/// Where a folder lies, for [`Folder::remove_all`]: its device and, where
/// the kernel names them, its mount id and whether it is a mount root.
#[derive(Debug, Clone, Copy)]
struct Place {
    dev: u64,
    mnt: Option<u64>,
    mount_root: bool,
}

impl Place {
    /// Whether a folder at `self` lies on another mount than one at
    /// `start`. Another device counts too: a btrfs subvolume or a test's
    /// device.
    fn crosses(self, start: Place) -> bool {
        self.mount_root
            || self.dev != start.dev
            || matches!((self.mnt, start.mnt), (Some(a), Some(b)) if a != b)
    }
}

impl Folder {
    /// Removes file or link `name` itself; false when it was not there. A
    /// folder is `EISDIR`.
    pub fn remove(&self, name: &OsStr) -> io::Result<bool> {
        check_name(name)?;
        match at::unlinkat(&self.fd, name, AtFlags::empty()) {
            Ok(()) => Ok(true),
            Err(Errno::NOENT) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Removes `name` and everything below it. A link, here or inside, is
    /// removed as a link, never followed. A folder on another mount than
    /// this folder (another device, a mount root, another mount id) is
    /// refused with `CrossesDevices` before anything in it is touched: a
    /// drive or a bind mount below a tree is never emptied. What was
    /// removed before the refusal stays removed; a caller that must not
    /// remove half a tree asks [`super::mounts_below`] first.
    pub fn remove_all(&self, name: &OsStr) -> io::Result<()> {
        let start = self.place()?;
        self.remove_tree(name, start, false)
    }

    /// [`Folder::remove_all`] that first gives each folder of the tree
    /// owner write, after the mount check: a 0555 folder (as wine and
    /// `cp -a` of a wine prefix leave some) refuses its entries' removal
    /// otherwise, and every retry stops at it. A folder on another mount
    /// is refused before its mode changes, so nothing on a drive below is
    /// touched. A mode that cannot be set leaves the removal to answer.
    pub fn remove_all_writable(&self, name: &OsStr) -> io::Result<()> {
        let start = self.place()?;
        self.remove_tree(name, start, true)
    }

    /// Whether entry `name`, a link not followed, lies on another mount
    /// than this folder: a mount point, or another device. An overlay that
    /// has this folder in a layer shows what lies below such a mount, not
    /// what is read here.
    pub fn crosses(&self, name: &OsStr) -> io::Result<bool> {
        check_name(name)?;
        let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let entry = at::openat(&self.fd, name, flags, Mode::empty())?;
        Ok(place(entry.as_fd())?.crosses(self.place()?))
    }

    fn remove_tree(&self, name: &OsStr, start: Place, writable: bool) -> io::Result<()> {
        match self.lstat(name)? {
            None => Ok(()),
            Some(Meta {
                kind: Kind::Dir, ..
            }) => {
                let child = self.open_dir(name)?;
                if child.place()?.crosses(start) {
                    let shown = child.real_path().unwrap_or_else(|_| PathBuf::from(name));
                    return Err(io::Error::new(
                        io::ErrorKind::CrossesDevices,
                        format!(
                            "{} is a mount point or lies on another file system; \
                             nothing on it is removed",
                            shown.display()
                        ),
                    ));
                }
                if writable && let Ok(mode) = child.mode() {
                    let _ = child.set_mode(mode | 0o700);
                }
                for entry in child.names()? {
                    child.remove_tree(&entry, start, writable)?;
                }
                drop(child);
                at::unlinkat(&self.fd, name, AtFlags::REMOVEDIR).map_err(io::Error::from)
            }
            Some(_) => self.remove(name).map(|_| ()),
        }
    }

    fn place(&self) -> io::Result<Place> {
        place(self.fd.as_fd())
    }
}

/// The device and mount of what `fd` holds: `fstat` for the device (a test
/// sets one with [`failpoint::device`]), `statx` for the mount id and
/// whether it is a mount root, where the kernel names them.
fn place(fd: BorrowedFd<'_>) -> io::Result<Place> {
    let dev = match failpoint::device_of_folder(fd) {
        Some(dev) => dev,
        None => at::fstat(fd)?.st_dev,
    };
    let want = at::StatxFlags::MNT_ID;
    let (mnt, mount_root) = match at::statx(fd, "", AtFlags::EMPTY_PATH, want) {
        Ok(st) => (
            (st.stx_mask & want.bits() != 0).then_some(st.stx_mnt_id),
            st.stx_attributes_mask
                .contains(at::StatxAttributes::MOUNT_ROOT)
                && st.stx_attributes.contains(at::StatxAttributes::MOUNT_ROOT),
        ),
        Err(Errno::NOSYS) => (None, false),
        Err(e) => return Err(e.into()),
    };
    Ok(Place {
        dev,
        mnt,
        mount_root,
    })
}

//! [`Folder`]: an open folder whose entries are reached by name only.

use std::collections::hash_map::RandomState;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::hash::BuildHasher;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rustix::fs as at;
use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::failpoint;

mod fifo;
mod list;
mod marks;
mod remove;

pub use list::Entries;

/// What an entry of a [`Folder`] is, a link not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Regular,
    Dir,
    Link,
    Other,
}

/// An entry of a [`Folder`] as `lstat` sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub kind: Kind,
    pub mtime: SystemTime,
    /// The last change of the content, the name or the attributes
    /// (`ctime`): no program can set it back.
    pub changed: SystemTime,
    /// The inode number: with the device, what names the entry while it
    /// exists. A freed number goes to the next entry made.
    pub ino: u64,
}

/// The outcome of [`Folder::open_regular`].
#[derive(Debug)]
pub enum Opened {
    Missing,
    /// A link, a folder, a fifo or a device: nothing was read.
    NotRegular,
    /// The open file and its metadata, taken from the open file.
    Regular(File, fs::Metadata),
}

/// An open folder whose entries are reached by name, never by path: every
/// call is one `*at` syscall on the folder's descriptor with a single name,
/// so a link planted in the folder is never followed and a link swapped in
/// after a check changes nothing. [`Folder::open_beneath`] opens each
/// component below a base the same way. A caller that opens a folder or a
/// file by a name that came from outside goes through here; a folder a
/// device or a config row named comes from [`super::walk`].
///
/// The descriptor never leaves the type: a `*at` call of a caller's own
/// could follow a link. What this does not defend against: a writer inside
/// the folder itself (see [`Folder::write_atomic`]).
#[derive(Debug)]
pub struct Folder {
    fd: OwnedFd,
}

impl Folder {
    /// The folder `base`, opened following links. Only for a folder this
    /// program computes and owns (the own copies, the artwork): a path a
    /// device or a config row named goes through [`super::walk`], which
    /// judges each component before it is touched.
    fn open(base: &Path) -> io::Result<Folder> {
        Ok(Folder {
            fd: at::openat(
                at::CWD,
                base,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )?,
        })
    }

    /// The folder `fd` holds (an `O_PATH` descriptor of a folder), opened
    /// again for reading: `.` relative to it, so nothing is looked up by
    /// path.
    pub(super) fn reopen(fd: BorrowedFd<'_>) -> io::Result<Folder> {
        Ok(Folder {
            fd: at::openat(fd, ".", DIR_FLAGS, Mode::empty())?,
        })
    }

    /// The path of the opened folder as the kernel has it now, links
    /// resolved (`/proc/self/fd/<fd>`). It names the folder this descriptor
    /// holds, not whatever the path used to open it points to later.
    pub fn real_path(&self) -> io::Result<PathBuf> {
        read_back(self.fd.as_fd())
    }

    /// Own folder `path` (class own of the module doc: a folder this
    /// program computes from its config and data folders), made with its
    /// parents when missing and opened following links in `path`. Never for
    /// a path inside a session place: every link on the way is followed,
    /// and the folders are made where it leads.
    pub fn own(path: &Path) -> io::Result<Folder> {
        fs::create_dir_all(path)?;
        Folder::open(path)
    }

    /// The folder `parts` below `base`: `base` opened following links, then
    /// [`Folder::open_below`]. Only for a `base` this program computes and
    /// owns (the own copies, the artwork).
    pub fn open_beneath(base: &Path, parts: &[&OsStr], create: bool) -> io::Result<Folder> {
        Folder::open(base)?.open_below(parts, create)
    }

    /// The entries of the folder in the order it lists them, `.` and `..`
    /// left out: each name with its kind, a link not followed. The listing
    /// stops at its first read error.
    pub fn entries(&self) -> io::Result<Entries<'_>> {
        Ok(Entries {
            folder: self,
            dir: at::Dir::read_from(&self.fd)?,
        })
    }

    /// The folder `parts` below this one; each part is opened with
    /// `O_NOFOLLOW`, so a link at any part fails (`ELOOP` or `ENOTDIR`).
    /// `create` makes a missing part (mode 0777 minus the umask). A part
    /// that is empty, `.`, `..` or holds `/` is `InvalidInput`. No part:
    /// this folder again.
    pub fn open_below(&self, parts: &[&OsStr], create: bool) -> io::Result<Folder> {
        let mut fd = at::openat(&self.fd, ".", DIR_FLAGS, Mode::empty())?;
        for part in parts {
            check_name(part)?;
            if create {
                match at::mkdirat(&fd, *part, Mode::from_raw_mode(0o777)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let next = at::openat(&fd, *part, DIR_FLAGS, Mode::empty())?;
            fd = next;
        }
        Ok(Folder { fd })
    }

    /// The subfolder `name`, opened without following a link.
    pub fn open_dir(&self, name: &OsStr) -> io::Result<Folder> {
        check_name(name)?;
        Ok(Folder {
            fd: at::openat(&self.fd, name, DIR_FLAGS, Mode::empty())?,
        })
    }

    /// `name` as `lstat` sees it; None when it does not exist.
    pub fn lstat(&self, name: &OsStr) -> io::Result<Option<Meta>> {
        check_name(name)?;
        match at::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => {
                let kind = match FileType::from_raw_mode(st.st_mode) {
                    FileType::RegularFile => Kind::Regular,
                    FileType::Directory => Kind::Dir,
                    FileType::Symlink => Kind::Link,
                    _ => Kind::Other,
                };
                Ok(Some(Meta {
                    kind,
                    mtime: stamp(st.st_mtime, st.st_mtime_nsec as i64),
                    changed: stamp(st.st_ctime, st.st_ctime_nsec as i64),
                    ino: st.st_ino,
                }))
            }
            Err(Errno::NOENT) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Opens regular file `name` for reading, `O_NOFOLLOW` and
    /// `O_NONBLOCK` (a fifo planted there would hold the thread), and
    /// checks the open file with `fstat`: the answer describes what was
    /// opened, not what the name pointed to a moment ago.
    pub fn open_regular(&self, name: &OsStr) -> io::Result<Opened> {
        check_name(name)?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        match at::openat(&self.fd, name, flags, Mode::empty()) {
            Ok(fd) => {
                let file = File::from(fd);
                let meta = file.metadata()?;
                Ok(if meta.is_file() {
                    Opened::Regular(file, meta)
                } else {
                    Opened::NotRegular
                })
            }
            Err(Errno::NOENT) => Ok(Opened::Missing),
            Err(Errno::LOOP | Errno::NXIO) => Ok(Opened::NotRegular),
            Err(e) => Err(e.into()),
        }
    }

    /// Regular file `name`, opened as [`Folder::open_regular`] opens it and
    /// read whole; None when it does not exist. `InvalidData` when it is no
    /// regular file or holds more than `limit` bytes: a bounded reader never
    /// takes a part of a file for all of it.
    pub fn read_regular(&self, name: &OsStr, limit: u64) -> io::Result<Option<Vec<u8>>> {
        match self.open_regular(name)? {
            Opened::Missing => Ok(None),
            Opened::NotRegular => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a regular file",
            )),
            Opened::Regular(file, _) => match super::read_capped(file, limit)? {
                Some(bytes) => Ok(Some(bytes)),
                None => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("larger than {limit} bytes"),
                )),
            },
        }
    }

    /// Creates regular file `name` for writing, `mode` minus the umask,
    /// exclusively and without following a link: any entry at `name`, a
    /// link included, is `AlreadyExists`.
    pub fn create_new(&self, name: &OsStr, mode: u32) -> io::Result<File> {
        check_name(name)?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = at::openat(&self.fd, name, flags, Mode::from_raw_mode(mode & 0o7777))?;
        Ok(File::from(fd))
    }

    /// Opens regular file `name` for appending, created with `mode` minus
    /// the umask when missing. A link at `name` is refused (`O_NOFOLLOW`),
    /// a fifo does not block the open (`O_NONBLOCK`).
    pub fn open_append(&self, name: &OsStr, mode: u32) -> io::Result<File> {
        check_name(name)?;
        let flags = OFlags::WRONLY
            | OFlags::APPEND
            | OFlags::CREATE
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC;
        let file = File::from(at::openat(
            &self.fd,
            name,
            flags,
            Mode::from_raw_mode(mode & 0o7777),
        )?);
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a regular file",
            ));
        }
        Ok(file)
    }

    /// Removes folder `name` when it is empty: `Ok(false)` when it holds
    /// entries or does not exist.
    pub fn remove_empty_dir(&self, name: &OsStr) -> io::Result<bool> {
        check_name(name)?;
        match at::unlinkat(&self.fd, name, AtFlags::REMOVEDIR) {
            Ok(()) => Ok(true),
            Err(Errno::NOTEMPTY | Errno::EXIST | Errno::NOENT) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// The names in the folder, `.` and `..` left out.
    pub fn names(&self) -> io::Result<Vec<OsString>> {
        let mut out = Vec::new();
        for entry in at::Dir::read_from(&self.fd)? {
            let entry = entry?;
            let name = entry.file_name().to_bytes();
            if name != b"." && name != b".." {
                out.push(OsString::from_vec(name.to_vec()));
            }
        }
        Ok(out)
    }

    /// Writes file `name` the way [`write_atomic`] does, through a temp file
    /// created in this folder with `O_EXCL|O_NOFOLLOW` and renamed over
    /// `name` (a link at `name` is replaced, never written through). The
    /// file gets exactly `mode`. A failure removes the temp file and
    /// `name` keeps its old content. A link that exists before the temp
    /// file is made is refused (`O_EXCL`, `O_NOFOLLOW`). A writer inside
    /// the folder that swaps the temp name before the rename is not defended
    /// against: its file then lands at `name`. `renameat` stays within this
    /// folder's descriptor, so nothing outside the folder is reached, and
    /// such a writer (a game in a session that mounts a save vault) can
    /// write `name` directly anyway.
    pub fn write_atomic(
        &self,
        name: &OsStr,
        mode: u32,
        fill: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<()> {
        check_name(name)?;
        let (tmp_name, tmp) = self.create_temp()?;
        self.finish_atomic(name, &tmp_name, tmp, mode, fill)
    }

    /// [`Folder::write_atomic`] through the temp sibling `<name>.tmp` that
    /// the file's contract names, which a cleanup after a crash knows: a
    /// stale one is removed first, a link there as a link. Writers of one
    /// file share the temp name, so they hold the file's lock.
    pub fn write_atomic_sibling(
        &self,
        name: &OsStr,
        mode: u32,
        fill: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<()> {
        check_name(name)?;
        let mut tmp_name = name.to_os_string();
        tmp_name.push(".tmp");
        failpoint::step("create")?;
        // A file or link there is a stale temp file; a folder is no temp
        // file of this writer and is refused (`EISDIR`), not removed whole.
        self.remove(&tmp_name)?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let tmp = at::openat(&self.fd, &tmp_name, flags, Mode::from_raw_mode(0o600))?;
        self.finish_atomic(name, &tmp_name, tmp, mode, fill)
    }

    /// Fills temp file `tmp` (named `tmp_name` in this folder), syncs it,
    /// renames it over `name` and syncs the folder.
    fn finish_atomic(
        &self,
        name: &OsStr,
        tmp_name: &OsStr,
        tmp: OwnedFd,
        mode: u32,
        fill: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut file = File::from(tmp);
        let written = at::fchmod(&file, Mode::from_raw_mode(mode & 0o7777))
            .map_err(io::Error::from)
            .and_then(|()| failpoint::step("write"))
            .and_then(|()| fill(&mut file))
            .and_then(|()| failpoint::step("sync file"))
            .and_then(|()| file.sync_all())
            .and_then(|()| failpoint::step("rename"))
            .and_then(|()| {
                at::renameat(&self.fd, tmp_name, &self.fd, name).map_err(io::Error::from)
            });
        drop(file);
        if let Err(e) = written {
            let _ = at::unlinkat(&self.fd, tmp_name, AtFlags::empty());
            return Err(e);
        }
        failpoint::step("sync folder")?;
        at::fsync(&self.fd)?;
        Ok(())
    }

    /// Copies regular file `from_name` of `from` to `name` here the way
    /// [`Folder::write_atomic`] writes, with the source's mode and its
    /// modification time to the nanosecond. The source is opened as
    /// [`Folder::open_regular`] opens it: a link, fifo, device or folder
    /// there is `InvalidData`, a missing one `NotFound`, and nothing is
    /// written.
    pub fn copy_in(&self, name: &OsStr, from: &Folder, from_name: &OsStr) -> io::Result<()> {
        let (mut src, meta) = match from.open_regular(from_name)? {
            Opened::Regular(file, meta) => (file, meta),
            Opened::Missing => {
                return Err(io::Error::new(io::ErrorKind::NotFound, "no such file"));
            }
            Opened::NotRegular => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "not a regular file",
                ));
            }
        };
        let mode = std::os::unix::fs::PermissionsExt::mode(&meta.permissions());
        let mtime = meta.modified()?;
        self.write_atomic(name, mode, |f| {
            io::copy(&mut src, f)?;
            f.set_modified(mtime)
        })
    }

    /// Renames `from` of this folder to `to` of `dest` (this folder or
    /// another), never over an existing entry (`RENAME_NOREPLACE`: an
    /// entry at `to` is `AlreadyExists`). A failure across file systems is
    /// `CrossesDevices`. One failpoint step.
    pub fn rename(&self, from: &OsStr, dest: &Folder, to: &OsStr) -> io::Result<()> {
        check_name(from)?;
        check_name(to)?;
        failpoint::step("rename")?;
        at::renameat_with(&self.fd, from, &dest.fd, to, at::RenameFlags::NOREPLACE)
            .map_err(io::Error::from)
    }

    /// Renames `from` over `to` in this folder, replacing a file or link
    /// there atomically as `rename(2)` does (a link at `to` is never
    /// followed). One failpoint step.
    pub fn replace(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        check_name(from)?;
        check_name(to)?;
        failpoint::step("rename")?;
        at::renameat(&self.fd, from, &self.fd, to).map_err(io::Error::from)
    }

    /// Makes folder `name` with exactly `mode`; an existing entry is
    /// `AlreadyExists`. One failpoint step.
    pub fn mkdir(&self, name: &OsStr, mode: u32) -> io::Result<()> {
        check_name(name)?;
        failpoint::step("mkdir")?;
        at::mkdirat(&self.fd, name, Mode::from_raw_mode(mode & 0o7777))?;
        let made = self.open_dir(name)?;
        at::fchmod(&made.fd, Mode::from_raw_mode(mode & 0o7777)).map_err(io::Error::from)
    }

    /// Removes the empty folder `name`. One failpoint step.
    pub fn rmdir(&self, name: &OsStr) -> io::Result<()> {
        check_name(name)?;
        failpoint::step("rmdir")?;
        at::unlinkat(&self.fd, name, AtFlags::REMOVEDIR).map_err(io::Error::from)
    }

    /// Makes link `name` pointing at `target`, which is stored as given
    /// and never looked at. One failpoint step.
    pub fn symlink(&self, target: &OsStr, name: &OsStr) -> io::Result<()> {
        check_name(name)?;
        failpoint::step("symlink")?;
        at::symlinkat(target, &self.fd, name).map_err(io::Error::from)
    }

    /// The target of link `name`, as stored.
    pub fn read_link(&self, name: &OsStr) -> io::Result<OsString> {
        check_name(name)?;
        let target = at::readlinkat(&self.fd, name, Vec::new())?;
        Ok(OsString::from_vec(target.into_bytes()))
    }

    /// Creates file `name` for writing with `mode`, exclusively and
    /// without following a link. One failpoint step.
    pub fn create_file(&self, name: &OsStr, mode: u32) -> io::Result<File> {
        check_name(name)?;
        failpoint::step("create")?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = at::openat(&self.fd, name, flags, Mode::from_raw_mode(mode & 0o7777))?;
        at::fchmod(&fd, Mode::from_raw_mode(mode & 0o7777))?;
        Ok(File::from(fd))
    }

    /// Opens lock file `name` for `flock`, without following a link and
    /// read only; `create` makes a missing one (mode 0644, never
    /// truncated). None when it is missing and not made. An entry that is
    /// no regular file is `InvalidData`: a lock on a fifo or a folder
    /// guards nothing.
    pub fn open_lock(&self, name: &OsStr, create: bool) -> io::Result<Option<File>> {
        check_name(name)?;
        let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        if create {
            flags |= OFlags::CREATE;
        }
        match at::openat(&self.fd, name, flags, Mode::from_raw_mode(0o644)) {
            Ok(fd) => {
                let file = File::from(fd);
                if file.metadata()?.is_file() {
                    Ok(Some(file))
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "not a regular file",
                    ))
                }
            }
            Err(Errno::NOENT) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The device of the folder (`fstat`): a rename to a folder of another
    /// device fails.
    pub fn device(&self) -> io::Result<u64> {
        let stat = at::fstat(&self.fd)?;
        if super::failpoint::devices_split() {
            return Ok(stat.st_ino);
        }
        Ok(stat.st_dev)
    }

    /// [`Meta::changed`] of the folder itself.
    pub fn changed(&self) -> io::Result<SystemTime> {
        let stat = at::fstat(&self.fd)?;
        Ok(stamp(stat.st_ctime, stat.st_ctime_nsec as i64))
    }

    /// The permission bits of the folder.
    pub fn mode(&self) -> io::Result<u32> {
        Ok(at::fstat(&self.fd)?.st_mode & 0o7777)
    }

    /// Sets the permission bits of the folder.
    pub fn set_mode(&self, mode: u32) -> io::Result<()> {
        at::fchmod(&self.fd, Mode::from_raw_mode(mode & 0o7777)).map_err(io::Error::from)
    }

    /// Flushes the folder's entries to disk: a rename into it survives a
    /// crash.
    pub fn sync(&self) -> io::Result<()> {
        at::fsync(&self.fd).map_err(io::Error::from)
    }

    /// Flushes the whole file system that holds the folder (`syncfs`):
    /// every file written there, by this program or by one it ran, is on
    /// disk once this returns.
    pub fn sync_fs(&self) -> io::Result<()> {
        at::syncfs(&self.fd).map_err(io::Error::from)
    }

    /// `flock` of the folder itself: exclusive, not waiting. False when
    /// another open file description holds it. The lock ends with
    /// [`Folder::unlock`] or when the folder is dropped.
    pub fn try_lock(&self) -> io::Result<bool> {
        match at::flock(&self.fd, at::FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(true),
            Err(Errno::WOULDBLOCK) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Releases [`Folder::try_lock`].
    pub fn unlock(&self) -> io::Result<()> {
        at::flock(&self.fd, at::FlockOperation::Unlock).map_err(io::Error::from)
    }

    /// A new temp file `.<random>.tmp` in the folder, mode 0600, created
    /// exclusively and without following a link.
    fn create_temp(&self) -> io::Result<(OsString, OwnedFd)> {
        failpoint::step("create")?;
        let keys = RandomState::new();
        for attempt in 0u32.. {
            let random = keys.hash_one((std::process::id(), attempt, SystemTime::now()));
            let name = OsString::from(format!(".{random:016x}.tmp"));
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match at::openat(
                &self.fd,
                name.as_os_str(),
                flags,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(fd) => return Ok((name, fd)),
                Err(Errno::EXIST) if attempt < 16 => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(io::Error::other("no free temp name"))
    }
}

/// The path the kernel has for what `fd` holds (`/proc/self/fd/<fd>`).
pub(super) fn read_back(fd: BorrowedFd<'_>) -> io::Result<PathBuf> {
    fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd()))
}

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// A file time of `stat`; one before the epoch is the epoch.
fn stamp(secs: i64, nanos: i64) -> SystemTime {
    let (secs, nanos) = (secs.try_into(), nanos.try_into());
    SystemTime::UNIX_EPOCH + Duration::new(secs.unwrap_or(0), nanos.unwrap_or(0))
}

/// A single path component: not empty, not `.` or `..`, no `/`.
fn check_name(name: &OsStr) -> io::Result<()> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a single file name",
        ));
    }
    Ok(())
}

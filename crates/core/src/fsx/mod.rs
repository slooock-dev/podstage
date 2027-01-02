//! State files: atomic writes and copies, strict JSON reads; whether a
//! folder is or holds a mount point ([`mount_point`], [`mounts_below`]);
//! link-free folder access ([`Folder`], [`beneath`]); a path a device or a
//! config row named, resolved one judged component at a time ([`walk`]).
//!
//! A reader, or the next run after a kill or a power loss, sees the old or
//! the new file, never a torn one. Every state file of the core is written
//! through here; a plain write leaves an empty or half file after a crash,
//! read later as "no record", silently.
//!
//! # Host path access: three trust classes
//!
//! Every access of the core to a host path belongs to one class, and each
//! class has one door. A plain path access follows every link on its way:
//! used on a place a session or a device can write, a planted link makes
//! the host read, write or remove a file outside, silently.
//!
//! - **own**: this program's data and config, and host files only host
//!   programs write (the desktop Steam's `config/`, a launcher's
//!   database). No session mounts them writable and no device names them.
//!   Plain access, `std::fs` or the path helpers here ([`write_atomic`],
//!   [`copy_file_atomic`], [`read_json_strict`]).
//! - **session place**: a folder a session can write: a sandbox HOME, an
//!   overlay upper, `DATA_DIR/games/<id>` of a shared prefix, a game
//!   folder or extra mount bound writable, a host library's `steamapps`
//!   or the tools folder under `library_rw`. Reached from a root the host
//!   chose, one component at a time without following a link, the type
//!   checked on the open file (`fstat`), a fifo or device refused:
//!   [`beneath`] for a relative path below the root, [`Folder`] for an
//!   open folder ([`Folder::open_beneath`], [`Folder::open_regular`],
//!   [`Folder::write_atomic`], [`Folder::remove_all`]).
//! - **device path**: a path a paired device named. It must lie inside
//!   the device's browse roots, resolved by [`walk`] with the browse
//!   judge of `ops::fs`, which refuses a link or a component outside them
//!   before it is touched. A path a config row names is walked the same
//!   way with `games::own::Fence` (sandbox HOMEs and this program's
//!   folders refused). A host write on such a path (a save pair's host
//!   folder, bound or made; an own file) is walked with no link followed
//!   below a folder a session writes and refused below a root no walk can
//!   judge (`games::places`, the list the start's link check uses); a
//!   missing rest is made from `/` with no link followed.
//!
//! `cargo xtask fs-guard` refuses plain path access in the core modules
//! that reach session places (`sandbox`, `steam`, `session`, `games`,
//! `saves`, `prefix`, `runner`, `sources`); an own access there is listed
//! with its reason in `crates/core/FS_GUARD.toml`.

use std::collections::hash_map::RandomState;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, Permissions};
use std::hash::BuildHasher;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use podstage_proto::Code;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// Writes `bytes` to `path`: a new temp file beside it, fsync, rename over
/// `path`, fsync of the folder (the rename itself survives a crash). The
/// folder is created when missing. The new file gets mode 0666 minus the
/// umask; the mode of a file it replaces is not kept. A failure before the
/// rename removes the temp file and `path` keeps its old content. A
/// failure at the folder sync returns an error with the new content
/// already in place: only its survival of a power loss is unsure.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    replace(path, Access::Default, |tmp| {
        failpoint::step("write")?;
        tmp.write_all(bytes)
    })
}

/// [`write_atomic`] for secrets (token hashes, keys): the temp file has
/// mode 0600 from its creation on, whatever the umask, so no other user
/// can open it at any moment; a missing folder is created with mode 0700.
/// A replaced file of a wider mode ends up 0600. An existing folder keeps
/// its mode.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    replace(path, Access::Private, |tmp| {
        failpoint::step("write")?;
        tmp.write_all(bytes)
    })
}

/// [`write_atomic`] unless `path` holds `bytes` already; true when it
/// wrote. An unchanged file keeps its inode and its times, so a program
/// that reads it at that moment (podman at a container start) never meets
/// a write. A file that cannot be read for another reason than its
/// absence is an error, not "changed".
pub fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool> {
    match fs::read(path) {
        Ok(old) if old == bytes => return Ok(false),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io("read", path, &e)),
    }
    write_atomic(path, bytes).map(|()| true)
}

/// Who may read a file [`replace`] creates.
#[derive(Clone, Copy)]
enum Access {
    /// 0666 and 0777 minus the umask.
    Default,
    /// 0600 exactly, folders 0700 minus the umask.
    Private,
}

/// Copies `src` to `dst` the way [`write_atomic`] writes, with the mode
/// and the modification time of `src`, to the nanosecond: the save engine
/// compares times exactly, a rounded time reads as a changed file.
pub fn copy_file_atomic(src: &Path, dst: &Path) -> Result<()> {
    let mut from = File::open(src).map_err(|e| Error::io("open", src, &e))?;
    let meta = from.metadata().map_err(|e| Error::io("read", src, &e))?;
    let mtime = meta.modified().map_err(|e| Error::io("read", src, &e))?;
    replace(dst, Access::Default, |tmp| {
        failpoint::step("copy")?;
        io::copy(&mut from, tmp)?;
        failpoint::step("set times")?;
        tmp.set_permissions(meta.permissions())?;
        tmp.set_modified(mtime)
    })
}

/// The JSON in `path` as `T`; None when the file does not exist. Every
/// other failure is an error, never "absent": an unreadable file is
/// `Code::Internal`, content that is no `T` is `Code::StoreInvalid`. A
/// bool where `T` has an int is no `T` (a hand-edited `"false"` or `true`
/// is refused, not read as some number).
pub fn read_json_strict<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io("read", path, &e)),
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| {
        Error::new(
            Code::StoreInvalid,
            format!("{} is invalid: {e}", path.display()),
        )
        .with("path", path.to_string_lossy().into_owned())
    })
}

/// Creates a temp sibling of `path`, lets `fill` write it, syncs it, renames
/// it over `path` and syncs the folder. Steps: create, `fill`'s own, sync
/// the file, rename, sync the folder.
fn replace(
    path: &Path,
    access: Access,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<()> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut folders = DirBuilder::new();
    folders.recursive(true);
    if let Access::Private = access {
        folders.mode(0o700);
    }
    folders
        .create(dir)
        .map_err(|e| Error::io("create", dir, &e))?;
    let (tmp_path, mut tmp) =
        create_temp(path, access).map_err(|e| Error::io("write", path, &e))?;
    let written = fill(&mut tmp)
        .and_then(|()| failpoint::step("sync file"))
        .and_then(|()| tmp.sync_all())
        .and_then(|()| failpoint::step("rename"))
        .and_then(|()| fs::rename(&tmp_path, path));
    drop(tmp);
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp_path);
        return Err(Error::io("write", path, &e));
    }
    sync_folder(dir).map_err(|e| Error::io("sync the folder of", path, &e))
}

/// Brings the names in `dir` to the disk: after a rename in it, a power cut
/// leaves the new one.
pub fn sync_folder(dir: &Path) -> io::Result<()> {
    failpoint::step("sync folder")?;
    File::open(dir)?.sync_all()
}

/// A new file `.<name>.<random>.tmp` beside `path`, created exclusively:
/// two writers of one file never share a temp file.
fn create_temp(path: &Path, access: Access) -> io::Result<(PathBuf, File)> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    failpoint::step("create")?;
    let keys = RandomState::new();
    let mut attempt = 0u32;
    loop {
        let random = keys.hash_one((std::process::id(), attempt, SystemTime::now()));
        let mut tmp_name = OsString::from(".");
        tmp_name.push(name);
        tmp_name.push(format!(".{random:016x}.tmp"));
        let tmp = path.with_file_name(tmp_name);
        let mut options = File::options();
        options.write(true).create_new(true);
        if let Access::Private = access {
            // Never wider than 0600 from creation on; the chmod makes it
            // exactly 0600 under a umask that takes owner bits too.
            options.mode(0o600);
        }
        match options.open(&tmp) {
            Ok(f) => {
                if let Access::Private = access
                    && let Err(e) = f.set_permissions(Permissions::from_mode(0o600))
                {
                    drop(f);
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
                return Ok((tmp, f));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 16 => attempt += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Test hook: fails the n-th write step of this thread, sets the device or
/// the mount table [`mount_point`] reads, or runs a hook at a named point
/// between a check and the use of what it checked ([`failpoint::set_hook`],
/// [`failpoint::reached`]). With the feature `failpoints` off,
/// [`failpoint::step`], [`failpoint::reached`] and both lookups are empty
/// inline functions.
#[cfg_attr(feature = "failpoints", path = "failpoint/on.rs")]
#[cfg_attr(not(feature = "failpoints"), path = "failpoint/off.rs")]
pub mod failpoint;

/// Whether `a` and `b` hold the same bytes from where each is read on,
/// compared in 64 KiB chunks: an AppImage is too large to hold twice. A
/// read error of either is the answer; the caller names the file. The
/// readers are left at an unknown point. The one byte comparison of two
/// files.
pub fn same_bytes(a: &mut impl io::Read, b: &mut impl io::Read) -> io::Result<bool> {
    let (mut x, mut y) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = read_full(a, &mut x)?;
        let m = read_full(b, &mut y)?;
        if n != m || x[..n] != y[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

/// What `f` reads to its end, at most `max` bytes; None when more came.
/// One byte past `max` is read: a file that grew after its size was looked
/// at is refused, never taken in part for all of it, which is silent.
pub fn read_capped(f: impl io::Read, max: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    f.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok((u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= max).then_some(bytes))
}

/// Reads until `buf` is full or `f` ends; the count read. A short read
/// that is not the end is read on, so two readers compare chunk by chunk.
pub fn read_full(f: &mut impl io::Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match f.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// The SHA-256 of what `f` reads from where it is to its end, in 64 KiB
/// chunks; a read a signal interrupted is read again. The one streamed
/// file hash.
pub fn sha256(f: &mut impl io::Read) -> io::Result<[u8; 32]> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        match f.read(&mut buf) {
            Ok(0) => return Ok(h.finalize().into()),
            Ok(n) => h.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// `bytes` as lowercase hex digits, two per byte.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0xf)]));
    }
    out
}

/// The `N` bytes [`hex`] wrote as `text`: exactly `2 * N` lowercase hex
/// digits, else `None`. Uppercase stays refused: a secret compared in
/// constant time after this has one spelling only.
pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let (pairs, []) = text.as_bytes().as_chunks::<2>() else {
        return None;
    };
    if pairs.len() != N {
        return None;
    }
    let mut out = [0u8; N];
    for (byte, [high, low]) in out.iter_mut().zip(pairs) {
        *byte = (digit(*high)? << 4) | digit(*low)?;
    }
    Some(out)
}

/// `path` with `.` dropped and `..` folded against the part before it, by
/// text: no link is looked at. `/..` is `/`; a relative path keeps a
/// leading `..`. The one fold of a path a caller or a config row wrote:
/// the config's own spelling and [`walk`]'s first step use it, so both
/// read one path the same way.
pub fn fold(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir if out.file_name().is_some() => {
                out.pop();
            }
            Component::ParentDir if out.has_root() => {}
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The path names nothing: a missing entry, or a parent that is no folder.
pub fn absent(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// The symbolic name of the errno of `e` (`EACCES`) for a log line, so a
/// person at the host tells a planted file from a disk error; `errno <n>`
/// for one not named here, `no errno` for an error without one.
pub fn errno_name(e: &io::Error) -> String {
    use rustix::io::Errno;
    let Some(raw) = e.raw_os_error() else {
        return "no errno".to_owned();
    };
    let names = [
        (Errno::PERM, "EPERM"),
        (Errno::NOENT, "ENOENT"),
        (Errno::IO, "EIO"),
        (Errno::NXIO, "ENXIO"),
        (Errno::BADF, "EBADF"),
        (Errno::AGAIN, "EAGAIN"),
        (Errno::NOMEM, "ENOMEM"),
        (Errno::ACCESS, "EACCES"),
        (Errno::BUSY, "EBUSY"),
        (Errno::EXIST, "EEXIST"),
        (Errno::XDEV, "EXDEV"),
        (Errno::NODEV, "ENODEV"),
        (Errno::NOTDIR, "ENOTDIR"),
        (Errno::ISDIR, "EISDIR"),
        (Errno::INVAL, "EINVAL"),
        (Errno::NFILE, "ENFILE"),
        (Errno::MFILE, "EMFILE"),
        (Errno::FBIG, "EFBIG"),
        (Errno::NOSPC, "ENOSPC"),
        (Errno::ROFS, "EROFS"),
        (Errno::MLINK, "EMLINK"),
        (Errno::NAMETOOLONG, "ENAMETOOLONG"),
        (Errno::NOTEMPTY, "ENOTEMPTY"),
        (Errno::LOOP, "ELOOP"),
        (Errno::DQUOT, "EDQUOT"),
        (Errno::STALE, "ESTALE"),
        (Errno::OVERFLOW, "EOVERFLOW"),
    ];
    names
        .iter()
        .find(|(errno, _)| errno.raw_os_error() == raw)
        .map_or_else(|| format!("errno {raw}"), |(_, name)| (*name).to_owned())
}

/// `path` with its symbolic links resolved as far as it exists, `.` and
/// `..` folded. The walk goes component by component over the resolved
/// head: a name that exists is resolved (a link followed), a name that does
/// not is appended as written, and a `..` removes the last component of
/// what is resolved so far, so a missing part followed by `..` cannot leave
/// a `..` in the result. A path of a folder that is not there yet compares
/// against resolved folders. A relative path is folded the same way from
/// nothing.
///
/// For a path this program computes (its own folders, the HOMEs it
/// fences). It looks at every component before anything judges it and
/// keeps a link that leads nowhere in its written spelling: on a path a
/// device or a config row named it tells what exists inside a fenced
/// folder. Such a path goes through [`walk`].
pub fn canonicalize_lax(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                if out.file_name().is_some() {
                    out.pop();
                }
            }
            Component::CurDir => {}
            Component::Normal(name) => {
                let next = out.join(name);
                out = match fs::symlink_metadata(&next) {
                    Ok(_) => fs::canonicalize(&next).unwrap_or(next),
                    Err(_) => next,
                };
            }
            other => out.push(other),
        }
    }
    out
}

pub mod beneath;
mod folder;
mod mount;
mod walk;
pub use folder::{Entries, Folder, Kind, Meta, Opened};
pub use mount::{free, mount_point, mounts_below};
pub use walk::{LINKS_MAX, Place, Reached, Stop, Walked, walk, walk_within};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use super::canonicalize_lax;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new().prefix("fsx-").tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        (dir, real)
    }

    #[test]
    fn test_canonicalize_lax_folds_dots_after_a_missing_part() {
        let (_dir, root) = root();
        fs::create_dir_all(root.join("a/b")).unwrap();
        symlink(root.join("a"), root.join("link")).unwrap();
        // A missing part then `..` leaves no `..` and lands in the head.
        assert_eq!(
            canonicalize_lax(&root.join("a/missing/../b")),
            root.join("a/b")
        );
        assert_eq!(
            canonicalize_lax(&root.join("a/m1/m2/../../b")),
            root.join("a/b")
        );
        // `..` after a link resolves against the link's target.
        assert_eq!(canonicalize_lax(&root.join("link/b/..")), root.join("a"));
        assert_eq!(
            canonicalize_lax(&root.join("link/missing/..")),
            root.join("a")
        );
        // A missing tail is kept; `..` above the root stays at the root.
        assert_eq!(
            canonicalize_lax(&root.join("a/new/dir")),
            root.join("a/new/dir")
        );
        assert_eq!(canonicalize_lax(Path::new("/../..")), Path::new("/"));
        assert_eq!(canonicalize_lax(&root.join("a/./b")), root.join("a/b"));
    }
}

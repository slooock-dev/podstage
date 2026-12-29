//! The files of a save folder: a walk that follows no link, the manifest
//! of its regular files, content equality, and the copy of a whole folder
//! into a snapshot.
//!
//! A folder below a side that cannot be read fails the walk: read as
//! empty, its files would look deleted and the next mirror would delete
//! them on the other side.
//!
//! A name that is anything but a regular file or a folder ([`outside`]) is
//! outside the sync, with everything at or below it ([`under_any`]): the
//! walk records it and does not look behind it.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{File, FileTimes};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use podstage_proto::session_files::ManifestEntry;
use sha2::{Digest, Sha256};

use crate::fsx::{Folder, Kind, Opened, failpoint};

/// Relative path (with `/`) to size, mtime in nanoseconds and SHA-256.
pub type Manifest = BTreeMap<String, ManifestEntry>;

/// Suffix of a file the mirror is writing; a scan ignores such files.
pub const TMP_SUFFIX: &str = ".podstage-tmp";

/// One regular file a walk found.
#[derive(Debug, Clone)]
pub struct Found {
    /// The path below the root, `/`-joined.
    pub rel: String,
    /// The same path as components.
    pub parts: Vec<OsString>,
}

/// What a walk saw.
#[derive(Debug, Default)]
pub struct Walked {
    /// Regular files, by relative path.
    pub files: Vec<Found>,
    /// Names that are links (to anything) or special files: not followed,
    /// not synced, outside the sync on both sides.
    pub outside: Vec<String>,
    /// Entries whose name is not UTF-8: a manifest cannot name them, so
    /// they are neither synced nor deleted (shown lossily).
    pub odd: Vec<String>,
    /// Whether any regular file exists that is not a temp file, odd names
    /// included: a side without one is not snapshotted.
    pub any_regular: bool,
}

/// Whether an entry of `kind`, as `lstat` sees it, is outside the sync:
/// anything but a regular file or a folder (a link of any kind, a fifo, a
/// socket, a device). The one test the walk, the comparison, the copy and
/// the delete share: an entry one of them took for a file or a missing
/// name would be copied over or deleted on the other side.
pub fn outside(kind: Kind) -> bool {
    !matches!(kind, Kind::Regular | Kind::Dir)
}

/// Walks `root`, which the caller opened. Entries in name order.
pub fn walk(root: &Folder) -> io::Result<Walked> {
    let (out, done) = walk_as_far(root);
    done.map(|()| out)
}

/// [`walk`] as far as `root` can be read: what it saw up to the first
/// failure, and that failure. A side that fails still names the entries
/// outside the sync it met before: their history is dropped without
/// waiting for the side to be readable again.
pub fn walk_as_far(root: &Folder) -> (Walked, io::Result<()>) {
    let mut out = Walked::default();
    let done = walk_into(root, &mut Vec::new(), &mut out);
    (out, done)
}

fn walk_into(dir: &Folder, parts: &mut Vec<OsString>, out: &mut Walked) -> io::Result<()> {
    let mut names = dir.names()?;
    names.sort();
    for name in names {
        let Some(meta) = dir.lstat(&name)? else {
            continue; // gone since the listing
        };
        parts.push(name.clone());
        let rel = || join(parts);
        // The outside test comes before the temp-name skip: a link named
        // like a temp file is outside like any link.
        match (meta.kind, name.to_str()) {
            (kind, None) => {
                out.any_regular |= kind == Kind::Regular;
                out.odd.push(rel());
            }
            (kind, Some(_)) if outside(kind) => out.outside.push(rel()),
            (Kind::Dir, Some(_)) => {
                let sub = dir.open_dir(&name)?;
                walk_into(&sub, parts, out)?;
            }
            (_, Some(n)) if n.ends_with(TMP_SUFFIX) => {}
            (_, Some(_)) => {
                out.any_regular = true;
                out.files.push(Found {
                    rel: rel(),
                    parts: parts.clone(),
                });
            }
        }
        parts.pop();
    }
    Ok(())
}

fn join(parts: &[OsString]) -> String {
    parts
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether `rel` is one of `names` or lies below one: the only "at or
/// below" of the save engine.
pub fn under_any(rel: &str, names: &[String]) -> bool {
    names.iter().any(|n| {
        rel.strip_prefix(n.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// The side folder `path`, opened following links in the path as given.
/// None when nothing is there or it is no folder: an unavailable side. An
/// error when it is there and cannot be opened (no permission, a link to
/// nothing): read as missing, pre would make it or fail to, and abort the
/// pairs after it.
pub fn open_side(path: &Path) -> io::Result<Option<Folder>> {
    let absent = |e: &io::Error| {
        matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        )
    };
    match std::fs::metadata(path) {
        Ok(meta) if !meta.is_dir() => return Ok(None),
        Ok(_) => {}
        Err(e) if absent(&e) => {
            return match std::fs::symlink_metadata(path) {
                Ok(meta) if meta.is_symlink() => Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "a symlink to nothing",
                )),
                Ok(_) => Ok(None),
                Err(e) if absent(&e) => Ok(None),
                Err(e) => Err(e),
            };
        }
        Err(e) => return Err(e),
    }
    Folder::open_beneath(path, &[], false).map(Some)
}

/// The manifest of `root`'s regular files. The hash of a file is reused
/// from `agreed` while its size and mtime match (R-SAV-06), else read. A
/// file that vanished while scanned is left out; every other failure is an
/// error, never a missing file.
pub fn scan(root: &Folder, found: &[Found], agreed: Option<&Manifest>) -> io::Result<Manifest> {
    let mut out = Manifest::new();
    for f in found {
        let Some((dir, name)) = parent_of(root, &f.parts)? else {
            continue;
        };
        let (mut file, meta) = match dir.open_regular(name)? {
            Opened::Regular(file, meta) => (file, meta),
            Opened::Missing | Opened::NotRegular => continue,
        };
        let (size, mtime) = (meta.len(), mtime_ns(&meta));
        let reused = agreed
            .and_then(|m| m.get(&f.rel))
            .filter(|(s, t, h)| !h.is_empty() && *s == size && *t == mtime)
            .map(|(_, _, h)| h.clone());
        let digest = match reused {
            Some(h) => h,
            None => sha256(&mut file)?,
        };
        out.insert(f.rel.clone(), (size, mtime, digest));
    }
    Ok(out)
}

/// The folder holding `parts`' last component, opened below `root` with
/// no link followed, and that component; None when a folder on the way is
/// gone.
pub(crate) fn parent_of<'a>(
    root: &Folder,
    parts: &'a [OsString],
) -> io::Result<Option<(Folder, &'a OsStr)>> {
    let Some((name, dirs)) = parts.split_last() else {
        return Ok(None);
    };
    let dirs: Vec<&OsStr> = dirs.iter().map(OsString::as_os_str).collect();
    match root.open_below(&dirs, false) {
        Ok(dir) => Ok(Some((dir, name.as_os_str()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec())
}

fn sha256(file: &mut File) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Content equality (R-SAV-06): the same paths, sizes and hashes; mtime
/// only where an entry has no hash. None reads as empty.
pub fn same(a: Option<&Manifest>, b: Option<&Manifest>) -> bool {
    let empty = Manifest::new();
    let (a, b) = (a.unwrap_or(&empty), b.unwrap_or(&empty));
    a.len() == b.len()
        && a.iter()
            .all(|(rel, ea)| b.get(rel).is_some_and(|eb| same_entry(ea, eb)))
}

/// Content equality of one file: the same size and hash; the same mtime
/// where one of them has no hash.
pub fn same_entry(a: &ManifestEntry, b: &ManifestEntry) -> bool {
    let ((sa, ma, ha), (sb, mb, hb)) = (a, b);
    sa == sb
        && if !ha.is_empty() && !hb.is_empty() {
            ha == hb
        } else {
            ma == mb
        }
}

/// The newest mtime of `m` in seconds; None without files.
pub fn newest_mtime(m: Option<&Manifest>) -> Option<f64> {
    m?.values()
        .map(|(_, t, _)| *t)
        .max()
        .map(|t| t as f64 / 1e9)
}

/// Copies everything below `src` into `dst` (a snapshot): folders, regular
/// files with their mode and times, links as links (never followed).
/// Special files are left out. Each new entry is one write step; a copy is
/// synced before the next one starts, each folder once it is filled.
pub fn copy_tree(src: &Folder, dst: &Folder) -> io::Result<()> {
    let mut names = src.names()?;
    names.sort();
    for name in names {
        let Some(meta) = src.lstat(&name)? else {
            continue;
        };
        match meta.kind {
            Kind::Dir => {
                failpoint::step("snapshot")?;
                let to = dst.open_below(&[name.as_os_str()], true)?;
                copy_tree(&src.open_dir(&name)?, &to)?;
            }
            Kind::Link => {
                failpoint::step("snapshot")?;
                dst.symlink(&src.read_link(&name)?, &name)?;
            }
            Kind::Regular => {
                if let Opened::Regular(mut from, meta) = src.open_regular(&name)? {
                    failpoint::step("snapshot")?;
                    copy_file(&mut from, &meta, dst, &name)?;
                }
            }
            Kind::Other => {}
        }
    }
    dst.sync()
}

/// Copies open file `from` to new file `name` in `dst`: the content, the
/// permission bits, access and modification time to the nanosecond (the
/// engine compares mtimes exactly), then fsync.
pub(crate) fn copy_file(
    from: &mut File,
    meta: &std::fs::Metadata,
    dst: &Folder,
    name: &OsStr,
) -> io::Result<()> {
    let mut to = dst.create_new(name, 0o600)?;
    io::copy(from, &mut to)?;
    to.set_permissions(std::fs::Permissions::from_mode(
        meta.permissions().mode() & 0o777,
    ))?;
    let mut times = FileTimes::new().set_modified(meta.modified()?);
    if let Ok(accessed) = meta.accessed() {
        times = times.set_accessed(accessed);
    }
    to.set_times(times)?;
    to.sync_all()
}

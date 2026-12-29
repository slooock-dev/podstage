//! Copying, comparing and measuring a prefix folder, entry by entry
//! through [`Folder`]: a link is copied as a link and never followed,
//! modes and file times are kept, and anything that is no file, folder or
//! link fails the copy (a prefix holds none; copied wrongly it would be
//! lost silently).
//!
//! The copy runs in this process: a kill ends it, and the next run of the
//! same change removes its partial folder and copies again. Hard links
//! are copied as separate files.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::fsx::{self, Folder, Kind, Opened};

/// A folder of a copy while it is filled: the owner may write into it
/// whatever mode its source has.
const FILLING: u32 = 0o700;

/// Copies the folder `src` to the new folder `name` in `parent` and gives
/// back the copy, its file data and folders on disk (`syncfs` of the
/// copy's file system, then its own folder): a journal that names it
/// after a power loss names whole files. `then` writes into the copy
/// before it gets its mode. Each folder is made `FILLING` and takes its
/// source's mode after its entries: made with that mode first, a folder
/// without owner write (0555, as wine leaves some) refuses its own
/// entries, and the whole switch fails on one folder. A copy left by a
/// failure goes through [`remove_copy`].
pub(crate) fn copy_new(
    src: &Folder,
    parent: &Folder,
    name: &OsStr,
    then: impl FnOnce(&Folder) -> io::Result<()>,
) -> io::Result<Folder> {
    parent.mkdir(name, FILLING)?;
    let into = parent.open_dir(name)?;
    copy_entries(src, &into)?;
    then(&into)?;
    into.set_mode(src.mode()?)?;
    // A failpoint step, so the walks fail the sync too: an unsynced copy
    // whose source goes next is lost on a crash, silently.
    crate::fsx::failpoint::step("copy sync")?;
    into.sync_fs()?;
    into.sync()?;
    Ok(into)
}

fn copy_entries(src: &Folder, dst: &Folder) -> io::Result<()> {
    for entry in src.entries()? {
        let (name, kind) = entry?;
        match kind {
            Kind::Dir => {
                let s = src.open_dir(&name)?;
                dst.mkdir(&name, FILLING)?;
                let d = dst.open_dir(&name)?;
                copy_entries(&s, &d)?;
                d.set_mode(s.mode()?)?;
                d.sync()?;
            }
            Kind::Regular => match src.open_regular(&name)? {
                Opened::Regular(mut file, meta) => {
                    let mut out = dst.create_file(&name, meta.permissions().mode())?;
                    io::copy(&mut file, &mut out)?;
                    out.set_modified(meta.modified()?)?;
                }
                Opened::Missing | Opened::NotRegular => {
                    return Err(io::Error::other(format!(
                        "{} changed while it was copied",
                        name.to_string_lossy()
                    )));
                }
            },
            Kind::Link => {
                let target = src.read_link(&name)?;
                dst.symlink(&target, &name)?;
            }
            Kind::Other => {
                return Err(io::Error::other(format!(
                    "{} is no file, folder or link",
                    name.to_string_lossy()
                )));
            }
        }
    }
    Ok(())
}

/// Removes `name` in `parent`, a prefix this program made or copied (a
/// partial or temp folder, a backup, the shared prefix): each folder is
/// given owner write first ([`Folder::remove_all_writable`]), a 0555
/// folder (as wine leaves some) refuses its entries' removal otherwise
/// and every retry stops at it. Links are never followed; a mount point
/// below stops the removal before anything on it changes, its modes
/// included. A missing `name` is no error.
pub(crate) fn remove_copy(parent: &Folder, name: &OsStr) -> io::Result<()> {
    parent.remove_all_writable(name)
}

fn listing(folder: &Folder) -> io::Result<BTreeMap<OsString, Kind>> {
    let mut out = BTreeMap::new();
    for entry in folder.entries()? {
        let (name, kind) = entry?;
        out.insert(name, kind);
    }
    Ok(out)
}

/// The first relative path where `b` is not `a` (entries, kinds, link
/// targets, bytes); None when they are equal.
pub(crate) fn differs(a: &Folder, b: &Folder) -> io::Result<Option<PathBuf>> {
    differs_at(a, b, Path::new(""))
}

fn differs_at(a: &Folder, b: &Folder, at: &Path) -> io::Result<Option<PathBuf>> {
    let (la, lb) = (listing(a)?, listing(b)?);
    let names: std::collections::BTreeSet<&OsString> = la.keys().chain(lb.keys()).collect();
    for name in names {
        let rel = at.join(name);
        let (Some(ka), Some(kb)) = (la.get(name), lb.get(name)) else {
            return Ok(Some(rel));
        };
        if ka != kb {
            return Ok(Some(rel));
        }
        let same = match ka {
            Kind::Dir => {
                if let Some(d) = differs_at(&a.open_dir(name)?, &b.open_dir(name)?, &rel)? {
                    return Ok(Some(d));
                }
                true
            }
            Kind::Link => a.read_link(name)? == b.read_link(name)?,
            Kind::Regular => same_bytes(a, b, name)?,
            Kind::Other => false,
        };
        if !same {
            return Ok(Some(rel));
        }
    }
    Ok(None)
}

/// Whether entry `name` is a regular file of the same length and bytes in
/// `a` and `b` ([`fsx::same_bytes`]).
fn same_bytes(a: &Folder, b: &Folder, name: &OsStr) -> io::Result<bool> {
    let (Opened::Regular(mut fa, ma), Opened::Regular(mut fb, mb)) =
        (a.open_regular(name)?, b.open_regular(name)?)
    else {
        return Ok(false);
    };
    if ma.len() != mb.len() {
        return Ok(false);
    }
    fsx::same_bytes(&mut fa, &mut fb)
}

/// Bytes of the regular files below entry `name` of `parent`, links not
/// followed; 0 for a missing entry or one that cannot be read.
pub(crate) fn size(parent: &Folder, name: &OsStr) -> u64 {
    match parent.lstat(name) {
        Ok(Some(meta)) if meta.kind == Kind::Dir => {
            parent.open_dir(name).map_or(0, |d| tree_size(&d))
        }
        Ok(Some(meta)) if meta.kind == Kind::Regular => match parent.open_regular(name) {
            Ok(Opened::Regular(_, m)) => m.len(),
            _ => 0,
        },
        _ => 0,
    }
}

fn tree_size(folder: &Folder) -> u64 {
    let Ok(entries) = folder.entries() else {
        return 0;
    };
    let mut total = 0;
    for (name, kind) in entries.flatten() {
        total += match kind {
            Kind::Dir => folder.open_dir(&name).map_or(0, |d| tree_size(&d)),
            Kind::Regular => size(folder, &name),
            Kind::Link | Kind::Other => 0,
        };
    }
    total
}

/// The folder holds a Wine prefix: `pfx/` (Proton's layout) or `drive_c/`
/// (umu's). Links are not followed: umu's `pfx` is a link to the folder
/// itself, which holds `drive_c`.
pub(crate) fn has_prefix(folder: &Folder) -> io::Result<bool> {
    for name in ["pfx", "drive_c"] {
        if folder
            .lstat(OsStr::new(name))?
            .is_some_and(|m| m.kind == Kind::Dir)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the prefix data folder `data` holds Proton's `pfx/`: a folder,
/// or a link that names `data` itself ([`pfx_of`]) by `data`, its real
/// path or `session`, the folder's spelling in a session
/// (`games::places::session_path`), where umu-run resolves it. An error
/// says it cannot be told, which is not "no prefix".
pub(crate) fn has_pfx(data: &Path, session: &Path) -> io::Result<bool> {
    let folder = match Folder::open_beneath(data, &[], false) {
        Ok(folder) => folder,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    Ok(matches!(
        pfx_of(&folder, &|t| t == data || t == session)?,
        Pfx::Folder | Pfx::Home
    ))
}

/// What the `pfx` of a prefix data folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pfx {
    /// A folder: Proton's prefix below the data folder.
    Folder,
    /// A link that names the data folder itself: the prefix is the data
    /// folder.
    Home,
    Missing,
    /// Another link, or no folder: it may point anywhere.
    Other,
}

/// The `pfx` of data folder `folder`. umu-run links it to the folder by
/// the folder's resolved path (inside a session its session path, which
/// dangles on the host), and [`point_pfx_home`] points it at `.`: a link
/// whose text is `.`, the folder's real path or one `own` takes (the path
/// the caller opened it by, its session path) is [`Pfx::Home`]. The link
/// is compared as text and never followed. The one rule of every reader
/// of a prefix's `pfx`: refused, umu's own layout reads as no prefix.
pub(crate) fn pfx_of(folder: &Folder, own: &dyn Fn(&Path) -> bool) -> io::Result<Pfx> {
    let pfx = OsStr::new("pfx");
    match folder.lstat(pfx)?.map(|m| m.kind) {
        None => Ok(Pfx::Missing),
        Some(Kind::Dir) => Ok(Pfx::Folder),
        Some(Kind::Link) => {
            let target = PathBuf::from(folder.read_link(pfx)?);
            let home = target == Path::new(".") || own(&target) || target == folder.real_path()?;
            Ok(if home { Pfx::Home } else { Pfx::Other })
        }
        Some(_) => Ok(Pfx::Other),
    }
}

/// The folder has no entry.
pub(crate) fn is_empty(folder: &Folder) -> io::Result<bool> {
    Ok(folder.names()?.is_empty())
}

/// umu-run makes `pfx` a link to the prefix folder by its resolved path.
/// Moved or copied, it still names the old folder, and a save sync before
/// the first run would write there; `pfx -> .` names the folder from
/// anywhere. True when it was changed.
pub(crate) fn point_pfx_home(folder: &Folder) -> io::Result<bool> {
    let pfx = OsStr::new("pfx");
    if folder.lstat(pfx)?.is_none_or(|m| m.kind != Kind::Link) || folder.read_link(pfx)? == "." {
        return Ok(false);
    }
    let tmp = OsStr::new(".pfx.podstage-tmp");
    if folder.lstat(tmp)?.is_some() {
        folder.remove(tmp)?;
    }
    folder.symlink(OsStr::new("."), tmp)?;
    folder.replace(tmp, pfx)?;
    Ok(true)
}

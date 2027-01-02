//! This host's own Steam library, the shared folder: where podstage
//! installs Steam games on a host without a desktop Steam. Every sandbox
//! reads it like a library of the desktop Steam ([`super::libraries::host`]
//! lists it), so a game installed once is in all of them.
//!
//! [`place`] is the one answer to where an install goes. The folder holds
//! `steamapps`, a session place (the run that installs mounts it writable,
//! every other session as the lower layer of an overlay), and beside it
//! [`MARKER`], which no session reaches. The marker tells a library without
//! games from what an unmounted disk leaves at its mount point: without it
//! an empty folder reads as missing, no sandbox loses a share, and no
//! install fills the disk below the mount point.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use crate::config::folders::{holds, spellings, within};
use crate::config::{Config, field};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, absent};
use crate::run::Ctx;

use super::libraries::{self, library_paths};

/// The file at the folder's root that [`make`] writes: it lies on the
/// library's disk. A name of podstage's own, since Steam writes and reads
/// its `libraryfolder.vdf`.
pub(crate) const MARKER: &str = ".podstage-library";

const MARKER_TEXT: &[u8] =
    b"The Steam library of podstage. Without this file the folder counts as not mounted.\n";

/// What an install leaves free on the file system of its place.
pub const SPARE_BYTES: u64 = 2_000_000_000;

/// Where podstage installs Steam games.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// This folder, which may not be there yet: [`ready`] before a write.
    Shared(PathBuf),
    /// The sandbox's own HOME, as an install in the stream goes.
    Home,
}

/// Where an install goes: the folder `host.steam_library` names; without
/// the key the default one ([`crate::paths::Paths::default_steam_library`])
/// when it is there or this host has no desktop Steam; else the sandbox's
/// HOME. Creates nothing. `Code::Invalid` for a folder the desktop Steam
/// has as a library (or that lies in or holds one): its games are the
/// desktop's to install and remove. An error, never a guess, when the
/// desktop Steam or its library list cannot be read.
pub fn place(ctx: &Ctx, cfg: &Config) -> Result<Place> {
    let desktop = desktop(ctx)?;
    let default = ctx.paths.default_steam_library();
    let folder = match cfg.steam_library(&ctx.paths)? {
        Some(folder) => folder,
        None if desktop.is_empty() || there(&default)? => default,
        None => return Ok(Place::Home),
    };
    if meets(&folder, &desktop) {
        return Err(field("host.steam_library", OF_DESKTOP));
    }
    Ok(Place::Shared(folder))
}

/// Why a folder cannot be the shared one beside the desktop Steam.
pub(crate) const OF_DESKTOP: &str = "must not be, lie in or hold a library folder of the desktop Steam: \
                          its games are installed there";

/// [`place`]'s rule against the desktop Steam for a folder about to be
/// set.
pub fn beside_desktop(ctx: &Ctx, folder: &Path) -> Result<()> {
    if meets(folder, &desktop(ctx)?) {
        return Err(field("steam_library", OF_DESKTOP));
    }
    Ok(())
}

/// The folder as the readers of the host's libraries take it: the one the
/// key names, or the default one once something is there; None on a host
/// that has neither. A look at the default one that fails counts as there:
/// the scan then says why it cannot be read.
pub(crate) fn folder(ctx: &Ctx, cfg: &Config) -> Option<PathBuf> {
    if let Ok(Some(folder)) = cfg.steam_library(&ctx.paths) {
        return Some(folder);
    }
    let default = ctx.paths.default_steam_library();
    there(&default).unwrap_or(true).then_some(default)
}

/// True when `folder`, the shared one, is, lies in or holds one of
/// `desktop`, the folders the desktop Steam lists: the desktop's then.
pub(super) fn meets(folder: &Path, desktop: &[PathBuf]) -> bool {
    let f = spellings(folder);
    desktop.iter().any(|d| holds(&f, d) || within(&f, d))
}

/// The folder of [`Place::Shared`] as an install needs it. The default one
/// is made at its first use; one the key names is made when it is set
/// (`ops::settings::set_steam_library`), so without its marker it is the
/// mount point of a disk that is away: `Code::NotFound` with the reason,
/// nothing made there. The same for a default folder that is a link or a
/// mount point.
pub fn ready(ctx: &Ctx, folder: &Path) -> Result<()> {
    if folder == ctx.paths.default_steam_library() && ours(folder)? {
        let data = &ctx.paths.data_dir;
        Folder::own(data).map_err(|e| Error::io("create", data, &e))?;
        return make(folder);
    }
    match libraries::why_missing(folder, MARKER)? {
        None => make(folder),
        Some(why) => Err(Error::new(
            Code::NotFound,
            format!(
                "the Steam library {} is missing ({why}): connect its drive, or set the folder \
                 again with podstage config steam-library",
                folder.display()
            ),
        )),
    }
}

/// Makes `folder` a library: the folder (the one above it must be there),
/// its `steamapps` and the marker, written last. What is there stays. A
/// `steamapps` that is a link is an error: it is a session place, and the
/// marker does not vouch for the disk a link leads to.
pub fn make(folder: &Path) -> Result<()> {
    let failed = |e: io::Error| Error::io("create", folder, &e);
    let root = match Folder::open_beneath(folder, &[], false) {
        Err(e) if absent(&e) => {
            let (Some(above), Some(name)) = (folder.parent(), folder.file_name()) else {
                return Err(failed(e));
            };
            Folder::open_beneath(above, &[name], true).map_err(failed)?
        }
        opened => opened.map_err(failed)?,
    };
    root.open_below(&[OsStr::new("steamapps")], true)
        .map_err(|e| Error::io("create", &folder.join("steamapps"), &e))?;
    let marker = OsStr::new(MARKER);
    let marked = |e: io::Error| Error::io("write", &folder.join(MARKER), &e);
    match root.lstat(marker).map_err(marked)? {
        Some(meta) if meta.kind == Kind::Regular => Ok(()),
        _ => root
            .write_atomic(marker, 0o644, |file| file.write_all(MARKER_TEXT))
            .map_err(marked),
    }
}

/// The default folder is not there, or is a real folder of the data
/// folder's own disk.
fn ours(folder: &Path) -> Result<bool> {
    match fs::symlink_metadata(folder) {
        Ok(m) if m.is_dir() => fsx::mount_point(folder)
            .map(|mounted| !mounted)
            .map_err(|e| Error::io("look at", folder, &e)),
        Ok(_) => Ok(false),
        Err(e) if absent(&e) => Ok(true),
        Err(e) => Err(Error::io("look at", folder, &e)),
    }
}

/// Something is at `folder`, a link that leads nowhere included.
fn there(folder: &Path) -> Result<bool> {
    match fs::symlink_metadata(folder) {
        Ok(_) => Ok(true),
        Err(e) if absent(&e) => Ok(false),
        Err(e) => Err(Error::io("look at", folder, &e)),
    }
}

/// The desktop Steam's root and library folders; empty without one.
fn desktop(ctx: &Ctx) -> Result<Vec<PathBuf>> {
    library_paths(libraries::user_home(ctx)?)
}

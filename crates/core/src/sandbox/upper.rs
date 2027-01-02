//! The overlay upper of a shared app: purged once it went stale (the
//! desktop's manifest overtook the sandbox's, or the desktop uninstalled
//! the app), and rid of what the desktop has too while both have the same
//! version ([`equal`]), never through a link.
//!
//! A process in the session container can make `upper/common` a link. A
//! removal through it would land outside the overlay storage, so the purge
//! is skipped and the library named: the host login goes on without it
//! (its Steam never mounts the overlay), a start refuses with the remedy.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::fsx;
use crate::run::Ctx;

use super::overlay;

pub(super) mod equal;

/// The extra of [`refusal`]: the library whose overlay upper is reached
/// through a link. A caller tells this refusal by the extra, never by the
/// detail.
pub(crate) const OVERLAY_LINK: &str = "overlay_link";

/// What [`purge`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purge {
    /// No upper of the app.
    Nothing,
    Purged,
    /// A folder on the way is a link: nothing removed.
    ThroughLink,
}

/// The overlay storage of `home` holds files of the app in `library`.
pub(super) fn has(ctx: &Ctx, home: &Path, library: &Path, installdir: &str) -> bool {
    let dirs = overlay::dirs(ctx, home, &library.join("steamapps"));
    let app = dirs.upper.join("common").join(installdir);
    !matches!(fs::symlink_metadata(app), Err(e) if fsx::absent(&e))
}

/// Removes `upper/common/<installdir>` of the overlay storage of `home`
/// and `library` (a library the desktop lists), through a folder opened
/// below the overlay storage with no link followed ([`fsx::beneath`]): a
/// link inside the app's folder goes as a link. Nothing is removed when a
/// folder on the way is a link ([`Purge::ThroughLink`]); a link on the way
/// to an upper that is not there is [`Purge::Nothing`].
pub(super) fn purge(ctx: &Ctx, home: &Path, library: &Path, installdir: &str) -> Result<Purge> {
    let common = overlay::dirs(ctx, home, &library.join("steamapps"))
        .upper
        .join("common");
    let stale = common.join(installdir);
    let base = ctx.paths.overlays_dir();
    let Ok(rel) = common.strip_prefix(&base) else {
        return Ok(Purge::ThroughLink);
    };
    let folder = match fsx::beneath::find_dir(&base, rel) {
        Ok(Some(folder)) => folder,
        Ok(None) => return Ok(Purge::Nothing),
        Err(e) => {
            return match fs::symlink_metadata(&stale) {
                Err(gone) if gone.kind() == io::ErrorKind::NotFound => Ok(Purge::Nothing),
                _ if is_link_on_way(&e) => Ok(Purge::ThroughLink),
                _ => Err(Error::io("look at", &stale, &e)),
            };
        }
    };
    let name = std::ffi::OsStr::new(installdir);
    match folder.lstat(name) {
        Ok(Some(_)) => {}
        Ok(None) => return Ok(Purge::Nothing),
        Err(e) => return Err(Error::io("look at", &stale, &e)),
    }
    folder
        .remove_all(name)
        .map_err(|e| Error::io("remove", &stale, &e))?;
    Ok(Purge::Purged)
}

/// A link (or a file) where [`fsx::beneath`] needs a folder.
fn is_link_on_way(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(code) if code == rustix::io::Errno::NOTDIR.raw_os_error()
            || code == rustix::io::Errno::LOOP.raw_os_error()
    )
}

/// Adds `library` to `found` once.
pub(super) fn note(found: &mut Vec<PathBuf>, library: &Path) {
    if !found.iter().any(|l| l == library) {
        found.push(library.to_path_buf());
    }
}

/// The progress line of a skipped purge of `library`, with the remedy.
pub(super) fn line(library: &Path) -> String {
    format!(
        "the overlay data of library {} is reached through a link: its stale files were not \
         purged; clear the sandbox's overlay data (sandboxes.clear_overlay)",
        library.display()
    )
}

/// The refusal of a start (and of one share or retraction) while the
/// overlay upper of `library` is reached through a link: `Code::Invalid`
/// with the library in [`OVERLAY_LINK`].
pub(super) fn refusal(library: &Path) -> Error {
    Error::new(
        Code::Invalid,
        format!(
            "the overlay data of library {} is reached through a link, so its stale files \
             cannot be purged; clear the sandbox's overlay data (sandboxes.clear_overlay)",
            library.display()
        ),
    )
    .with(OVERLAY_LINK, library.to_string_lossy().into_owned())
}

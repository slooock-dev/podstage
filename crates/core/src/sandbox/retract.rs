//! The two removals of provisioning: shared apps the desktop Steam
//! uninstalled (R-PRV-04), and download staging no download owns
//! (R-PRV-05). Both run under the guards of `provision`.
//!
//! The sandbox's `steamapps` is a session place: listed, read and emptied
//! through [`Folder`]s opened below the HOME, no link followed. A link a
//! session planted for `downloading` or a manifest is never followed:
//! through it a purge would remove host folders outside the HOME.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind};
use crate::run::Ctx;
use crate::steam::acf::Manifest;
use crate::steam::libraries::{Libraries, Library};

use super::provision::{FULLY_INSTALLED, MANIFEST_BYTES_MAX, Target, UPDATE_PENDING, host_apps};
use super::upper::{self, Purge};

/// What a retraction did, by install folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Retracted {
    pub retracted: Vec<String>,
    /// Not on the desktop's list but kept, in the sandbox's manifest order.
    pub skipped: Vec<String>,
    /// The kept apps by cause, causes in the order first met: one progress
    /// line each.
    pub kept: Vec<Kept>,
    /// Libraries whose overlay upper is reached through a link: the apps
    /// whose purge was due there are kept.
    pub overlay_links: Vec<PathBuf>,
}

/// Shared apps kept for one cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// What holds, naming the library or the entry.
    pub why: String,
    pub apps: Vec<String>,
}

impl Retracted {
    fn keep(&mut self, why: String, installdir: String) {
        match self.kept.iter_mut().find(|k| k.why == why) {
            Some(k) => k.apps.push(installdir.clone()),
            None => self.kept.push(Kept {
                why,
                apps: vec![installdir.clone()],
            }),
        }
        self.skipped.push(installdir);
    }
}

/// Retracts the shared apps (or only `only`) that the desktop's libraries
/// do not hold: only those whose `common/<installdir>` is a link (an app
/// the sandbox installed itself is a real folder), and only on a read that
/// proves the app gone (R-PRV-04): the library the link points into was
/// read in this run, no library is missing or unreadable as a whole (the
/// app may have moved there), and no manifest that could be the app's
/// failed to read. The link, the manifest and the app's upper go; the
/// prefix stays. Every other candidate is kept, with its cause in
/// [`Retracted::kept`].
pub(super) fn uninstalled(
    ctx: &Ctx,
    target: &Target,
    libs: &Libraries,
    only: Option<u32>,
) -> Result<Retracted> {
    let blind = blind(libs);
    let mut out = Retracted::default();
    let steamapps = target.dir("", false)?;
    // No `common` (or a link there): no app of it is a share.
    let common = steamapps.open_dir(OsStr::new("common")).ok();
    for (appid, manifest) in manifests(&steamapps, &target.steamapps)? {
        if only.is_some_and(|id| id != appid) || host_apps(libs).any(|(_, a)| a.appid == appid) {
            continue;
        }
        let Some(installdir) = installdir_of(&steamapps, &manifest) else {
            continue;
        };
        let link = target.steamapps.join("common").join(&installdir);
        let Some(common) = &common else {
            continue;
        };
        let Ok(dest) = common.read_link(OsStr::new(&installdir)).map(PathBuf::from) else {
            continue;
        };
        let dest = link.parent().map_or(dest.clone(), |p| p.join(&dest));
        let lib = match gone_from(libs, blind.as_deref(), appid, &dest) {
            Ok(lib) => lib,
            Err(why) => {
                out.keep(why, installdir);
                continue;
            }
        };
        if upper::purge(ctx, &target.home, &lib.path, &installdir)? == Purge::ThroughLink {
            upper::note(&mut out.overlay_links, &lib.path);
            let why = format!(
                "the overlay data of library {} is reached through a link",
                lib.path.display()
            );
            out.keep(why, installdir);
            continue;
        }
        common
            .remove(OsStr::new(&installdir))
            .map_err(|e| Error::io("remove", &link, &e))?;
        let path = target.steamapps.join(&manifest);
        steamapps
            .remove(&manifest)
            .map_err(|e| Error::io("remove", &path, &e))?;
        out.retracted.push(installdir);
    }
    Ok(out)
}

/// What ends a blind run while a library is missing: the drive is back,
/// or the library leaves Steam's list.
const MISSING_REMEDY: &str =
    crate::tr_key!("connect the drive or remove the library in Steam's storage settings");

/// Why no candidate may be retracted in this run, naming what is missing
/// (with [`MISSING_REMEDY`]) or unreadable; None when every library the
/// desktop lists was read.
fn blind(libs: &Libraries) -> Option<String> {
    if libs.steam_root.is_none() {
        return Some("no desktop Steam is found".to_owned());
    }
    let mut groups = Vec::new();
    let missing: Vec<String> = libs
        .missing
        .iter()
        .map(|m| format!("library {} is missing ({})", m.path.display(), m.why))
        .collect();
    if !missing.is_empty() {
        groups.push(format!("{}; {MISSING_REMEDY}", missing.join(", ")));
    }
    let unreadable: Vec<String> = libs
        .unreadable
        .iter()
        .filter(|u| u.library)
        .map(|u| format!("{} cannot be read ({})", u.path.display(), u.detail))
        .collect();
    if !unreadable.is_empty() {
        groups.push(unreadable.join(", "));
    }
    (!groups.is_empty()).then(|| groups.join("; "))
}

/// The read library app `appid` is gone from, its share linked to `dest`;
/// `Err` with why that is not proven. Only a library this run read can
/// tell that an app is gone: judged on "not reported missing or
/// unreadable" instead, a library the run never saw (no `steamapps`, not
/// on the list, an empty mount point) would lose every share, silently.
fn gone_from<'a>(
    libs: &'a Libraries,
    blind: Option<&str>,
    appid: u32,
    dest: &Path,
) -> std::result::Result<&'a Library, String> {
    if let Some(blind) = blind {
        return Err(format!("nothing is retracted while {blind}"));
    }
    let Some(library) = library_of(dest) else {
        return Err(format!(
            "{} lies in no library on the desktop's list",
            dest.display()
        ));
    };
    let Some(lib) = read_library(libs, &library) else {
        return Err(format!(
            "library {} is not on the desktop's list",
            library.display()
        ));
    };
    // A manifest that names the app, or names no app, may be its install.
    let unknown = libs
        .unreadable
        .iter()
        .find(|u| !u.library && u.appid.is_none_or(|id| id == appid));
    match unknown {
        Some(u) => Err(format!(
            "{} cannot be read ({})",
            u.path.display(),
            u.detail
        )),
        None => Ok(lib),
    }
}

/// The sandbox's manifests `appmanifest_<appid>.acf` in `steamapps` (at
/// `path`), by file name, sorted.
fn manifests(steamapps: &Folder, path: &Path) -> Result<Vec<(u32, OsString)>> {
    let names = steamapps.names().map_err(|e| Error::io("list", path, &e))?;
    let mut out = Vec::new();
    for name in names {
        let appid = name
            .to_str()
            .and_then(|n| n.strip_prefix("appmanifest_")?.strip_suffix(".acf"))
            .and_then(|id| id.parse().ok());
        if let Some(appid) = appid {
            out.push((appid, name));
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(out)
}

/// The `installdir` of manifest `name` in `steamapps` when it is one folder
/// name; None for a manifest that cannot be read or parsed, or is no
/// regular file.
fn installdir_of(steamapps: &Folder, name: &OsStr) -> Option<String> {
    let bytes = steamapps.read_regular(name, MANIFEST_BYTES_MAX).ok()??;
    let manifest = Manifest::parse(&bytes).ok()?;
    let mut parts = Path::new(&manifest.installdir).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) => Some(manifest.installdir),
        _ => None,
    }
}

/// `<library>` of a link target `<library>/steamapps/common/<installdir>`;
/// None for a target of another shape.
fn library_of(dest: &Path) -> Option<PathBuf> {
    let common = dest.parent()?;
    let steamapps = common.parent()?;
    (common.file_name()? == "common" && steamapps.file_name()? == "steamapps")
        .then(|| steamapps.parent().map(Path::to_path_buf))
        .flatten()
}

/// The library of [`Libraries::folders`] that `library` names, compared
/// resolved: an alias spelling of the root (`~/.steam/steam`) is the same
/// library. None for one the run did not read.
fn read_library<'a>(libs: &'a Libraries, library: &Path) -> Option<&'a Library> {
    let wanted = fsx::canonicalize_lax(library);
    libs.folders
        .iter()
        .find(|f| fsx::canonicalize_lax(&f.path) == wanted)
}

/// Removes the folders below `steamapps/downloading` that no download
/// owns: the app's manifest is gone, or it is fully installed with no
/// update pending. A manifest that cannot be read or parsed counts as a
/// live download: thrown away, its staging is downloaded again. Loose
/// files (`depot_*.delta`) and links stay.
pub(super) fn orphan_downloads(target: &Target) -> Result<usize> {
    let dir = target.steamapps.join("downloading");
    let steamapps = target.dir("", false)?;
    let downloading = match steamapps.open_dir(OsStr::new("downloading")) {
        Ok(folder) => folder,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(Error::io("list", &dir, &e)),
    };
    let mut staged: Vec<OsString> = Vec::new();
    for entry in downloading
        .entries()
        .map_err(|e| Error::io("list", &dir, &e))?
    {
        let (name, kind) = entry.map_err(|e| Error::io("list", &dir, &e))?;
        if kind == Kind::Dir {
            staged.push(name);
        }
    }
    staged.sort();
    let mut purged = 0;
    for name in staged {
        let manifest = target.manifest(name.to_string_lossy());
        let live = match steamapps.read_regular(OsStr::new(&manifest), MANIFEST_BYTES_MAX) {
            Err(_) => true,
            Ok(None) => false,
            Ok(Some(bytes)) => Manifest::parse(&bytes).map_or(true, |m| {
                m.state_flags & UPDATE_PENDING != 0 || m.state_flags & FULLY_INSTALLED == 0
            }),
        };
        if !live {
            let path = dir.join(&name);
            downloading
                .remove_all(&name)
                .map_err(|e| Error::io("remove", &path, &e))?;
            purged += 1;
        }
    }
    Ok(purged)
}

//! The apps of one library, from its manifests and game folders.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use crate::fsx::{Folder, absent};
use crate::steam::acf::Manifest;

use super::{FILE_BYTES_MAX, InstalledApp, Unreadable, is_manifest, unreadable};

/// Install folders of tools (Proton, the Linux runtimes): apps in the
/// manifest sense, but no games.
const TOOL_PREFIXES: [&str; 2] = ["Proton", "SteamLinuxRuntime"];

/// Steamworks Common Redistributables: what games share, and no game.
pub(crate) const REDISTRIBUTABLES: u32 = 228_980;

/// Whether app `appid` in the install folder `installdir` is a tool.
pub(crate) fn is_tool(appid: u32, installdir: &str) -> bool {
    appid == REDISTRIBUTABLES || TOOL_PREFIXES.iter().any(|p| installdir.starts_with(p))
}

/// The apps of one library, in order of their manifest names. None when its
/// `steamapps` cannot be listed (reported): an empty list would read as
/// "nothing installed".
pub(super) fn of(
    library: &Path,
    unreadable_out: &mut Vec<Unreadable>,
) -> Option<Vec<InstalledApp>> {
    let steamapps = library.join("steamapps");
    let listed = Folder::open_beneath(&steamapps, &[], false)
        .and_then(|folder| folder.names().map(|names| (folder, names)));
    let (folder, names) = match listed {
        Ok(listed) => listed,
        Err(e) => {
            unreadable_out.push(unreadable(&steamapps, &e));
            return None;
        }
    };
    let mut files: Vec<PathBuf> = Vec::new();
    for name in names {
        if is_manifest(name.as_bytes()) {
            if name.to_str().is_none() {
                unreadable_out.push(Unreadable {
                    path: steamapps.join(&name),
                    detail: "the file name is no UTF-8".into(),
                    library: false,
                    appid: None,
                });
            } else {
                files.push(steamapps.join(&name));
            }
        }
    }
    files.sort();
    Some(
        files
            .into_iter()
            .filter_map(|file| app_of(library, &folder, file, unreadable_out))
            .collect(),
    )
}

/// The app of manifest `file`, read by name from `steamapps` (the open
/// folder holding it) as a regular file.
fn app_of(
    library: &Path,
    steamapps: &Folder,
    file: PathBuf,
    unreadable: &mut Vec<Unreadable>,
) -> Option<InstalledApp> {
    let named: Option<u32> = file.file_name().and_then(|n| n.to_str()).and_then(|n| {
        n.strip_prefix("appmanifest_")?
            .strip_suffix(".acf")?
            .parse()
            .ok()
    });
    let mut fail = |detail: String| {
        unreadable.push(Unreadable {
            path: file.clone(),
            detail,
            library: false,
            appid: named,
        });
        None
    };
    let Some(appid) = named else {
        return fail("the file name holds no app id".into());
    };
    let name = file.file_name().unwrap_or(OsStr::new(""));
    let bytes = match steamapps.read_regular(name, FILE_BYTES_MAX) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return fail(io::Error::from(io::ErrorKind::NotFound).to_string()),
        Err(e) => return fail(e.to_string()),
    };
    let manifest = match Manifest::parse(&bytes) {
        Ok(manifest) => manifest,
        Err(e) => return fail(e.detail),
    };
    if manifest.installdir.is_empty() {
        return fail("the manifest has no installdir".into());
    }
    let mut parts = Path::new(&manifest.installdir).components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return fail("installdir is not a folder name".into());
    }
    // Only "not there" is "not installed"; a folder that cannot be looked
    // at is reported under its own path, below `steamapps/common`.
    let common = library.join("steamapps/common");
    match game_folder(&common, &manifest.installdir) {
        Ok(true) => {}
        Ok(false) => return None,
        Err(detail) => {
            unreadable.push(Unreadable {
                path: common.join(&manifest.installdir),
                detail,
                library: false,
                appid: Some(appid),
            });
            return None;
        }
    }
    Some(InstalledApp {
        appid,
        is_tool: is_tool(appid, &manifest.installdir),
        name: manifest.name,
        installdir: manifest.installdir,
        manifest: file,
        state_flags: manifest.state_flags,
        buildid: manifest.buildid,
        public_branch: manifest.public_branch,
        size_on_disk: manifest.size_on_disk,
    })
}

/// Whether the game folder `installdir` below `common` is there; `Err`
/// with the reason when that is not known. Only a name that is not in its
/// folder (or no `common` at all) is "not there". A link on the way that
/// leads nowhere (the game folder or `common` itself, into a drive that is
/// not mounted) is not known: read as "not there", the app would count as
/// uninstalled and its share be retracted from every sandbox, silently.
fn game_folder(common: &Path, installdir: &str) -> std::result::Result<bool, String> {
    let folder = common.join(installdir);
    let missing = match fs::metadata(&folder) {
        Ok(_) => return Ok(true),
        Err(e) if absent(&e) => e,
        Err(e) => return Err(e.to_string()),
    };
    for path in [&folder, common] {
        let is_link = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        if is_link && fs::metadata(path).is_err() {
            return Err(format!(
                "{} is a link that leads nowhere ({missing})",
                path.display()
            ));
        }
    }
    Ok(false)
}

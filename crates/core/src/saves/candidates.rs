//! Save folder candidates of a Wine prefix (F-SAV-08): the folders below
//! its user folders that hold files, newest first, for a new save pair.
//!
//! No link is followed below the prefix root: Wine links `Documents` and
//! others to the host user's folders, which hold no save of this prefix's
//! game, and a game can plant links in a sandbox's prefix.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use podstage_proto::api::{SaveCandidate, Side};

use crate::config::{PREFIX_VAR, SANDBOX_HOME};
use crate::fsx::{Folder, Kind, Opened};
use crate::games::model::{Game, Roots};

use super::plan;
use super::tree::mtime_ns;

/// The folders below a user folder where games keep saves.
const BASES: [&str; 6] = [
    "Documents",
    "Documents/My Games",
    "Saved Games",
    "AppData/Roaming",
    "AppData/Local",
    "AppData/LocalLow",
];

/// Windows and Wine defaults and caches (lower case); `my games` is a base
/// of its own. A name starting with `wine` is left out as well.
const NOT_SAVES: [&str; 14] = [
    "microsoft",
    "temp",
    "dxvk",
    "nvidia",
    "nvidia corporation",
    "d3dscache",
    "shadercache",
    "shader cache",
    "vkd3d-proton",
    "mesa_shader_cache",
    "my games",
    "my music",
    "my pictures",
    "my videos",
];

/// The bound of one candidate's walk: a folder past it counts the files
/// seen so far.
const FILES_MAX: u64 = 100_000;

/// A save-like folder found in a prefix.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The path below the user folder, `/`-joined.
    pub rel: String,
    /// The user folder's name.
    pub user: OsString,
    pub files: u64,
    pub size: u64,
    /// The newest mtime of its files, Unix seconds.
    pub newest: f64,
}

/// A prefix to look in: its root opened, the side it lives on and how it
/// is shown.
pub struct Place {
    pub root: Folder,
    /// The root's path on the host, for the candidate's `host`.
    pub path: PathBuf,
    pub side: Side,
    pub shown: String,
}

/// The candidates of the prefix opened as `pfx`, newest first.
pub fn walk(pfx: &Folder) -> Vec<Found> {
    let mut out = Vec::new();
    let Ok(users) = pfx.open_below(&[OsStr::new("drive_c"), OsStr::new("users")], false) else {
        return out;
    };
    for (user, folder) in subfolders(&users) {
        for base in BASES {
            let parts: Vec<&OsStr> = base.split('/').map(OsStr::new).collect();
            let Ok(b) = folder.open_below(&parts, false) else {
                continue;
            };
            for (name, dir) in subfolders(&b) {
                let lower = name.to_string_lossy().to_lowercase();
                if NOT_SAVES.contains(&lower.as_str()) || lower.starts_with("wine") {
                    continue;
                }
                let (files, size, newest) = stats(&dir);
                if files > 0 {
                    out.push(Found {
                        rel: format!("{base}/{}", name.to_string_lossy()),
                        user: user.clone(),
                        files,
                        size,
                        newest,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| b.newest.total_cmp(&a.newest));
    out
}

/// The sub-folders of `folder` that are no links, in name order.
fn subfolders(folder: &Folder) -> Vec<(OsString, Folder)> {
    let Ok(entries) = folder.entries() else {
        return Vec::new();
    };
    let mut names: Vec<OsString> = entries
        .filter_map(Result::ok)
        .filter(|(_, kind)| *kind == Kind::Dir)
        .map(|(name, _)| name)
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|n| folder.open_dir(&n).ok().map(|d| (n, d)))
        .collect()
}

/// `(files, bytes, newest mtime)` of the regular files below `root`, no
/// link followed.
fn stats(root: &Folder) -> (u64, u64, f64) {
    let (mut files, mut size, mut newest) = (0u64, 0u64, 0f64);
    let mut stack: Vec<Folder> = Vec::new();
    if let Ok(top) = root.open_below(&[], false) {
        stack.push(top);
    }
    while let Some(dir) = stack.pop() {
        let Ok(entries) = dir.entries() else {
            continue;
        };
        let listed: Vec<(OsString, Kind)> = entries.filter_map(Result::ok).collect();
        for (name, kind) in listed {
            match kind {
                Kind::Dir => {
                    if let Ok(sub) = dir.open_dir(&name) {
                        stack.push(sub);
                    }
                }
                Kind::Regular => {
                    if let Ok(Opened::Regular(_, meta)) = dir.open_regular(&name) {
                        files += 1;
                        size += meta.len();
                        newest = newest.max(mtime_ns(&meta) as f64 / 1e9);
                        if files >= FILES_MAX {
                            return (files, size, newest);
                        }
                    }
                }
                Kind::Link | Kind::Other => {}
            }
        }
    }
    (files, size, newest)
}

/// The game's own Wine prefix when it has one with `drive_c`: in the
/// sandbox (below `/home/player`, read at `home`), the shared prefix
/// (side `sandbox`: the program's folder, never a host save folder) or a
/// prefix on the host. `shown` is the sandbox-relative spelling for a
/// sandbox prefix, `~/...` for one on the host.
pub fn own_place(roots: &Roots, game: &Game, home: Option<&Path>) -> Option<Place> {
    let root = game.prefix().root()?;
    let r = Path::new(root);
    let has_drive = |f: &Folder| f.open_dir(OsStr::new("drive_c")).is_ok();
    if plan::scope(game) == podstage_proto::api::SaveScope::Shared {
        let folder = Folder::open_beneath(r, &[], false).ok().filter(has_drive)?;
        return Some(Place {
            root: folder,
            path: r.to_path_buf(),
            side: Side::Sandbox,
            shown: home_relative(roots, r),
        });
    }
    if let Ok(rel) = r.strip_prefix(SANDBOX_HOME) {
        let home = home?;
        let parts: Vec<&OsStr> = rel.iter().collect();
        let folder = Folder::open_beneath(home, &parts, false)
            .ok()
            .filter(has_drive)?;
        let apps = Path::new(".local/share/Steam/steamapps");
        let shown = match rel.strip_prefix(apps) {
            Ok(below) => below.to_string_lossy().into_owned(),
            Err(_) => format!("${{SANDBOX_HOME}}/{}", rel.display()),
        };
        return Some(Place {
            root: folder,
            path: home.join(rel),
            side: Side::Sandbox,
            shown,
        });
    }
    let folder = Folder::open_beneath(r, &[], false).ok().filter(has_drive)?;
    Some(Place {
        root: folder,
        path: r.to_path_buf(),
        side: Side::Host,
        shown: home_relative(roots, r),
    })
}

/// `~/rel` for a path inside the host home, else the path.
pub fn home_relative(roots: &Roots, path: &Path) -> String {
    for home in [roots.host_home.as_ref(), roots.home.as_ref()]
        .into_iter()
        .flatten()
    {
        if let Ok(rel) = path.strip_prefix(home) {
            return format!("~/{}", rel.display());
        }
    }
    path.to_string_lossy().into_owned()
}

/// The candidates of `place` as the API lists them: `sandbox` is the
/// session path of a pair (`${PREFIX}/drive_c/users/steamuser/<rel>`),
/// `host` the host folder for a prefix on the host.
pub fn list(roots: &Roots, place: &Place) -> Vec<SaveCandidate> {
    walk(&place.root)
        .into_iter()
        .map(|c| SaveCandidate {
            sandbox: format!("{PREFIX_VAR}/drive_c/users/steamuser/{}", c.rel),
            host: (place.side == Side::Host).then(|| {
                let path = place.path.join("drive_c/users").join(&c.user).join(&c.rel);
                home_relative(roots, &path)
            }),
            files: c.files,
            size: c.size,
            newest: (c.newest > 0.0).then_some(c.newest as u64),
            side: place.side,
            shown: place.shown.clone(),
            rel: c.rel,
        })
        .collect()
}

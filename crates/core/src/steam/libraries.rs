//! The desktop user's Steam: where it is, which library folders it lists
//! and what is installed in them; beside them this host's own library
//! ([`shared`]). Read only.
//!
//! What cannot be read is reported in [`Libraries::unreadable`] and does not
//! end the scan: an unparsable `libraryfolders.vdf` or manifest left out
//! silently would shrink the list the user selects games from, with no sign
//! that it is short.
//!
//! A library's `steamapps` is a session place: a sandbox with
//! `library_rw` mounts it writable. It is opened by its path (a link the
//! user made for it is followed: no session can replace it), and its
//! entries are read by name below it as regular files only, no link
//! followed, a fifo never opened: a fifo planted there would hold every
//! read of the libraries, a link would make the host parse a file outside.

use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use crate::config;
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, absent};
use crate::run::Ctx;
use crate::steam::acf::FULLY_INSTALLED;
use crate::steam::shared;
use crate::steam::vdf::Doc;

mod apps;

pub(crate) use apps::{REDISTRIBUTABLES, is_tool};

/// Where the primary Steam install may be, below the home, in priority order.
const ROOT_CANDIDATES: [&str; 3] = [".steam/steam", ".local/share/Steam", ".steam/root"];

/// The most a manifest or the library list is read to.
const FILE_BYTES_MAX: u64 = 16 << 20;

/// A file that could not be read or parsed, and the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub path: PathBuf,
    pub detail: String,
    /// The entry leaves a library out of [`Libraries::folders`] (the
    /// listing file or an entry of it, a library's path, its `steamapps`);
    /// false for one app of a library that stays.
    pub library: bool,
    /// The app a manifest-level entry is about, from the manifest's file
    /// name; None for a library-level entry and for a manifest whose name
    /// holds no app id (it may be any app's).
    pub appid: Option<u32>,
}

/// A library that is not there for now: its apps are gone for now, not
/// uninstalled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// As listed; the root as resolved.
    pub path: PathBuf,
    /// Why it counts as missing, for a line that names it.
    pub why: &'static str,
}

/// [`Missing::why`] of a library path that names nothing.
pub const NOT_THERE: &str = "the folder is not there";
/// [`Missing::why`] of a library without a `steamapps` folder (nothing of
/// that name, a link that leads nowhere, or no folder).
pub const NO_STEAMAPPS: &str = "it has no steamapps folder";
/// [`Missing::why`] of a `steamapps` that holds no entry at all.
pub const EMPTY_STEAMAPPS: &str = "steamapps is an empty folder, the disk may not be mounted";
/// [`Missing::why`] of app manifests over a `steamapps/common` that holds
/// no entry at all.
pub const EMPTY_COMMON: &str = "steamapps/common is an empty folder, the disk may not be mounted";
/// [`Missing::why`] of app manifests without a `steamapps/common`.
pub const NO_COMMON: &str = "it has app manifests but no steamapps/common folder";

/// An app of a library: its manifest names a game folder that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApp {
    /// From the manifest's file name `appmanifest_<appid>.acf`; the field
    /// inside the file is not used.
    pub appid: u32,
    /// The manifest's `name`, the install folder when it has none.
    pub name: String,
    /// A single folder name below `steamapps/common`.
    pub installdir: String,
    pub manifest: PathBuf,
    pub state_flags: u32,
    pub buildid: u64,
    /// As [`Manifest::public_branch`](crate::steam::acf::Manifest).
    pub public_branch: bool,
    pub size_on_disk: Option<u64>,
    /// A Proton or runtime folder, not a game.
    pub is_tool: bool,
}

impl InstalledApp {
    /// Its game folder.
    pub fn folder(&self) -> PathBuf {
        let steamapps = self.manifest.parent().unwrap_or(Path::new(""));
        steamapps.join("common").join(&self.installdir)
    }
}

/// One library folder (its path holds `steamapps`) and its apps, by
/// manifest file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    pub path: PathBuf,
    pub apps: Vec<InstalledApp>,
}

impl Library {
    pub fn steamapps(&self) -> PathBuf {
        self.path.join("steamapps")
    }

    pub fn common(&self) -> PathBuf {
        self.steamapps().join("common")
    }
}

/// An entry of the list `F-SBX-08` gives: what a sandbox's `app_ids`
/// select from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub appid: u32,
    pub name: String,
}

/// The desktop Steam and this host's own Steam library as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Libraries {
    /// None when no candidate exists.
    pub steam_root: Option<PathBuf>,
    /// This host's own library ([`shared::folder`]), the last of
    /// `folders`, also while it is missing or cannot be read; None on a
    /// host without one, and for a folder the desktop Steam lists (the
    /// desktop's then). Told from the desktop's with
    /// [`Libraries::is_shared`].
    pub shared: Option<PathBuf>,
    /// The root first, then the listed folders in file order, then the
    /// shared one.
    pub folders: Vec<Library>,
    /// The root, a listed library or the shared one that is not there for
    /// now; its apps are gone for now, not uninstalled. The reasons: the
    /// path names nothing ([`NOT_THERE`]); and, unless Steam's marker
    /// `libraryfolder.vdf`, for the shared one podstage's, (a regular file,
    /// not followed through a link) lies at the library's root, what an unmounted disk leaves at its
    /// mount point: no `steamapps` ([`NO_STEAMAPPS`]), an empty one
    /// ([`EMPTY_STEAMAPPS`]), app manifests over an empty or absent
    /// `steamapps/common` ([`EMPTY_COMMON`], [`NO_COMMON`]). Read as a
    /// library, each would count every app of it as uninstalled. With the
    /// marker the same shapes are a library without apps, or with its
    /// listed apps not installed; a `steamapps` that is a link leading
    /// nowhere or no folder stays missing (the marker does not vouch for
    /// another disk). See `classify`.
    pub missing: Vec<Missing>,
    /// What could not be read; empty when everything that exists was.
    /// Two kinds of entry, told apart by [`Unreadable::library`]. A library
    /// whose `steamapps` cannot be looked at or listed is left out of
    /// `folders`. A manifest-level entry (the manifest, its game folder or
    /// `steamapps/common` cannot be read or is a link that leads nowhere,
    /// or it holds no usable `installdir`) leaves the library in `folders`
    /// and only that app out of its `apps`, named in [`Unreadable::appid`].
    /// A caller that retracts what the host "lacks" does not act at all
    /// while a library is missing or a library-level entry is there (the
    /// app may have moved into that library), and treats an app as unknown
    /// while a manifest-level entry names it or names no app. Uninstalled
    /// is only an app absent from a library in `folders` then; a library
    /// not in `folders` says nothing about its apps.
    pub unreadable: Vec<Unreadable>,
}

impl Libraries {
    /// `path`, a library or an entry of `missing` or `unreadable`, is the
    /// shared library or lies in it.
    pub fn is_shared(&self, path: &Path) -> bool {
        self.shared
            .as_deref()
            .is_some_and(|s| path.starts_with(s) || path.starts_with(fsx::canonicalize_lax(s)))
    }

    /// The installed games, tools left out, sorted case-insensitively by
    /// name (then by appid). An app in two libraries counts once, in the
    /// first.
    pub fn games(&self) -> Vec<Game> {
        let mut seen = std::collections::BTreeSet::new();
        let mut games: Vec<Game> = self
            .folders
            .iter()
            .flat_map(|l| &l.apps)
            .filter(|a| !a.is_tool && seen.insert(a.appid))
            .map(|a| Game {
                appid: a.appid,
                name: a.name.clone(),
            })
            .collect();
        games.sort_by_cached_key(|g| (g.name.to_lowercase(), g.appid));
        games
    }
}

/// The first of `~/.steam/steam`, `~/.local/share/Steam`, `~/.steam/root`
/// that exists, resolved; None when none does. A candidate that cannot be
/// looked at (not "missing") is an error, not a skip: the root may be
/// there.
pub fn find_steam_root(home: &Path) -> Result<Option<PathBuf>> {
    for candidate in ROOT_CANDIDATES.iter().map(|c| home.join(c)) {
        match fs::canonicalize(&candidate) {
            Ok(root) => return Ok(Some(root)),
            Err(e) if absent(&e) => {}
            Err(e) => return Err(Error::io("look at", &candidate, &e)),
        }
    }
    Ok(None)
}

/// Reads the desktop Steam of `ctx.paths.home` and this host's own library
/// ([`shared::folder`]). `Code::Invalid` when there
/// is no home directory: the places cannot be named, and an empty list
/// would read as "no games". An error when a root candidate cannot be
/// looked at.
pub fn host(ctx: &Ctx) -> Result<Libraries> {
    let home = user_home(ctx)?;
    let mut out = Libraries {
        steam_root: find_steam_root(home)?,
        shared: None,
        folders: Vec::new(),
        missing: Vec::new(),
        unreadable: Vec::new(),
    };
    let mut paths = Vec::new();
    if let Some(root) = out.steam_root.clone() {
        // The root is a library without being listed.
        paths.push(root.clone());
        paths.extend(listed(&root, &mut out.unreadable));
    }
    // A config that does not load names no folder: every caller that acts
    // on the libraries refuses by itself then, and a share into a folder
    // not in the list is kept.
    let cfg = config::load(ctx).unwrap_or_default();
    out.shared = shared::folder(ctx, &cfg).filter(|f| !shared::meets(f, &paths));
    paths.extend(out.shared.clone());
    let mut seen = Vec::new();
    for path in paths {
        let marker = if Some(&path) == out.shared.as_ref() {
            shared::MARKER
        } else {
            MARKER
        };
        match classify(&path, marker, &mut seen) {
            Reading::Again => {}
            Reading::Scan => {
                if let Some(mut apps) = apps::of(&path, &mut out.unreadable) {
                    // A first install that was cut short goes on in the next
                    // run. A session with it would load the rest for itself.
                    if Some(&path) == out.shared.as_ref() {
                        apps.retain(|app| app.state_flags & FULLY_INSTALLED != 0);
                    }
                    out.folders.push(Library { path, apps });
                }
            }
            Reading::NoApps => out.folders.push(Library {
                path,
                apps: Vec::new(),
            }),
            Reading::Missing(why) => out.missing.push(Missing { path, why }),
            Reading::Unknown(entry) => out.unreadable.push(entry),
        }
    }
    Ok(out)
}

/// The home the desktop Steam lies below; `Code::Invalid` without one.
pub(super) fn user_home(ctx: &Ctx) -> Result<&Path> {
    ctx.paths.home.as_deref().ok_or_else(|| {
        Error::new(
            Code::Invalid,
            "no home directory to find the desktop Steam in",
        )
    })
}

/// Why the library at `path`, whose disk holds the file `marker` at its
/// root, counts as missing; None for one that reads as a library. An error
/// when that cannot be told.
pub(super) fn why_missing(path: &Path, marker: &str) -> Result<Option<&'static str>> {
    match classify(path, marker, &mut Vec::new()) {
        Reading::Missing(why) => Ok(Some(why)),
        Reading::Unknown(entry) => Err(Error::new(
            Code::Internal,
            format!("{} cannot be read: {}", entry.path.display(), entry.detail),
        )),
        Reading::Again | Reading::Scan | Reading::NoApps => Ok(None),
    }
}

/// Steam's marker of a library it added, at the library's root: it lies on
/// the library's disk, so an empty mount point does not have it.
pub(crate) const MARKER: &str = "libraryfolder.vdf";

/// How a library path reads ([`classify`]).
enum Reading {
    /// The resolved path of a library classified before.
    Again,
    /// A library: its `steamapps` is scanned for apps.
    Scan,
    /// A library without apps: marked, nothing named `steamapps`.
    NoApps,
    Missing(&'static str),
    /// Something on the way cannot be looked at: a library-level entry.
    Unknown(Unreadable),
}

/// How the library at `path` reads, the whole table in one place:
///
/// | state of `path`                                  | reads as                     |
/// |--------------------------------------------------|------------------------------|
/// | absent                                           | missing, [`NOT_THERE`]       |
/// | no marker, no `steamapps`                        | missing, [`NO_STEAMAPPS`]    |
/// | no marker, `steamapps` holds no entry            | missing, [`EMPTY_STEAMAPPS`] |
/// | no marker, manifests over an empty `common`      | missing, [`EMPTY_COMMON`]    |
/// | no marker, manifests and no `common`             | missing, [`NO_COMMON`]       |
/// | marker, nothing named `steamapps`, or empty      | a library without apps       |
/// | marker, manifests over an empty or no `common`   | a library, apps not installed |
/// | `steamapps` has entries, `common` holds a folder | a library, marker not looked at |
/// | the marker cannot be looked at                   | a library-level entry        |
///
/// The marker is the file `marker` ([`MARKER`] for the desktop's
/// libraries, [`shared::MARKER`] for podstage's own), a regular file judged
/// without following a link; its content is never read. A `steamapps` that is a
/// link leading nowhere, or no folder, stays missing with the marker: its
/// apps lie on another disk. A marker left in the folder below a mount
/// point reads as the library while the disk is away: its shares are
/// retracted in that run and shared again once the disk is back. A path
/// whose resolved form is in `seen` reads [`Reading::Again`]; every other
/// resolved path is added.
fn classify(path: &Path, marker: &str, seen: &mut Vec<PathBuf>) -> Reading {
    let library = match fs::canonicalize(path) {
        Ok(resolved) => resolved,
        Err(e) if absent(&e) => return Reading::Missing(NOT_THERE),
        Err(e) => return Reading::Unknown(unreadable(path, &e)),
    };
    if seen.contains(&library) {
        return Reading::Again;
    }
    seen.push(library.clone());
    let steamapps = library.join("steamapps");
    let (why, marked) = match fs::metadata(&steamapps) {
        Ok(meta) if meta.is_dir() => match unmounted(&steamapps) {
            Some(why) => (why, Reading::Scan),
            None => return Reading::Scan,
        },
        Ok(_) => return Reading::Missing(NO_STEAMAPPS),
        Err(e) if absent(&e) => {
            if fs::symlink_metadata(&steamapps).is_ok() {
                return Reading::Missing(NO_STEAMAPPS);
            }
            (NO_STEAMAPPS, Reading::NoApps)
        }
        Err(e) => return Reading::Unknown(unreadable(&steamapps, &e)),
    };
    let marker = library.join(marker);
    fsx::failpoint::reached("library marker", &marker);
    match fs::symlink_metadata(&marker) {
        Ok(meta) if meta.is_file() => marked,
        Ok(_) => Reading::Missing(why),
        Err(e) if absent(&e) => Reading::Missing(why),
        Err(e) => Reading::Unknown(unreadable(&marker, &e)),
    }
}

/// The shapes an unmounted disk leaves at a mount point on `steamapps` or
/// on `steamapps/common` ([`classify`] asks the marker then):
/// [`EMPTY_STEAMAPPS`] for a `steamapps` that holds no entry,
/// [`EMPTY_COMMON`] for app manifests over a `common` folder that holds no
/// entry, [`NO_COMMON`] for app manifests without one. None otherwise,
/// also when a listing fails or `common` is a link that leads nowhere (the
/// app scan reports those).
fn unmounted(steamapps: &Path) -> Option<&'static str> {
    let names = Folder::open_beneath(steamapps, &[], false)
        .and_then(|f| f.names())
        .ok()?;
    if names.is_empty() {
        return Some(EMPTY_STEAMAPPS);
    }
    if !names.iter().any(|n| is_manifest(n.as_bytes())) {
        return None;
    }
    // Opened by its path, a link followed: only whether it holds an entry
    // is used, and a session that writes `steamapps` can empty `common`
    // itself.
    let common = steamapps.join("common");
    match Folder::open_beneath(&common, &[], false).and_then(|f| f.names()) {
        Ok(entries) => entries.is_empty().then_some(EMPTY_COMMON),
        Err(_) => fs::symlink_metadata(&common)
            .is_err_and(|e| absent(&e))
            .then_some(NO_COMMON),
    }
}

/// A file name of the shape `appmanifest_*.acf`.
fn is_manifest(name: &[u8]) -> bool {
    name.starts_with(b"appmanifest_") && name.ends_with(b".acf")
}

/// A library left out: its path or its `steamapps` cannot be read.
fn unreadable(path: &Path, e: &io::Error) -> Unreadable {
    Unreadable {
        path: path.to_path_buf(),
        detail: e.to_string(),
        library: true,
        appid: None,
    }
}

/// The `path` of every entry of `libraryfolders.vdf`, absolute ones only.
fn listed(root: &Path, unreadable: &mut Vec<Unreadable>) -> Vec<PathBuf> {
    let file = root.join(LIST);
    let entries = match list_entries(root) {
        Ok(entries) => entries,
        Err((_, detail)) => {
            unreadable.push(Unreadable {
                path: file,
                detail,
                library: true,
                appid: None,
            });
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for entry in entries {
        match entry {
            Ok(path) => out.push(path),
            Err(detail) => unreadable.push(Unreadable {
                path: file.clone(),
                detail,
                library: true,
                appid: None,
            }),
        }
    }
    out
}

/// The library list of the desktop Steam at `root`, below it.
pub(crate) const LIST: &str = "steamapps/libraryfolders.vdf";

/// Each entry of the library list: its absolute path, or why it has none.
/// No list is no entry. `Err` with the read's code and reason when the
/// list cannot be read or parsed.
type Entries = std::result::Result<Vec<std::result::Result<PathBuf, String>>, (Code, String)>;

fn list_entries(root: &Path) -> Entries {
    let list = Path::new(LIST);
    let (dir, name) = (
        list.parent().unwrap_or(list),
        list.file_name().unwrap_or_default(),
    );
    let read = Folder::open_beneath(&root.join(dir), &[], false)
        .and_then(|folder| folder.read_regular(name, FILE_BYTES_MAX));
    let bytes = match read {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(Vec::new()),
        Err(e) if absent(&e) => return Ok(Vec::new()),
        Err(e) => return Err((Code::Internal, e.to_string())),
    };
    let doc = Doc::parse(&bytes).map_err(|e| (e.code, e.detail))?;
    let entries = doc.keys(&["libraryfolders"]).unwrap_or_default();
    Ok(entries
        .into_iter()
        .map(|key| match doc.get(&["libraryfolders", key, "path"]) {
            Some(path) if Path::new(path).is_absolute() => Ok(PathBuf::from(path)),
            Some(_) => Err(format!(
                "library entry {key} has a path that is not absolute"
            )),
            None => Err(format!("library entry {key} has no path")),
        })
        .collect())
}

/// The desktop Steam's root and every folder its library list names, as
/// written there; empty without a desktop Steam below `home`. For a rule
/// that must not pass on a list it could not read: a root candidate that
/// cannot be looked at, a list that cannot be read or parsed and an entry
/// without an absolute path are errors with the read's code, the detail
/// naming the file's role, not its path.
pub fn library_paths(home: &Path) -> Result<Vec<PathBuf>> {
    let root = find_steam_root(home).map_err(|e| {
        Error::new(
            e.code,
            "the desktop Steam folder cannot be looked at, so its folders cannot be told apart",
        )
    })?;
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    let unreadable = |code: Code, why: String| {
        Error::new(
            code,
            format!("the desktop Steam's library list (libraryfolders.vdf) cannot be read: {why}"),
        )
    };
    let mut out = vec![root.clone()];
    for entry in list_entries(&root).map_err(|(code, why)| unreadable(code, why))? {
        out.push(entry.map_err(|why| unreadable(Code::Invalid, why))?);
    }
    Ok(out)
}

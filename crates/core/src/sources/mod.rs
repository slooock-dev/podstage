//! Game sources: the places games are offered from, read and never
//! written. [`rows`] turns what a source holds on disk into [`SourceRow`]s
//! for a later add; [`find`] reads one row again by its reference.
//!
//! A source whose program is not installed (its folder is missing) is an
//! empty source. A source that is installed but cannot be read (a file
//! that cannot be opened, a broken record file, a database that is busy or
//! has pending writes, a bound passed) is `Code::SourceUnreadable`, never
//! "no games" and never "the record is gone": a caller that dropped a game
//! for a record it could not read would detach it from its source, silently.
//! [`find`] answers `None` only after the whole source (or, for the scan,
//! the row's own folder) was read.
//!
//! Every read is bounded ([`MAX_STORE_BYTES`] and the other limits below).
//! Passing a bound of a record source or the store is `SourceUnreadable`.
//! A listing that decides one row (the names of a folder matched
//! case-insensitively, the tools folder of a Wine pick) that is past its
//! bound or cannot be read blocks that row ("could not be read" or "config
//! not readable"); it does not make the source unreadable. No list is cut
//! at a bound. The texts of an error name the
//! source and the role of the file, never a host path: a device in the
//! home network reads them.
//!
//! What a row carries beyond the contract's fields:
//!
//! - `entry.prefix_mode` is the row's default `prefix` (`none` for native).
//!   `entry.prefix_path` is the desktop's prefix only when that default is
//!   `desktop`; for a copy (`shared`, a Wine-runner row) the desktop's
//!   prefix has no field in `SourceRow`: [`find`] returns it in [`Found`].
//! - `prefix_choices` is `[]` for a native or blocked row, `[shared]` for
//!   a Windows game without a desktop prefix or run by a Wine build (offered
//!   as a copy only: Proton in place would hide the desktop's saves), else
//!   `[desktop, shared]`. `prefix` is the default among them without the
//!   `library_rw` question, which the add decides.
//! - `start_file` and `start_kind` are set in the scan's list, for the
//!   desktop shortcut rows in it too. [`Found::starts`] holds the scan row
//!   once per start file it offers; `start_choices` stays empty,
//!   `ops::games::source_rows` fills it.
//! - `duplicate`, `sandboxes_note`, `save_hint` and `warnings` (from
//!   [`Found::leads`]) stay empty, and `default_pick` is only "not blocked
//!   and not an installer": they need the game list and the sandboxes,
//!   `ops::games::source_rows` fills them.
//! - A row is startable (`blocked` empty) only when its `entry` passes
//!   `RawGame::problems` with the row's default `prefix` (and, where
//!   offered, as `desktop` too). A Windows scan row that defaults to
//!   `shared` carries the pin as `compat_tool`, which the rules require.

mod desktop_steam;
mod heroic;
mod heroic_task;
mod links;
mod lutris;
mod lutris_db;
mod note;
mod probe;
pub(crate) mod proton;
mod row;
mod scan;
mod yaml;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::api::{GameSource, SourceRef, SourceRow};
use rustix::fs::OFlags;

use crate::error::{Error, Result};
use crate::games::model::Roots;
use crate::run::Ctx;

pub(crate) use desktop_steam::tools_by_appid as desktop_tools_by_appid;
pub use links::Lead;
pub(crate) use links::dead_end;
pub(crate) use note::{english, joined, note, plain, within};
pub(crate) use proton::host_has;
pub use proton::{Resolved, default_pin, default_tool, resolve};
pub use row::COPIED;
pub(crate) use row::{CANNOT_READ, Cand, NO_CONFIG, NOT_FOUND, WINE_NOTE};
pub(crate) use scan::in_a_sandbox;

/// Largest record file of a store (installed games, library). Larger is
/// `SourceUnreadable`.
pub const MAX_STORE_BYTES: u64 = 16 << 20;
/// Largest settings, info or config file.
pub const MAX_SETTINGS_BYTES: u64 = 1 << 20;
/// Largest game file of Lutris (YAML).
pub const MAX_YAML_BYTES: u64 = 256 << 10;
/// Largest `pga.db`.
pub const MAX_DB_BYTES: u64 = 256 << 20;
/// Records of one store or table; a source with more is unreadable.
pub const MAX_RECORDS: usize = 5000;
/// Bytes one source read may take from files in total.
pub const MAX_READ_BYTES: u64 = 64 << 20;
/// Folders (and their files) the folder scan looks at in one call.
pub const MAX_SCAN_ENTRIES: usize = 100_000;
/// Bytes the folder scan reads from files in one call (`.desktop` files,
/// the first bytes of executables, start scripts).
pub const MAX_SCAN_READ_BYTES: u64 = 16 << 20;
/// Game folders one scan lists (the folders directly below a scanned one).
pub const MAX_SCAN_FOLDERS: usize = 2000;
/// Start files one scan row offers, the best ones by rank. A reference names
/// one of them.
pub const MAX_STARTS: usize = 20;
/// Depth of the walk below a game folder.
pub const SCAN_DEPTH: usize = 3;
/// Names read from one folder when a path is matched case-insensitively
/// or a tool is picked by version.
const MAX_LIST: usize = 20_000;

/// Whether a Wine-runner row may run in the desktop's prefix. While false
/// such a row offers `shared` only: no Proton start has shown that it leaves
/// a prefix usable for the Wine build that made it.
pub const WINE_RUNNER_IN_PLACE: bool = false;

/// The runs-with of a Linux game.
pub(crate) const LINUX: &str = "Linux";
/// The runs-with of a Windows game without a Proton of its own: umu-run's
/// default.
pub(crate) const UMU_PROTON: &str = "UMU-Proton";

/// Test hooks of the database reads: a closure between the read and its
/// final check, and the progress bound. Without the feature `failpoints`
/// the product's bound holds.
#[cfg(feature = "failpoints")]
pub mod failpoint {
    /// `f` runs once, at the next database read of this thread, after its
    /// last row and before the final check: `fsx::failpoint`'s point
    /// `lutris read`, through its hook.
    pub fn after_read(f: impl FnOnce() + 'static) {
        let f = std::cell::Cell::new(Some(f));
        crate::fsx::failpoint::set_hook(move |point, _| {
            if point == "lutris read"
                && let Some(f) = f.take()
            {
                f();
            }
        });
    }

    thread_local! {
        static BOUND: std::cell::Cell<Option<(i32, u32)>> = const { std::cell::Cell::new(None) };
    }

    /// The next database read of this thread calls its progress handler
    /// every `ops` VM instructions and interrupts the statement after
    /// `steps` calls, in place of the product's bound.
    pub fn step_bound(ops: i32, steps: u32) {
        BOUND.with(|b| b.set(Some((ops, steps))));
    }

    pub(crate) fn bound(ops: i32, steps: u32) -> (i32, u32) {
        BOUND.with(|b| b.take()).unwrap_or((ops, steps))
    }
}

#[cfg(not(feature = "failpoints"))]
pub(crate) mod failpoint {
    #[inline(always)]
    pub(crate) fn bound(ops: i32, steps: u32) -> (i32, u32) {
        (ops, steps)
    }
}

/// One place games are offered from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    /// The name in the API (`heroic`).
    pub name: &'static str,
    pub source: GameSource,
    /// Reads the folders of `app.game_dirs` (or the ones passed to
    /// [`rows_in`]); the others read their program's own files.
    pub reads_dirs: bool,
}

static REGISTRY: [Source; 4] = [
    Source {
        name: GameSource::DesktopSteam.as_str(),
        source: GameSource::DesktopSteam,
        reads_dirs: false,
    },
    Source {
        name: GameSource::Heroic.as_str(),
        source: GameSource::Heroic,
        reads_dirs: false,
    },
    Source {
        name: GameSource::Lutris.as_str(),
        source: GameSource::Lutris,
        reads_dirs: false,
    },
    Source {
        name: GameSource::Scan.as_str(),
        source: GameSource::Scan,
        reads_dirs: true,
    },
];

/// The sources that have a reader here, in display order.
pub fn registry() -> &'static [Source] {
    &REGISTRY
}

/// The rows of `source`, sorted by name and key (the scan: by folder
/// name). `Code::NotFound` for a name that is not in the [`registry`],
/// `Code::SourceUnreadable` when the source is installed and cannot be
/// read. The scan reads `app.game_dirs` of the config.
pub fn rows(ctx: &Ctx, source: &str) -> Result<Vec<SourceRow>> {
    rows_in(ctx, source, None)
}

/// [`rows`] with the scan folders given: a caller that checked a client's
/// `dirs` passes them here. `Code::Invalid` for folders given to a source
/// that reads none.
pub fn rows_in(ctx: &Ctx, source: &str, dirs: Option<&[PathBuf]>) -> Result<Vec<SourceRow>> {
    Ok(found_in(ctx, source, dirs)?
        .into_iter()
        .map(|f| f.row)
        .collect())
}

/// [`rows_in`] with what an add needs beside each row ([`Found`]): the
/// listing of a caller that judges the desktop prefixes.
pub fn found_in(ctx: &Ctx, source: &str, dirs: Option<&[PathBuf]>) -> Result<Vec<Found>> {
    let src = lookup(source)?;
    if dirs.is_some() && !src.reads_dirs {
        return Err(Error::new(
            Code::Invalid,
            format!("the source {source} reads no folders"),
        ));
    }
    let cands = candidates(ctx, src, dirs)?;
    Ok(cands.into_iter().map(|c| found(c, src.source)).collect())
}

/// `c` as a row with its desktop prefix: only for a row that is not
/// blocked and only an absolute path.
fn found(c: Cand, source: GameSource) -> Found {
    let source = c.source.unwrap_or(source);
    let prefix = c.desktop_prefix.clone();
    let wine_runner = c.wine_runner;
    let leads = c.leads.clone();
    let mut c = c;
    let starts = std::mem::take(&mut c.starts)
        .into_iter()
        .map(|s| found(s, source))
        .collect();
    let row = c.into_row(source);
    let desktop_prefix = prefix.filter(|p| row.blocked.is_empty() && p.starts_with('/'));
    Found {
        row,
        desktop_prefix,
        wine_runner,
        leads,
        starts,
    }
}

fn candidates(ctx: &Ctx, src: &Source, dirs: Option<&[PathBuf]>) -> Result<Vec<Cand>> {
    match src.source {
        GameSource::DesktopSteam => desktop_steam::candidates(ctx),
        GameSource::Heroic => heroic::candidates(ctx),
        GameSource::Lutris => lutris::candidates(ctx),
        GameSource::Scan => scan::candidates(ctx, dirs),
        _ => Err(Error::new(
            Code::Internal,
            format!("the source {} has no reader", src.name),
        )),
    }
}

/// A row read again by its reference, with what an add needs that the row
/// does not carry. The row is the contract's; the rest stays in the core.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub row: SourceRow,
    /// The prefix the desktop program runs the game in: the other
    /// program's text, expanded but not resolved, for a row that is not
    /// blocked and only when it is an absolute path; else `None` (a
    /// blocked row says why in `blocked`). The add judges it before
    /// anything is copied: a folder, outside every sandbox HOME, no system
    /// path. A copy reads from there; the path does not travel through the
    /// client.
    pub desktop_prefix: Option<String>,
    /// The desktop runs that prefix with a Wine build, not a Proton.
    pub wine_runner: bool,
    /// The links a scan row's start depends on that leave its game folder:
    /// dead in a session that does not mount where they lead.
    pub leads: Vec<Lead>,
    /// A scan row with each start file it offers, its own among them, as
    /// the scan ranks them; empty with only one.
    pub starts: Vec<Found>,
}

/// The row `r#ref` names, read again. A record source (`desktop-steam`,
/// `heroic`, `lutris`) is read completely first; the scan reads the row's own folder. `None`
/// only when that read succeeded and the row is not there (the folder is
/// missing, no start file of the reference remains);
/// `SourceUnreadable` when the source or the folder cannot be read. A scan
/// reference names whatever folder it holds: a caller that passes a
/// client's reference checks it as it checks the folders of [`rows_in`].
pub fn find(ctx: &Ctx, source: &str, r#ref: &SourceRef) -> Result<Option<Found>> {
    let src = lookup(source)?;
    let found = |c: Cand| found(c, src.source);
    if src.source == GameSource::Scan {
        return Ok(scan::one(ctx, r#ref)?.map(found));
    }
    let Some(key) = r#ref.key.as_deref() else {
        return Err(Error::new(
            Code::Invalid,
            format!("the source {source} needs a key"),
        ));
    };
    Ok(candidates(ctx, src, None)?
        .into_iter()
        .find(|c| c.key == key)
        .map(found))
}

fn lookup(source: &str) -> Result<&'static Source> {
    REGISTRY
        .iter()
        .find(|s| s.name == source)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no game source '{source}'")))
}

/// `SourceUnreadable` for `role` of `source` ("settings", "database"),
/// with the reason and no path.
pub(crate) fn unreadable(source: &str, role: &str, why: impl std::fmt::Display) -> Error {
    Error::new(Code::SourceUnreadable, format!("{source}: {role}: {why}"))
}

/// Reads of one source call, bounded in size per file and in total.
pub(crate) struct Reader {
    source: &'static str,
    left: Cell<u64>,
}

impl Reader {
    pub(crate) fn new(source: &'static str) -> Reader {
        Reader {
            source,
            left: Cell::new(MAX_READ_BYTES),
        }
    }

    pub(crate) fn fail(&self, role: &str, why: impl std::fmt::Display) -> Error {
        unreadable(self.source, role, why)
    }

    /// Whether `path` is a regular file (links followed, as the programs
    /// that wrote it follow them). A path that does not exist is `false`;
    /// one that cannot be looked at (a folder without permission) is an
    /// error, not "not installed".
    pub(crate) fn is_file(&self, path: &Path, role: &str) -> Result<bool> {
        match fs::metadata(path) {
            Ok(meta) => Ok(meta.is_file()),
            Err(e) if absent(&e) => Ok(false),
            Err(e) => Err(self.fail(role, e)),
        }
    }

    /// Whether `path` is a folder; as [`Reader::is_file`].
    pub(crate) fn is_dir(&self, path: &Path, role: &str) -> Result<bool> {
        match fs::metadata(path) {
            Ok(meta) => Ok(meta.is_dir()),
            Err(e) if absent(&e) => Ok(false),
            Err(e) => Err(self.fail(role, e)),
        }
    }

    /// The bytes of the file at `path`; `None` when it does not exist.
    /// Not a regular file, larger than `limit`, or past the total of this
    /// reader is unreadable.
    pub(crate) fn bytes(&self, path: &Path, limit: u64, role: &str) -> Result<Option<Vec<u8>>> {
        match read_bounded(path, limit.min(self.left.get())) {
            Ok(Some(bytes)) => {
                self.left.set(self.left.get() - bytes.len() as u64);
                Ok(Some(bytes))
            }
            Ok(None) => Ok(None),
            Err(why) => Err(self.fail(role, why)),
        }
    }

    /// [`Reader::bytes`] as text.
    pub(crate) fn text(&self, path: &Path, limit: u64, role: &str) -> Result<Option<String>> {
        match self.bytes(path, limit, role)? {
            Some(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| self.fail(role, "not UTF-8 text")),
            None => Ok(None),
        }
    }

    /// The JSON in `path`; `None` when the file does not exist.
    pub(crate) fn json(
        &self,
        path: &Path,
        limit: u64,
        role: &str,
    ) -> Result<Option<serde_json::Value>> {
        match self.bytes(path, limit, role)? {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| self.fail(role, format!("not valid JSON: {e}"))),
            None => Ok(None),
        }
    }
}

/// Whether `path` is a folder. Missing is `false`; a path that cannot be
/// looked at is `Err`, not "not there".
pub(crate) fn dir_at(path: &Path) -> std::result::Result<bool, ()> {
    match std::fs::metadata(path) {
        Ok(m) => Ok(m.is_dir()),
        Err(e) if crate::fsx::absent(&e) => Ok(false),
        Err(_) => Err(()),
    }
}

/// The path names nothing (a missing entry). A parent that is no folder
/// is not "absent": it is an error the caller reports.
fn absent(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound
}

/// The bytes of `path` up to `limit`, links followed. `Ok(None)` for a
/// missing file; the error text names the problem, not the path. The open
/// does not block on a fifo.
pub(crate) fn read_bounded(
    path: &Path,
    limit: u64,
) -> std::result::Result<Option<Vec<u8>>, String> {
    let file = File::options()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits() as i32)
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(e) if absent(&e) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > limit {
        return Err(format!("larger than {limit} bytes"));
    }
    match crate::fsx::read_capped(file, limit).map_err(|e| e.to_string())? {
        Some(bytes) => Ok(Some(bytes)),
        None => Err(format!("larger than {limit} bytes")),
    }
}

/// The names (UTF-8 only) in the folder `path`; empty for a folder that
/// does not exist. A folder that cannot be listed, or holds more than
/// [`MAX_LIST`] entries, is an error: a subset would pick the wrong name.
pub(crate) fn list_names(path: &Path) -> std::io::Result<Vec<String>> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if absent(&e) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        if names.len() >= MAX_LIST {
            return Err(std::io::Error::other(format!(
                "more than {MAX_LIST} entries"
            )));
        }
        match entry?.file_name().into_string() {
            Ok(name) => names.push(name),
            Err(_) => log::warn!("sources: a name that is not UTF-8 is left out of a listing"),
        }
    }
    names.sort();
    Ok(names)
}

/// `path` with each missing part replaced by an entry of its folder that
/// differs only in case, as Lutris and gogdl do for paths that come from
/// Windows. A relative path, an existing one and a part without a match
/// stay as they are. Lists folders only. `Err` when a folder on the way
/// exists and cannot be listed (or holds more than [`MAX_LIST`] entries):
/// the match would run on a partial listing.
pub(crate) fn fix_case(path: &str) -> std::result::Result<String, ()> {
    if !path.starts_with('/') || Path::new(path).exists() {
        return Ok(path.to_owned());
    }
    let mut cur = PathBuf::from("/");
    for part in path.split('/').filter(|p| !p.is_empty()) {
        let mut next = cur.join(part);
        if !next.exists() && cur.is_dir() {
            let lower = part.to_lowercase();
            let names = list_names(&cur).map_err(|_| ())?;
            if let Some(found) = names.into_iter().find(|n| n.to_lowercase() == lower) {
                next = cur.join(found);
            }
        }
        cur = next;
    }
    Ok(cur.to_string_lossy().into_owned())
}

/// Env without the keys that pick a prefix or a Proton: the entry's own
/// fields do that, a leftover key would point the game elsewhere.
pub(crate) fn clean_env(env: BTreeMap<String, String>) -> BTreeMap<String, String> {
    env.into_iter()
        .filter(|(k, _)| {
            !matches!(k.as_str(), "WINEPREFIX" | "PROTONPATH") && !k.starts_with("STEAM_COMPAT_")
        })
        .collect()
}

/// `value` with `~` and the placeholders resolved; as written when the
/// home is unknown (the row then names a path that does not exist).
pub(crate) fn expand(roots: &Roots, value: &str) -> String {
    roots.expand(value).unwrap_or_else(|_| value.to_owned())
}

/// `~/rel` for a path inside the host home, else the path.
pub(crate) fn home_relative(roots: &Roots, path: &Path) -> String {
    if let Some(home) = &roots.host_home
        && let Ok(rel) = path.strip_prefix(home)
    {
        return format!("~/{}", rel.display());
    }
    path.to_string_lossy().into_owned()
}

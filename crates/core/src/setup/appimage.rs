//! The AppImage's place: `~/Applications` (a convention of AppImage
//! launchers, not an XDG folder), and the move there.
//!
//! A done move is kept in `state/appimage-moved.json`: the path the file
//! left, the path it lies at now and the identity (device, inode, size,
//! mtime) of the file at the old path when it moved. The running program
//! keeps the path it was started from in `paths.appimage`; [`current`]
//! follows the record from there, so unit, entries and settings name the
//! placed file without a restart. Without it the service would write the
//! removed path into the unit, silently.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::api::{AppImagePlaced, AppImageState, PlaceLeft};
use serde::{Deserialize, Serialize};

use super::{desktop, unit};
use crate::error::{Error, Result};
use crate::fsx;
use crate::paths::Paths;
use crate::run::Ctx;

const MOVED: &str = "appimage-moved.json";

/// `~/Applications`; None without a home.
pub fn applications_dir(paths: &Paths) -> Option<PathBuf> {
    Some(paths.home.as_ref()?.join("Applications"))
}

/// A file as the move saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
}

impl Identity {
    fn of(meta: &fs::Metadata) -> Identity {
        Identity {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        }
    }
}

/// A done move: the file at `from` (then `was`) lies at `to`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Moved {
    from: PathBuf,
    to: PathBuf,
    was: Identity,
}

/// The AppImage this install starts from now: the file it was started
/// from, or where a recorded move put that file. The record is followed
/// only for the path this program was started from, only to a plain file,
/// and only while the old path is gone or still holds the file that moved
/// (a source that could not be removed, or the target itself under another
/// name): a new file downloaded to the old path is another program. An
/// unreadable record is not followed and not logged here (every settings
/// read asks): [`log_unreadable_move`] says it where a person acts.
pub(crate) fn current(paths: &Paths) -> Option<PathBuf> {
    let started = paths.appimage.clone()?;
    Some(followed(paths, &started).unwrap_or(started))
}

fn followed(paths: &Paths, started: &Path) -> Option<PathBuf> {
    let moved = fsx::read_json_strict::<Moved>(&paths.state_dir().join(MOVED)).ok()??;
    if moved.from != started || !fs::symlink_metadata(&moved.to).is_ok_and(|m| m.is_file()) {
        return None;
    }
    match fs::metadata(&moved.from) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(moved.to),
        Ok(meta) if Identity::of(&meta) == moved.was => Some(moved.to),
        _ => None,
    }
}

/// Logs a record of the move that cannot be read: [`current`] does not
/// follow it then, so unit and entries name the path the program was
/// started from. Called by the move and by the doctor's entry check.
pub(crate) fn log_unreadable_move(paths: &Paths) {
    if let Err(e) = fsx::read_json_strict::<Moved>(&paths.state_dir().join(MOVED)) {
        log::warn!("the record of the AppImage move is unreadable, not followed: {e}");
    }
}

/// Whether this program runs from an AppImage, and whether that file lies
/// in `~/Applications` (compared resolved). A recorded move counts
/// ([`current`]).
pub fn appimage_state(ctx: &Ctx) -> AppImageState {
    let Some(file) = current(&ctx.paths) else {
        return AppImageState::None;
    };
    let placed = applications_dir(&ctx.paths)
        .and_then(|dir| fs::canonicalize(dir).ok())
        .zip(file.parent().and_then(|p| fs::canonicalize(p).ok()))
        .is_some_and(|(dir, parent)| dir == parent);
    if placed {
        AppImageState::Placed
    } else {
        AppImageState::Outside
    }
}

/// How the file came to lie at the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Put {
    /// Renamed: the old path is gone.
    Renamed,
    /// Copied, or a copy with the same bytes was there from an earlier
    /// try: the old path still holds the source, which goes last.
    Copied,
    /// The target is the source itself (same device and inode): nothing
    /// is removed, the old path may be the only way to the file.
    Same,
}

/// The file [`move_appimage`] would move: `Code::NotFound` when the program
/// runs from no AppImage, `Code::NothingToFix` when it lies in
/// `~/Applications` already.
pub fn movable(ctx: &Ctx) -> Result<PathBuf> {
    let source = current(&ctx.paths)
        .filter(|p| p.is_file())
        .ok_or_else(|| Error::new(Code::NotFound, "this program does not run from an AppImage"))?;
    if appimage_state(ctx) == AppImageState::Placed {
        return Err(Error::new(
            Code::NothingToFix,
            "the AppImage lies in ~/Applications",
        ));
    }
    Ok(source)
}

/// Moves the AppImage this program runs from into `~/Applications` under
/// its name, mode kept, records the move, then points the unit, the
/// autostart entry and the menu entry at it, in that order (the unit when
/// it exists, an entry when it starts the source or a file that is gone,
/// `desktop::repoint`), and removes the source last: a failed step before
/// leaves a source that still starts. A rename leaves no source; the
/// source itself at the target (same device and inode) is kept. Before a
/// copied source goes, the copy must still be the file the move left
/// (device, inode, length): a copy deleted or replaced during the unit
/// write or the repoint would leave no file of the program, silently.
/// Every error means nothing changed: `Code::NotFound` without an
/// AppImage, `Code::NothingToFix` when it is placed, `Code::TargetExists`
/// for a link, a non-file or another file of the name (a plain file with
/// the same bytes is the finished copy of an earlier try),
/// `Code::MoveFailed` when the file could not be put in place, or when
/// the copy changed before the source went (the unit and the entries are
/// pointed back, [`copy_changed`]). Across file systems the copy goes to
/// a temp file beside the target first: a cut copy under the real name
/// would be an AppImage that starts nothing. The running program keeps
/// its mount. Once the file is in place the answer is a success, and
/// `left` names the steps that could not be finished.
pub fn move_appimage(ctx: &Ctx) -> Result<AppImagePlaced> {
    log_unreadable_move(&ctx.paths);
    let source = movable(ctx)?;
    let dir = applications_dir(&ctx.paths)
        .ok_or_else(|| Error::new(Code::NotFound, "no home directory for ~/Applications"))?;
    let name = source
        .file_name()
        .ok_or_else(|| Error::new(Code::NotFound, "the AppImage has no file name"))?;
    let dest = dir.join(name);
    let was = fs::metadata(&source)
        .map(|m| Identity::of(&m))
        .map_err(|e| moved_failed(&source, &e))?;
    // Held until the source is gone or kept: a takeover in between would
    // write the unit and the entries of one path over the other's.
    let _files = super::files_lock(ctx)?;
    let put = put_in_place(&source, &dest)?;
    let placed = Placed::at(&dest);
    record(ctx, &source, &dest, was);
    let mut left = Vec::new();
    // The tray mark of a unit that now names the target.
    let mut unit_moved = None;
    if let Ok(Some(installed)) = unit::read(&ctx.paths) {
        match unit::write(ctx, &dest, installed.tray) {
            Ok(_) => unit_moved = Some(installed.tray),
            Err(e) => {
                log::warn!("the unit still names the old AppImage: {e}");
                left.push(PlaceLeft::Unit);
            }
        }
    }
    let (autostart, menu) = desktop::repoint(ctx, &source, &dest);
    if !autostart {
        left.push(PlaceLeft::Autostart);
    }
    if !menu {
        left.push(PlaceLeft::Menu);
    }
    if put == Put::Copied {
        if placed.is_none() || Placed::at(&dest) != placed {
            return Err(copy_changed(ctx, &source, &dest, unit_moved));
        }
        if fs::remove_file(&source).is_err() && source.exists() {
            left.push(PlaceLeft::Source);
        }
    }
    Ok(AppImagePlaced {
        path: dest.to_string_lossy().into_owned(),
        left,
    })
}

/// The file at a path as the move left it, by device, inode and length;
/// None when no plain file is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placed {
    dev: u64,
    ino: u64,
    len: u64,
}

impl Placed {
    fn at(path: &Path) -> Option<Placed> {
        let meta = fs::symlink_metadata(path)
            .ok()
            .filter(fs::Metadata::is_file)?;
        Some(Placed {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
        })
    }
}

/// The copy at `dest` changed or went before `source` was removed: the
/// source stays, the record of the move goes, and the unit (when `unit`
/// holds the tray mark it was rewritten with) and the entries name the
/// source again. `Code::MoveFailed`, its detail naming what could not be
/// pointed back.
fn copy_changed(ctx: &Ctx, source: &Path, dest: &Path, unit: Option<bool>) -> Error {
    let mut still = Vec::new();
    match fs::remove_file(ctx.paths.state_dir().join(MOVED)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            log::warn!("the record of the AppImage move stays: {e}");
            still.push("the record of the move");
        }
    }
    if let Some(tray) = unit
        && let Err(e) = unit::write(ctx, source, tray)
    {
        log::warn!("the unit still names the changed copy: {e}");
        still.push("the unit");
    }
    let (autostart, menu) = desktop::repoint(ctx, dest, source);
    if !autostart {
        still.push("the autostart entry");
    }
    if !menu {
        still.push("the menu entry");
    }
    let mut detail = format!(
        "{} changed before {} was removed; the old file stays",
        dest.display(),
        source.display()
    );
    if !still.is_empty() {
        detail = format!(
            "{detail}; {} still name {}",
            still.join(", "),
            dest.display()
        );
    }
    Error::new(Code::MoveFailed, detail)
}

/// Keeps the done move for [`current`]. A failure is logged: the file is
/// in place, and the running program then names the old path until it
/// restarts from the new one.
fn record(ctx: &Ctx, from: &Path, to: &Path, was: Identity) {
    let moved = Moved {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
        was,
    };
    let written = serde_json::to_vec(&moved)
        .map_err(|e| Error::new(Code::Internal, e.to_string()))
        .and_then(|bytes| fsx::write_atomic(&ctx.paths.state_dir().join(MOVED), &bytes));
    if let Err(e) = written {
        log::warn!(
            "the AppImage move is not recorded, the service names the old path until it restarts: {e}"
        );
    }
}

/// `source` at `dest`: a rename, or across file systems an atomic copy.
/// What lies at `dest` already: a plain file that is `source` itself is
/// [`Put::Same`], one with the same bytes the finished copy of an earlier
/// try; a link (whatever it points to, the source too) or another file is
/// `Code::TargetExists`.
fn put_in_place(source: &Path, dest: &Path) -> Result<Put> {
    match fs::symlink_metadata(dest) {
        Ok(there) if there.is_file() => {
            let own = fs::metadata(source).map_err(|e| moved_failed(source, &e))?;
            if own.dev() == there.dev() && own.ino() == there.ino() {
                return Ok(Put::Same);
            }
            return if same_bytes(source, dest)? {
                Ok(Put::Copied)
            } else {
                Err(target_exists(dest, "exists with other content"))
            };
        }
        Ok(_) => return Err(target_exists(dest, "exists and is no plain file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(moved_failed(dest, &e)),
    }
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).map_err(|e| moved_failed(dir, &e))?;
    }
    match fs::rename(source, dest) {
        Ok(()) => Ok(Put::Renamed),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => fsx::copy_file_atomic(source, dest)
            .map(|()| Put::Copied)
            .map_err(|e| Error::new(Code::MoveFailed, e.detail)),
        Err(e) => Err(moved_failed(dest, &e)),
    }
}

fn target_exists(dest: &Path, what: &str) -> Error {
    Error::new(Code::TargetExists, format!("{} {what}", dest.display()))
}

fn moved_failed(path: &Path, e: &io::Error) -> Error {
    Error::new(
        Code::MoveFailed,
        format!("the AppImage cannot be put at {}: {e}", path.display()),
    )
}

/// Whether `b` is a file with the bytes of `a` ([`fsx::same_bytes`]). A
/// read error names `b`, where the AppImage cannot be put.
fn same_bytes(a: &Path, b: &Path) -> Result<bool> {
    let open = |p: &Path| fs::File::open(p).map_err(|e| moved_failed(p, &e));
    let (mut fa, mut fb) = (open(a)?, open(b)?);
    let (ma, mb) = (
        fa.metadata().map_err(|e| moved_failed(a, &e))?,
        fb.metadata().map_err(|e| moved_failed(b, &e))?,
    );
    if !mb.is_file() || ma.len() != mb.len() {
        return Ok(false);
    }
    fsx::same_bytes(&mut fa, &mut fb).map_err(|e| moved_failed(b, &e))
}

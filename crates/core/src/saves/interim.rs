//! The interim sync (F-SAV-05): a game whose start program returned while a
//! process of it lives on (a launcher, a crash reporter) gets its saves to
//! the host before that process ends.
//!
//! It only runs ahead. The running marker stays, and the post at the end of
//! the last process, or at the session stop, still runs and decides
//! (R-SAV-13, R-SAV-15, R-SAV-16). So whatever is not plainly safe is left
//! to that post ([`Interim::Waits`]):
//!
//! - The runner lives, its tree is not on record, or a process of the game
//!   cannot be read ([`liveness::left_behind`]).
//! - Something below a save folder changed in the last [`QUIET`], told by
//!   `ctime`, which no program sets back.
//! - A file below a save folder is open for writing, by whatever process
//!   ([`open_for_writing`]): a save written in parts looks quiet between
//!   two of them.
//! - A pair does not read, is in conflict, or its host side changed: a
//!   conflict is the post's to record, from the last state of the game.
//! - The game's save lock is held: another session plays it.
//!
//! The host gets a copy made in the vault, and only while the session side
//! still reads as that copy once it is complete. A mirror of the side itself
//! puts a half-written save on the host when the game writes meanwhile.
//!
//! An interim sync that failed or was cut off is the last one of its run:
//! the marker says so from before the first copy until all of them are
//! through. Each further try would add a snapshot, and the next post would
//! prune the older ones for them, silently.
//!
//! Code in a session cannot see a desktop game (R-SAV-17). The host asks for
//! an interim sync, after it looked (`session::interim`); the watcher never
//! starts one.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use podstage_proto::api::Side;
use podstage_proto::session_files::VaultStateFile;
use podstage_proto::{Code, GameId, Sid};

use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind, Opened, failpoint};
use crate::prefix::lock::{self, Held, Holder};
use crate::run::Ctx;
use crate::sys::open_for_writing;

use super::decide::{self, Seen};
use super::run::Run;
use super::text::{iso_utc, log_stamp, unix_f64, unix_secs_i64};
use super::tree::{self, same};
use super::vault::{Vault, VaultGuard};
use super::{liveness, plan, reconcile};

/// How long nothing below the save folders may have changed.
pub const QUIET: Duration = Duration::from_secs(60);

/// The phase its log lines carry.
const PHASE: &str = "interim";
/// The folder of the copies in the vault, one per pair, gone when the run
/// ends; what a cut-off run left is removed by the next one.
const STAGE: &str = "interim";
/// The marker's fingerprint while a run is under way and after one that
/// failed. It is no digest of a side, so the watcher's post is tried.
const UNFINISHED: &str = "interim";

/// Why an interim sync leaves the saves to the post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The game is not known to have returned, or a process that may be of
    /// it cannot be read.
    Game,
    /// An interim sync of this run did not finish.
    Unfinished,
    /// A save folder is missing or does not read.
    Unread,
    /// Something below a save folder changed within [`QUIET`].
    Changed,
    /// A pair is in conflict or has no agreed state, or its host side
    /// changed.
    Pair,
    /// A save file is open for writing, or that cannot be told.
    Writer,
    /// A save folder changed while it was copied.
    Moved,
    /// Another session plays the game.
    Elsewhere,
}

/// What an interim sync did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interim {
    /// The host holds the session's saves; the log lines.
    Synced(Vec<String>),
    /// No game runs, or nothing changed since the last sync.
    Nothing,
    /// Left to the post. Both sides and the vault are as they were.
    Waits(Why),
}

/// The argument list of [`inside`] for the vaults `vaults`.
pub fn argv(vaults: &[PathBuf]) -> Vec<String> {
    vec![
        reconcile::SESSION_BIN.to_owned(),
        "saves".into(),
        "interim".into(),
        reconcile::join(vaults, ":"),
    ]
}

/// `podstage saves interim` in the session: [`sync`] of each of `roots`,
/// which [`reconcile::anchored`] checks against `bound`; the save lock of a
/// vault's game is taken in the folder `locks`, its record written for
/// `session` into `records`. The log lines. A vault that fails does not keep
/// the others from their turn; the error then names it.
pub fn inside(
    ctx: &Ctx,
    bound: &[PathBuf],
    roots: &[PathBuf],
    (locks, records): (&Path, &Path),
    session: &Sid,
) -> Result<Vec<String>> {
    reconcile::anchored(bound, roots)?;
    let mut lines = Vec::new();
    let mut failed = Vec::new();
    for dir in reconcile::vaults(roots) {
        let game = dir.file_name().and_then(OsStr::to_str);
        let done = GameId::parse(game.unwrap_or_default())
            .map_err(|_| Error::new(Code::Invalid, "its name is no game"))
            .and_then(|game| {
                let lock = locks.join(plan::save_lock_name(&game));
                let holder = Holder {
                    game: game.to_string(),
                    session: session.to_string(),
                    records: records.to_path_buf(),
                    since: iso_utc(unix_secs_i64(ctx.clock.now()), "+0000"),
                };
                let take = || lock::hold(ctx, &lock, &holder, Duration::ZERO);
                sync(ctx, &Vault::open(&dir)?, &take)
            });
        match done {
            Ok(Interim::Synced(said)) => lines.extend(said),
            Ok(Interim::Nothing | Interim::Waits(_)) => {}
            Err(e) => failed.push(format!("{}: {}", dir.display(), e.detail)),
        }
    }
    match failed.is_empty() {
        true => Ok(lines),
        false => Err(Error::new(Code::Internal, failed.join("; "))),
    }
}

/// The interim sync of `vault` (module doc), under its lock. `lock` takes
/// the game's save lock without waiting, held until the host is written; its
/// `Code::LockBusy` waits. An error after the first copy leaves the marker
/// unfinished and a line in the vault's log.
pub fn sync(ctx: &Ctx, vault: &Vault, lock: &dyn Fn() -> Result<Held>) -> Result<Interim> {
    let guard = vault.lock(ctx)?;
    let before = vault.state()?;
    let Some(marker) = &before.running else {
        return Ok(Interim::Nothing);
    };
    if marker.failed_at.is_some() {
        return Ok(Interim::Waits(Why::Unfinished));
    }
    if !liveness::left_behind(ctx.procs.as_ref(), marker) {
        return Ok(Interim::Waits(Why::Game));
    }
    let mut run = Run::new(ctx, &guard, PHASE)?;
    let Ok(entries) = entries(&run) else {
        return Ok(Interim::Waits(Why::Unread));
    };
    // A time past now is a clock that was set back: no quiet minute.
    let limit = ctx.clock.now().checked_sub(QUIET);
    if limit.is_none_or(|limit| entries.values().any(|changed| *changed > limit)) {
        return Ok(Interim::Waits(Why::Changed));
    }
    let Some(due) = due(&mut run)? else {
        return Ok(Interim::Waits(Why::Pair));
    };
    if due.is_empty() {
        return Ok(Interim::Nothing);
    }
    if !matches!(written(&run), Ok(false)) {
        return Ok(Interim::Waits(Why::Writer));
    }
    mark(ctx, &guard, &before)?;
    let done = copy(run, &entries, &due, lock);
    unstage(vault);
    match done {
        Ok(Copied::Synced(lines)) => Ok(Interim::Synced(lines)),
        Ok(Copied::Waits(why)) => {
            guard.write_state(&before)?;
            Ok(Interim::Waits(why))
        }
        Err(e) => {
            let stamp = log_stamp(unix_secs_i64(ctx.clock.now()));
            vault.append_log(&[format!(
                "{stamp} {PHASE} failed, left to the sync at the game's end: {}",
                e.detail
            )]);
            Err(e)
        }
    }
}

enum Copied {
    Synced(Vec<String>),
    Waits(Why),
}

/// Stages the session sides of `due`, then writes the host from the copies
/// if no entry changed since `before` was read.
fn copy(
    mut run: Run<'_>,
    before: &Entries,
    due: &[(usize, Seen)],
    lock: &dyn Fn() -> Result<Held>,
) -> Result<Copied> {
    let vault = run.guard.vault();
    // A file an earlier run left here would reach the host as a save.
    let stage = vault.path().join(STAGE);
    vault
        .folder()
        .remove_all(OsStr::new(STAGE))
        .map_err(|e| Error::io("remove", &stage, &e))?;
    let mut staged = Vec::new();
    for (idx, _) in due {
        let index = OsString::from(idx.to_string());
        let at = stage.join(&index);
        let side = side(Path::new(&run.pairs[*idx].sandbox))
            .map_err(|e| Error::io("open", Path::new(&run.pairs[*idx].sandbox), &e))?;
        let to = failpoint::step("stage folder")
            .and_then(|()| {
                vault
                    .folder()
                    .open_below(&[OsStr::new(STAGE), &index], true)
            })
            .map_err(|e| Error::io("create", &at, &e))?;
        tree::copy_tree(&side, &to).map_err(|e| Error::io("copy", &at, &e))?;
        staged.push((to, at));
    }
    failpoint::reached("save interim", vault.path());
    // Held no longer than the host is written: a start of the game in
    // another session waits a second for it, then runs without sync.
    let _held = match lock() {
        Ok(held) => held,
        Err(e) if e.code == Code::LockBusy => return Ok(Copied::Waits(Why::Elsewhere)),
        Err(e) => return Err(e),
    };
    if !entries(&run).is_ok_and(|now| now == *before) {
        return Ok(Copied::Waits(Why::Moved));
    }
    for ((idx, seen), (from, at)) in due.iter().zip(&staged) {
        let side = seen.s.clone().unwrap_or_default();
        let agreed =
            decide::push_from(&mut run, *idx, Side::Host, (from, at), &seen.outside, &side)?;
        decide::agree(&mut run, *idx, agreed);
        run.log(format!("pair {idx}: sandbox -> host"));
    }
    run.compared = true;
    run.finish().map(Copied::Synced)
}

/// The pairs whose session side changed, as compared; None when one of all
/// pairs is not the interim sync's to take: a save may span them.
fn due(run: &mut Run<'_>) -> Result<Option<Vec<(usize, Seen)>>> {
    let mut due = Vec::new();
    for idx in 0..run.pairs.len() {
        let Some(seen) = decide::seen(run, idx)? else {
            return Ok(None);
        };
        if seen.h.is_none() || seen.s.is_none() || seen.agreed.is_none() {
            return Ok(None);
        }
        if !same(seen.h.as_ref(), seen.agreed.as_ref()) {
            return Ok(None);
        }
        if !same(seen.s.as_ref(), seen.agreed.as_ref()) {
            due.push((idx, seen));
        }
    }
    Ok(Some(due))
}

/// Writes `before` with its marker unfinished.
fn mark(ctx: &Ctx, guard: &VaultGuard<'_>, before: &VaultStateFile) -> Result<()> {
    let mut state = before.clone();
    if let Some(m) = state.running.as_mut() {
        m.failed_at = Some(unix_f64(ctx.clock.now()));
        m.fingerprint = Some(UNFINISHED.to_owned());
    }
    guard.write_state(&state)
}

/// Removes the copies; what stays is removed by the next run.
fn unstage(vault: &Vault) {
    if let Err(e) = vault.folder().remove_all(OsStr::new(STAGE)) {
        log::warn!("{} is left: {e}", vault.path().join(STAGE).display());
    }
}

/// Every entry of both sides of every pair, the side folders included, with
/// the time it last changed.
type Entries = BTreeMap<PathBuf, SystemTime>;

fn entries(run: &Run<'_>) -> io::Result<Entries> {
    let mut out = Entries::new();
    for path in sides(run) {
        walk(&side(path)?, path, &mut |at, folder, name| {
            let changed = match name {
                None => folder.changed()?,
                Some(name) => folder.lstat(name)?.ok_or_else(gone)?.changed,
            };
            out.insert(at, changed);
            Ok(())
        })?;
    }
    Ok(out)
}

/// Whether a regular file of a side is open for writing.
fn written(run: &Run<'_>) -> io::Result<bool> {
    let mut found = false;
    for path in sides(run) {
        walk(&side(path)?, path, &mut |_, folder, name| {
            if let Some(name) = name
                && !found
                && let Opened::Regular(file, _) = folder.open_regular(name)?
            {
                found = open_for_writing(&file)?;
            }
            Ok(())
        })?;
    }
    Ok(found)
}

fn sides<'a>(run: &'a Run<'_>) -> impl Iterator<Item = &'a Path> {
    run.pairs
        .iter()
        .flat_map(|p| [Path::new(&p.host), Path::new(&p.sandbox)])
}

fn side(path: &Path) -> io::Result<Folder> {
    tree::open_side(path)?.ok_or_else(gone)
}

fn gone() -> io::Error {
    io::ErrorKind::NotFound.into()
}

/// What [`walk`] calls with a path, the folder that holds it and its name
/// there.
type Each<'a> = dyn FnMut(PathBuf, &Folder, Option<&OsStr>) -> io::Result<()> + 'a;

/// Calls `each` with the path of `folder` (name None) and of each entry
/// below it, links and special files included and none followed. An entry
/// that goes meanwhile is an error.
fn walk(folder: &Folder, at: &Path, each: &mut Each<'_>) -> io::Result<()> {
    each(at.to_path_buf(), folder, None)?;
    for name in folder.names()? {
        let path = at.join(&name);
        match folder.lstat(&name)?.ok_or_else(gone)?.kind {
            Kind::Dir => walk(&folder.open_dir(&name)?, &path, each)?,
            _ => each(path, folder, Some(&name))?,
        }
    }
    Ok(())
}

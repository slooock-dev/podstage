//! podstage updates itself (F-UPD-05), and comes back by itself when the
//! new version does not start (F-UPD-06). Only a press starts it: without
//! one there is no lookup, no timer, no unit and no file of it.
//!
//! The new AppImage is put beside the running one under its release name
//! and the running one stays where it is, so until the last step nothing
//! that starts podstage names anything else than before:
//!
//! 1. the job ([`install`]) of the running service fetches the release
//!    into a private folder beside its own file, verifies it (`release`),
//!    asks it for its version and puts it in place;
//! 2. it starts the watcher ([`watch`]), a transient user unit that runs
//!    the *running* AppImage, and ends once the watcher answers;
//! 3. the watcher stops the service, copies the config and the device store
//!    (`copies`), and starts the unit with the new file through a drop-in
//!    in the runtime folder, which a power cut takes with it. It holds the
//!    jobs lock until the end, so no job of the new version begins before
//!    that one is there to stay;
//! 4. once the new version answers, the unit itself names the new file.
//!    That one rename is the update. If it does not answer, the watcher
//!    takes the drop-in away, puts the copies back and starts the unit as
//!    it was. A disk that takes nothing holds up the tidying, never a
//!    start: the watcher stays until the change is over.
//!
//! So a start after a power cut runs the version the unit names: the old
//! one before step 4, the new one, which answered, after it. What a cut
//! left behind is tidied by [`settle`] at that start. The watcher is the
//! old version's own code and asks the new one for nothing but the version
//! in its hello.
//!
//! [`back`] is the same with the kept file of the version before.

mod copies;
mod job;
mod record;
mod watch;
mod words;

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::api::{UpdateInfo, UpdateState};

use self::record::Record;
use super::{Install, Starts, appimage, plain_path, release, unit};
use crate::error::{Error, Result};
use crate::locks::{self, FileGuard};
use crate::paths::Paths;
use crate::run::Ctx;
use crate::served;

pub use job::{back, back_check, install, install_check};
pub use watch::{ANSWER, Answers, WATCH_ARG, Watcher, reads, watch};
pub use words::{Block, Failure};

/// The version this program is.
const OWN: &str = env!("CARGO_PKG_VERSION");

/// Held by the watcher from its start to its end.
fn lock(ctx: &Ctx, wait: Duration) -> Result<FileGuard> {
    locks::file_lock(&ctx.paths.data_dir.join("runtime/update.lock"), wait)
}

/// Whether a watcher is at work; an error when that cannot be told.
fn watched(ctx: &Ctx) -> Result<bool> {
    match lock(ctx, Duration::ZERO) {
        Ok(_) => Ok(false),
        Err(e) if e.code == Code::Busy => Ok(true),
        Err(e) => Err(e),
    }
}

/// `Code::Busy` while a change of the version is under way.
fn idle(ctx: &Ctx) -> Result<()> {
    if Record::read(&ctx.paths)?.run.is_some() || watched(ctx)? {
        return Err(Error::new(
            Code::Busy,
            "a change of the version is under way",
        ));
    }
    Ok(())
}

/// The two paths lead to one file that is there.
fn same(a: &Path, b: &Path) -> bool {
    Install::at(a.to_path_buf()).starts(b) == Starts::This
}

/// Whether the unit names `file`, by whatever path.
fn unit_names(paths: &Paths, file: &Path) -> bool {
    let named = unit::read(paths).ok().flatten().and_then(|u| u.launcher);
    named.is_some_and(|n| same(file, &n))
}

/// This install as far as an update needs it: its AppImage, which the unit
/// names and this process runs in.
struct Place {
    file: PathBuf,
    folder: PathBuf,
}

/// Where the next version goes, or why it cannot be put there from here.
fn place(ctx: &Ctx) -> std::result::Result<Place, Block> {
    let file = appimage::current(&ctx.paths).ok_or(Block::NoAppimage)?;
    // Another copy's unit, or a `serve` started by hand beside it: a new
    // file would be started by nobody.
    let ours = unit::ours(&ctx.paths).unwrap_or(false);
    if !ours || ctx.paths.runtime_dir.is_none() || !served::runs_here(ctx, &file) {
        return Err(Block::OtherUnit);
    }
    let plain = std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file());
    let folder = file.parent().map(PathBuf::from).unwrap_or_default();
    let writable = rustix::fs::access(&folder, rustix::fs::Access::WRITE_OK).is_ok();
    // Everybody could swap the new file between its check and its start.
    let open = std::fs::metadata(&folder).is_ok_and(|m| m.mode() & 0o1002 == 0o002);
    if !plain || !writable || open || plain_path(&file).is_err() {
        return Err(Block::Folder);
    }
    Ok(Place { file, folder })
}

/// Fills in whether `info`'s release can be installed from here, and if not
/// why. `files` are the names of what the release holds.
pub(super) fn offer(ctx: &Ctx, files: &[String], info: &mut UpdateInfo) {
    if !info.newer {
        return;
    }
    let block = blocked(ctx, files, &info.latest).err();
    info.install = block.is_none();
    info.why = block.map(|b| b.sentence().to_owned());
}

fn blocked(ctx: &Ctx, files: &[String], latest: &str) -> std::result::Result<(), Block> {
    place(ctx)?;
    let asset = release::asset_name(latest);
    let there = |name: String| files.contains(&name);
    if !there(format!("{asset}.sha256")) || !there(asset) {
        return Err(Block::Incomplete);
    }
    let failed = Record::read(&ctx.paths).ok().and_then(|r| r.failed);
    match failed {
        Some(f) if f.version == latest && !f.why.again() => Err(Block::Failed),
        _ => Ok(()),
    }
}

/// A refusal of the job's start with its reason.
fn refuse(block: Block) -> Error {
    Error::new(Code::UpdateBlocked, block.sentence())
}

/// What Setup shows of an update under way, a kept version and one that
/// did not start; None when there is nothing. Reads one file.
pub fn state(paths: &Paths) -> Option<UpdateState> {
    match Record::read(paths) {
        Ok(record) => record.to_api(),
        Err(e) => {
            log::warn!("what is known of updates is not read: {e}");
            None
        }
    }
}

/// The look of a starting service, before it reads its config: a change of
/// the version that no watcher finishes any more is finished if the unit
/// names the other version, which then answered once, and else undone. With
/// nothing under way it reads one file, which is not there before the first
/// update. A watcher at work is left alone.
pub fn settle(ctx: &Ctx) {
    let record = match Record::read(&ctx.paths) {
        Ok(record) => record,
        Err(e) => return log::warn!("what is known of updates is not read: {e}"),
    };
    let Some(run) = record.run.clone() else {
        return;
    };
    let Ok(_lock) = lock(ctx, Duration::ZERO) else {
        return;
    };
    let own = appimage::current(&ctx.paths);
    let started = own.is_some_and(|own| same(&own, &run.to.file));
    match (started, unit_names(&ctx.paths, &run.to.file)) {
        (true, true) => {
            if let Err(e) = watch::finish(ctx, &record, &run) {
                log::error!("what the change to {} left stays: {e}", run.to.version);
            }
        }
        // The drop-in started it and the watcher is gone: the next start of
        // the user manager runs the version the unit names. Or a copy
        // started by hand beside it: the unit's own process finishes.
        (true, false) | (false, true) => {}
        (false, false) => {
            let why = run.why.unwrap_or(Failure::Interrupted);
            log::warn!("the change to version {} was cut short", run.to.version);
            if let Err(e) = watch::undo(ctx, &record, &run, why) {
                log::error!("what version {} left is not undone: {e}", run.to.version);
            }
        }
    }
}

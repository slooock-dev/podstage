//! The watcher (F-UPD-06): the running version's own file, started as a
//! transient unit, puts the other version in the service's place and comes
//! back if it does not answer. It runs no code of the other version and
//! reads nothing that version writes. Killed, it is started again and goes
//! on where it was: every step can be repeated.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use podstage_proto::Code;

use super::record::{Record, Run, Stage};
use super::words::Failure;
use super::{copies, job, lock, unit_names};
use crate::auth;
use crate::config;
use crate::error::{Error, Result};
use crate::fsx::{self, failpoint};
use crate::locks::{self, FileGuard, JobsHold};
use crate::paths::Paths;
use crate::podman::renew;
use crate::run::Ctx;
use crate::setup::{desktop, files_lock, plain_path, systemctl, systemctl_within, unit};

/// The command of the program that runs [`watch`].
pub const WATCH_ARG: &str = "update-watch";

/// How long the other version has until it answers.
pub const ANSWER: Duration = Duration::from_secs(120);
/// It has to answer a second time this much later: a service that crashes
/// after its first answer starts again and again and answers each time.
pub const STAYS: Duration = Duration::from_secs(5);
/// Between two questions.
const PAUSE: Duration = Duration::from_secs(1);
/// The page that asked reads the end of its job before the service stops.
const ANSWERED: Duration = Duration::from_secs(2);
/// How long the jobs of the service are waited for, that of the update
/// among them.
const JOBS: Duration = Duration::from_secs(60);
/// Between two tries of a change that the disk, or the user manager, holds
/// up.
const AGAIN: Duration = Duration::from_secs(30);
/// What a stop may take: the unit's own limit and some.
const STOP: Duration = Duration::from_secs(120);

/// Asks the service on the local socket for its version; None without an
/// answer.
pub type Answers<'a> = &'a dyn Fn() -> Option<String>;

/// Whether this version can read the settings and the devices that lie
/// here, which another version may have written.
pub fn reads(ctx: &Ctx) -> Result<()> {
    config::load(ctx)?;
    auth::readable(ctx)
}

/// Carries out the change of the version the job recorded, and does not
/// give up: a disk that takes nothing holds it up until it does.
pub fn watch(ctx: &Ctx, answers: Answers) -> Result<()> {
    let mut watcher = Watcher::new(ctx)?;
    let mut said = String::new();
    while let Err(e) = watcher.go(answers) {
        let why = e.to_string();
        if why != said {
            log::error!("the change of the version is held up, and tried again: {why}");
            said = why;
        }
        ctx.clock.sleep(AGAIN);
    }
    Ok(())
}

/// What is left of a change, known here even when it cannot be recorded.
#[derive(Debug, Clone, Copy)]
enum Left {
    /// What the record says.
    Change,
    /// The other version is there to stay: [`finish`].
    Finish,
    /// The version before runs as it was: [`undone`].
    Undone(Failure),
}

/// A change under way. As far as the user manager lets it, a version runs
/// whenever [`Watcher::go`] returns: an error says that the change is not
/// over.
pub struct Watcher<'a> {
    ctx: &'a Ctx,
    record: Record,
    left: Left,
    /// The version before runs on what the other one left in config and
    /// device store, for want of room to put them back.
    spoiled: bool,
    /// Held until the change is over: a start of the service leaves it to
    /// this one.
    _lock: FileGuard,
}

impl<'a> Watcher<'a> {
    pub fn new(ctx: &'a Ctx) -> Result<Watcher<'a>> {
        let lock = lock(ctx, Duration::from_secs(10))?;
        Ok(Watcher {
            ctx,
            record: Record::read(&ctx.paths)?,
            left: Left::Change,
            spoiled: false,
            _lock: lock,
        })
    }

    /// One try. After an error the next goes on where this one came to, and
    /// leaves a service that runs alone unless it has something for it.
    pub fn go(&mut self, answers: Answers) -> Result<()> {
        let ctx = self.ctx;
        let Some(run) = self.record.run.clone() else {
            return Ok(());
        };
        match self.left {
            Left::Change if unit_names(&ctx.paths, &run.to.file) => return self.finish(&run),
            Left::Change => {}
            Left::Finish => return self.finish(&run),
            Left::Undone(why) => return self.undone(&run, why),
        }
        // Held to the end: no job begins that the next stop would cut.
        let hold = hold_jobs(ctx, run.stage);
        match run.stage {
            Stage::Preparing => {
                let quiet = match &hold {
                    Some(_) => renew::quiet(ctx),
                    None => Err(Error::new(Code::Busy, "a job of the service runs")),
                };
                if let Err(e) = quiet {
                    log::warn!("version {} is not started: {e}", run.to.version);
                    return self.undone(&run, Failure::InUse);
                }
                ctx.clock.sleep(ANSWERED);
                // What starts is what the job checked.
                if !run.to.holds() {
                    log::error!("{} changed since it was checked", run.to.file.display());
                    return self.undone(&run, Failure::NotStarted);
                }
                if let Err(why) = self.leave() {
                    log::error!("version {} is not started: {why}", run.to.version);
                    // Nothing has changed yet, and it says nothing about the
                    // version.
                    self.at(Stage::Restored, Some(Failure::Interrupted));
                    return self.run_before(&run, Failure::Interrupted);
                }
            }
            // They go once the version before runs again: only the record
            // could not be written then.
            Stage::Switched if !copies::there(ctx) => {
                return self.roll_back(&run, Failure::Interrupted);
            }
            Stage::Switched => {}
            Stage::Back if self.spoiled && hold.is_none() => {
                return Err(Error::new(Code::Busy, "a job of the service runs"));
            }
            Stage::Back => return self.roll_back(&run, run.why.unwrap_or(Failure::NoAnswer)),
            Stage::Restored => {
                return self.run_before(&run, run.why.unwrap_or(Failure::NoAnswer));
            }
        }
        if let Err(why) = start_other(ctx, &run) {
            log::error!("version {} does not start: {why}", run.to.version);
            return self.roll_back(&run, Failure::NotStarted);
        }
        if !answered(ctx, &run.to.version, answers) {
            log::error!("version {} gave no answer", run.to.version);
            return self.roll_back(&run, Failure::NoAnswer);
        }
        // The change itself: one rename. From here a start runs the new
        // file, also when the sync after the rename failed.
        let changed = files_lock(ctx).and_then(|_files| unit::point_at(ctx, &run.to.file));
        if let Err(e) = changed {
            if !unit_names(&ctx.paths, &run.to.file) {
                log::error!("the unit does not name version {}: {e}", run.to.version);
                return self.roll_back(&run, Failure::Interrupted);
            }
            log::warn!("{e}");
        }
        log::info!("version {} answers and stays", run.to.version);
        self.finish(&run)
    }

    fn finish(&mut self, run: &Run) -> Result<()> {
        self.left = Left::Finish;
        self.record = finish(self.ctx, &self.record, run)?;
        Ok(())
    }

    fn undone(&mut self, run: &Run, why: Failure) -> Result<()> {
        self.left = Left::Undone(why);
        self.record = undone(self.ctx, &self.record, run, why)?;
        Ok(())
    }

    /// The change is at `stage`. A record that cannot be written stops no
    /// way back: after a cut the one on the disk leads to the same version.
    fn at(&mut self, stage: Stage, why: Option<Failure>) {
        if let Err(e) = self.record.at(self.ctx, stage, why) {
            log::warn!("how far the change of the version is is not recorded: {e}");
        }
    }

    /// Stops the service and copies what the other version may change. The
    /// copies are complete before the record says so.
    fn leave(&mut self) -> std::result::Result<(), String> {
        let ctx = self.ctx;
        systemctl_within(ctx, &["stop", &ctx.paths.unit_name()], STOP)?;
        copies::take(ctx).map_err(|e| e.detail)?;
        let at = self.record.at(ctx, Stage::Switched, None);
        at.map_err(|e| e.detail)
    }

    /// The version before, as it was: stops the other one, puts config,
    /// devices and unit back, and starts it.
    fn roll_back(&mut self, run: &Run, why: Failure) -> Result<()> {
        let ctx = self.ctx;
        self.at(Stage::Back, Some(why));
        if self.spoiled {
            // Still no room: the service that runs is left alone.
            copies::put_back(ctx)?;
        }
        if let Err(e) = systemctl_within(ctx, &["stop", &ctx.paths.unit_name()], STOP) {
            log::warn!("{e}");
        }
        let put_back = copies::put_back(ctx);
        // While it is there a start runs the other version: then none is
        // made.
        take_drop_in(&ctx.paths)?;
        if let Err(e) = put_back {
            // Started all the same: a service that says what it cannot read
            // is more than none.
            self.spoiled = restart(ctx).is_ok();
            return Err(e);
        }
        self.at(Stage::Restored, Some(why));
        self.run_before(run, why)
    }

    /// Starts the version before, with everything as it was.
    fn run_before(&mut self, run: &Run, why: Failure) -> Result<()> {
        restart(self.ctx).map_err(|e| Error::new(Code::UnitFailed, e))?;
        log::warn!("version {} runs again", run.from.version);
        self.undone(run, why)
    }
}

/// The jobs lock, once no job runs. A watcher that was started again takes
/// it if it is free: the jobs that run now are the other version's.
fn hold_jobs(ctx: &Ctx, stage: Stage) -> Option<JobsHold> {
    let wait = match stage {
        Stage::Preparing => JOBS,
        _ => Duration::ZERO,
    };
    let end = ctx.clock.monotonic() + wait;
    loop {
        match locks::jobs_hold(ctx) {
            Ok(Some(hold)) => return Some(hold),
            Ok(None) if ctx.clock.monotonic() < end => ctx.clock.sleep(PAUSE),
            Ok(None) => return None,
            Err(e) => {
                log::warn!("the jobs are not held: {e}");
                return None;
            }
        }
    }
}

/// The drop-in that has the unit start the other version. In the runtime
/// folder: a power cut takes it away, and the unit starts as it was.
fn drop_in(paths: &Paths) -> Option<PathBuf> {
    let folder = paths.runtime_dir.as_ref()?.join("systemd/user");
    let unit = format!("{}.d", paths.unit_name());
    Some(folder.join(unit).join("podstage-update.conf"))
}

fn start_other(ctx: &Ctx, run: &Run) -> std::result::Result<(), String> {
    let path = drop_in(&ctx.paths).ok_or("no runtime folder")?;
    let file = plain_path(&run.to.file).map_err(|e| e.detail)?;
    let text = format!("[Service]\nExecStart=\nExecStart=\"{file}\" serve\n");
    fsx::write_atomic(&path, text.as_bytes()).map_err(|e| e.detail)?;
    restart(ctx)
}

/// Starts what the unit says now, in place of whatever runs.
fn restart(ctx: &Ctx) -> std::result::Result<(), String> {
    let unit = ctx.paths.unit_name();
    systemctl(ctx, &["daemon-reload"])?;
    // Nothing to reset is no failure: the start limit only must not count
    // the starts of the other version.
    let _ = systemctl(ctx, &["reset-failed", &unit]);
    systemctl_within(ctx, &["restart", &unit], STOP)
}

/// Whether the service answers as `version`, and still does [`STAYS`]
/// later, within [`ANSWER`].
fn answered(ctx: &Ctx, version: &str, answers: Answers) -> bool {
    let end = ctx.clock.monotonic() + ANSWER;
    let right = || answers().is_some_and(|v| v == version);
    while ctx.clock.monotonic() < end {
        if right() {
            ctx.clock.sleep(STAYS);
            if right() {
                return true;
            }
        }
        ctx.clock.sleep(PAUSE);
    }
    false
}

/// The unit names the other version's file: what is left is tidying, and a
/// failure of it is a line in the log. Returns what is recorded then.
pub(super) fn finish(ctx: &Ctx, record: &Record, run: &Run) -> Result<Record> {
    // First: until the rename is on the disk a power cut may bring back the
    // unit that names the other file, and that start needs file, copies and
    // record.
    unit::sync_folder(&ctx.paths)?;
    // An entry that never can be written holds up nothing. On a disk that
    // takes nothing the record fails too, and all of this is tried again.
    let moved = files_lock(ctx)
        .map(|_files| desktop::repoint(ctx, &run.from.file, &run.to.file))
        .is_ok_and(|(autostart, menu)| autostart && menu);
    if !moved {
        log::warn!("an entry still names {}", run.from.file.display());
    }
    // It names the same file as the unit by now.
    if let Err(e) = take_drop_in(&ctx.paths) {
        log::warn!("{e}");
    }
    if let Err(e) = systemctl(ctx, &["daemon-reload"]) {
        log::warn!("{e}");
    }
    let mut record = record.clone();
    let older = record.previous.replace(run.from.clone());
    record.run = None;
    record.failed = None;
    if !run.back
        && let Some(older) = older.filter(|o| o.file != run.to.file && o.file != run.from.file)
    {
        older.remove();
    }
    let mut record = close(ctx, record)?;
    if run.back {
        // The watcher is this file, and a killed one starts from it again:
        // it goes once the change is over, and is the kept one if it stays.
        run.from.remove();
        if !run.from.file.exists() {
            record.previous = None;
            if let Err(e) = record.write(ctx) {
                log::warn!("{} is still recorded: {e}", run.from.file.display());
            }
        }
    }
    Ok(record)
}

/// A change cut short whose version before runs already: puts back what the
/// other one may have changed.
pub(super) fn undo(ctx: &Ctx, record: &Record, run: &Run, why: Failure) -> Result<Record> {
    if matches!(run.stage, Stage::Switched | Stage::Back) {
        copies::put_back(ctx)?;
    }
    if take_drop_in(&ctx.paths)?
        && let Err(e) = systemctl(ctx, &["daemon-reload"])
    {
        log::warn!("{e}");
    }
    undone(ctx, record, run, why)
}

/// Nothing names the other version any more: its file goes, unless it is
/// the kept one. One the unit names after all, pointed there by hand
/// meanwhile, stays. Returns what is recorded then.
fn undone(ctx: &Ctx, record: &Record, run: &Run, why: Failure) -> Result<Record> {
    if !run.back && !unit_names(&ctx.paths, &run.to.file) {
        run.to.remove();
        job::clear_work(&run.from.file);
    }
    let mut record = record.clone();
    record.failed(why);
    close(ctx, record)
}

/// The last step of every way out. The copies are of no use by now and go
/// before the record: while that says a change is under way, a start comes
/// here again, and would put them back over what was changed since. One of
/// the two is enough for that, so the second is tried in any case.
fn close(ctx: &Ctx, record: Record) -> Result<Record> {
    let dropped = copies::drop_all(ctx);
    record.write(ctx)?;
    dropped?;
    Ok(record)
}

/// Removes the drop-in; true when there was one.
fn take_drop_in(paths: &Paths) -> Result<bool> {
    let Some(path) = drop_in(paths) else {
        return Ok(false);
    };
    match failpoint::step("remove drop-in").and_then(|()| fs::remove_file(&path)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Error::io("remove", &path, &e)),
    }
    if let Some(folder) = path.parent() {
        // Another drop-in of this unit keeps the folder.
        let _ = fs::remove_dir(folder);
    }
    Ok(true)
}

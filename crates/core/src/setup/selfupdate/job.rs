//! The service's part: everything up to the watcher's start, while the
//! running version goes on serving. Every failure here takes away what it
//! brought and leaves the install as it was.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::api::UpdateHandoff;

use super::record::{Build, Record, Run, Stage, sha256};
use super::{OWN, Place, WATCH_ARG, copies, idle, place, refuse, watch, watched};
use crate::error::{Error, Result};
use crate::fsx::{self, failpoint};
use crate::podman::renew;
use crate::run::{Cmd, Ctx, Outcome, Progress};
use crate::setup::{plain_path, release, service_env, systemctl, update};

/// The private folder of a download, beside the running AppImage: the
/// finished file is renamed from there, and nobody else reaches it before.
const WORK: &str = ".podstage-update";

/// A file's answer to `--version`; an AppImage mounts itself first.
const TRIAL: Duration = Duration::from_secs(60);
/// A busy executable (ETXTBSY: another thread forked while it was written)
/// is started again this often, this far apart.
const BUSY_TRIES: u32 = 10;
const BUSY_PAUSE: Duration = Duration::from_millis(200);

/// How long the watcher may take until it holds its lock.
const WATCHER: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(250);

/// What refuses a change of the version before its job starts.
fn check(ctx: &Ctx) -> Result<Place> {
    let place = place(ctx).map_err(refuse)?;
    idle(ctx)?;
    renew::quiet(ctx)?;
    Ok(place)
}

/// What the start of `setup.update_install` refuses before a job runs: an
/// install that cannot be replaced (`Code::UpdateBlocked`), a change under
/// way (`Code::Busy`), a session that runs or starts.
pub fn install_check(ctx: &Ctx) -> Result<()> {
    check(ctx).map(drop)
}

/// Fetches the release `version`, which the person confirmed and which must
/// be the latest one and newer than this, puts it beside the running file
/// and hands over to the watcher. Nothing of the download runs before its
/// checksum was right, and it gets its name only once it says to be that
/// version: an older release put up under a newer number does not.
pub fn install(ctx: &Ctx, version: &str, progress: &dyn Progress) -> Result<UpdateHandoff> {
    let Place { file, folder } = check(ctx)?;
    progress.step(crate::tr_key!("Looking at the release …"));
    let info = update::latest(ctx)?;
    if info.latest != version || !info.newer {
        return Err(Error::new(
            Code::UpdateFailed,
            format!("the latest release is {}, not {version}", info.latest),
        ));
    }
    if let Some(why) = info.why {
        return Err(Error::new(Code::UpdateBlocked, why));
    }
    let asset = release::asset_name(version);
    let to = Build {
        version: version.to_owned(),
        file: folder.join(&asset),
        sha256: String::new(),
    };
    plain_path(&to.file)?;
    begin(ctx, &file, to, false, |record| {
        let work = Work::new(&folder)?;
        progress.step(crate::tr_key!("Downloading the new version …"));
        let part = work.0.join(&asset);
        let sha = release::verified(ctx, version, &part, &work.0.join("side"))?;
        progress.step(crate::tr_key!("Checking the new version …"));
        runs(ctx, &part, version)?;
        // It would answer all the same, on this PC alone: then no device
        // could bring the version before back.
        if watch::reads(ctx).is_ok() && !reads(ctx, &part) {
            return Err(Error::new(
                Code::UpdateFailed,
                format!("version {version} cannot read the settings or the devices of this one"),
            ));
        }
        // Before the file: one without a record would stay after a power
        // cut, and be in the way of the next try.
        let to = record.known(ctx, sha)?;
        if fs::symlink_metadata(&to.file).is_ok() && !to.holds() {
            return Err(Error::new(
                Code::TargetExists,
                format!("{} exists with other content", to.file.display()),
            ));
        }
        put_in_place(&part, &to.file)
    })
}

/// What the start of `setup.update_back` refuses before a job runs.
pub fn back_check(ctx: &Ctx) -> Result<()> {
    check(ctx)?;
    kept(ctx).map(drop)
}

/// The kept version, whose file must be the one that was kept.
fn kept(ctx: &Ctx) -> Result<Build> {
    let previous = Record::read(&ctx.paths)?.previous;
    previous
        .filter(|b| b.version != OWN && b.holds())
        .ok_or_else(|| Error::new(Code::NotFound, "no version before this one is kept"))
}

/// Starts the version before again, from its kept file. Settings and
/// devices stay as they are now, so a device signed out since stays signed
/// out: a version that cannot read them is not started.
pub fn back(ctx: &Ctx, progress: &dyn Progress) -> Result<UpdateHandoff> {
    let Place { file, .. } = check(ctx)?;
    let to = kept(ctx)?;
    progress.step(crate::tr_key!("Checking the version before …"));
    runs(ctx, &to.file, &to.version)?;
    if !reads(ctx, &to.file) {
        return Err(Error::new(
            Code::ConfigInvalid,
            format!(
                "version {} cannot read the settings of this one",
                to.version
            ),
        ));
    }
    begin(ctx, &file, to, true, |_| Ok(()))
}

/// Whether the version in `file` can read the settings and devices that lie
/// here.
fn reads(ctx: &Ctx, file: &Path) -> bool {
    let cmd = Cmd::new(file).args([WATCH_ARG, "--reads"]).timeout(TRIAL);
    matches!(ctx.run.run(&cmd), Outcome::Ran { status: 0, .. })
}

/// Records the change from `file` to `to`, lets `bring` put the new file in
/// place and starts the watcher.
fn begin(
    ctx: &Ctx,
    file: &Path,
    to: Build,
    back: bool,
    bring: impl FnOnce(&mut Record) -> Result<()>,
) -> Result<UpdateHandoff> {
    // The file that runs is the watcher and the way back. One replaced
    // since the service started is neither.
    runs(ctx, file, OWN)?;
    let from = Build {
        version: OWN.to_owned(),
        file: file.to_path_buf(),
        sha256: sha256(file).map_err(|e| Error::io("read", file, &e))?,
    };
    // Copies of an earlier change would be put back as this one's.
    copies::drop_all(ctx)?;
    let version = to.version.clone();
    let mut record = Record::read(&ctx.paths)?;
    record.run = Some(Run {
        from,
        to,
        back,
        stage: Stage::Preparing,
        why: None,
    });
    record.write(ctx)?;
    let Err(e) = bring(&mut record).and_then(|()| start_watcher(ctx, file)) else {
        return Ok(UpdateHandoff { version });
    };
    if let Some(run) = record.run.take().filter(|run| !run.back) {
        run.to.remove();
    }
    if let Err(e) = record.write(ctx) {
        log::warn!("the change that did not begin stays recorded: {e}");
    }
    Err(e)
}

/// `part` under its real name, both the bytes and the name on the disk.
fn put_in_place(part: &Path, to: &Path) -> Result<()> {
    File::open(part)
        .and_then(|f| f.sync_all())
        .map_err(|e| Error::io("sync", part, &e))?;
    failpoint::step("rename")
        .and_then(|()| fs::rename(part, to))
        .map_err(|e| Error::io("rename", part, &e))?;
    let folder = to.parent().unwrap_or(Path::new("/"));
    fsx::sync_folder(folder).map_err(|e| Error::io("sync", folder, &e))
}

/// Starts the transient unit that runs `file`, the one that runs now, and
/// waits until it holds its lock: then the kept file starts, and the
/// service may be stopped. A killed watcher is started again, however often:
/// without one, a new version on trial would run until the next start of
/// the PC brings the old settings back. Only 203, its file is gone, ends
/// that: the unit would be in the way of the next update.
fn start_watcher(ctx: &Ctx, file: &Path) -> Result<()> {
    let unit = ctx.paths.update_unit_name();
    let mut cmd = Cmd::new("systemd-run").args([
        "--user",
        "--collect",
        "--quiet",
        &format!("--unit={unit}"),
        "--description=podstage changes its version",
        "--property=Type=exec",
        "--property=Restart=on-failure",
        "--property=RestartSec=30",
        "--property=RestartPreventExitStatus=203",
        "--property=StartLimitIntervalSec=0",
    ]);
    for (key, value) in service_env(&ctx.paths) {
        cmd = cmd.arg(format!("--setenv={key}={value}"));
    }
    let cmd = cmd
        .args(["--", plain_path(file)?, WATCH_ARG])
        .timeout(Duration::from_secs(30));
    let failed = |why: String| {
        Error::new(
            Code::HandoffFailed,
            format!("the watcher of the update did not start: {why}"),
        )
    };
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => {}
        Outcome::Ran { status, err, .. } => {
            return Err(failed(format!("exit {status}: {}", err.trim())));
        }
        Outcome::NoAnswer => {
            stop_watcher(ctx, &unit);
            return Err(failed("systemd-run gave no answer".to_owned()));
        }
        Outcome::NotFound => return Err(failed("systemd-run is not installed".to_owned())),
    }
    let end = ctx.clock.monotonic() + WATCHER;
    while !watched(ctx)? {
        if ctx.clock.monotonic() >= end {
            stop_watcher(ctx, &unit);
            return Err(failed("it gave no sign".to_owned()));
        }
        ctx.clock.sleep(LOOK);
    }
    Ok(())
}

/// Else it might wake up after the job took everything back.
fn stop_watcher(ctx: &Ctx, unit: &str) {
    if let Err(e) = systemctl(ctx, &["stop", &format!("{unit}.service")]) {
        log::warn!("{e}");
    }
}

/// The private work folder; removed with what a download leaves in it.
struct Work(PathBuf);

impl Work {
    fn new(folder: &Path) -> Result<Work> {
        let path = folder.join(WORK);
        clear(&path);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| Error::io("create", &path, &e))?;
        Ok(Work(path))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        clear(&self.0);
    }
}

/// Removes what a download beside `file` that a power cut ended left.
pub(super) fn clear_work(file: &Path) {
    if let Some(folder) = file.parent() {
        clear(&folder.join(WORK));
    }
}

/// Removes the plain files of the work folder and the folder. Nothing else
/// is made in it, so nothing else is removed.
fn clear(path: &Path) {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return;
    }
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_dir(path);
}

/// Makes `file` executable and has it say its version.
fn runs(ctx: &Ctx, file: &Path, version: &str) -> Result<()> {
    let bad = |why: String| Error::new(Code::UpdateFailed, why);
    if !fs::metadata(file).is_ok_and(|m| m.permissions().mode() & 0o111 == 0o111) {
        fs::set_permissions(file, fs::Permissions::from_mode(0o755))
            .map_err(|e| Error::io("chmod", file, &e))?;
    }
    let cmd = Cmd::new(file)
        .arg("--version")
        .timeout(TRIAL)
        .max_output(4096);
    let mut starts = 1;
    let (status, out) = loop {
        match ctx.run.run_started(&cmd) {
            Ok(Outcome::Ran { status, out, .. }) => break (status, out),
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy && starts < BUSY_TRIES => {
                starts += 1;
                ctx.clock.sleep(BUSY_PAUSE);
            }
            Ok(_) => return Err(bad(format!("version {version} does not run here"))),
            Err(e) => return Err(bad(format!("version {version} does not run here: {e}"))),
        }
    };
    if status == 0 && out.trim() == format!("podstage {version}") {
        return Ok(());
    }
    Err(bad(format!(
        "the file of version {version} says something else of itself (exit {status})"
    )))
}

//! What is known of updates from one start of the service to the next:
//! `state/update.json`, private, written by the job, the watcher and
//! [`settle`](super::settle). Absent until the first update, and with it
//! everything this module does at a start.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::api::{UpdateFailed, UpdateState};
use serde::{Deserialize, Serialize};

use super::OWN;
use super::words::Failure;
use crate::error::{Error, Result};
use crate::fsx::{self, failpoint};
use crate::paths::Paths;
use crate::run::Ctx;
use crate::setup::update;

/// One AppImage: what it says it is, where it lies and what is in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Build {
    pub version: String,
    pub file: PathBuf,
    /// In hex. A file that holds something else is not this build: it is
    /// neither run nor deleted.
    pub sha256: String,
}

impl Build {
    /// The file is there and holds this build.
    pub fn holds(&self) -> bool {
        sha256(&self.file).is_ok_and(|sum| sum == self.sha256)
    }

    /// Removes the file if it holds this build.
    pub fn remove(&self) {
        if self.holds()
            && let Err(e) = failpoint::step("remove").and_then(|()| fs::remove_file(&self.file))
        {
            log::warn!("{} stays: {e}", self.file.display());
        }
    }
}

/// The sha256 of the plain file at `path`, in hex; no link is followed.
pub(super) fn sha256(path: &Path) -> io::Result<String> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("no plain file"));
    }
    fsx::sha256(&mut fs::File::open(path)?).map(|sum| fsx::hex(&sum))
}

/// How far a change of the version is. A cut leaves the stage it happened
/// in, and each says what is to be undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    /// The job prepares it; the service runs on. A new file may lie there.
    Preparing,
    /// The watcher has it and the copies are complete: the other version
    /// was started, or is about to be.
    Switched,
    /// It did not work: the watcher puts everything back.
    Back,
    /// All is as it was, and the version before was started, or is about to
    /// be. The copies are not put back a second time: what it changes from
    /// here on counts.
    Restored,
}

/// A change of the version under way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Run {
    pub from: Build,
    pub to: Build,
    /// To the version before instead of to a new one: its file is the kept
    /// one and stays when it does not start.
    pub back: bool,
    pub stage: Stage,
    /// Why it is undone, from stage [`Stage::Back`] on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<Failure>,
}

/// A change that came to nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Failed {
    pub version: String,
    pub why: Failure,
    /// It was the way back.
    pub back: bool,
}

/// The file's content.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    /// The version before, whose file is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Build>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    /// The last change that did not work, until one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Failed>,
}

fn path(paths: &Paths) -> PathBuf {
    paths.state_dir().join("update.json")
}

impl Record {
    /// What is recorded; the empty record without a file. One that cannot
    /// be read is an error: read as empty, the next write would forget a
    /// change under way.
    pub fn read(paths: &Paths) -> Result<Record> {
        Ok(fsx::read_json_strict(&path(paths))?.unwrap_or_default())
    }

    /// Writes it, and survives a power cut once this returned.
    pub fn write(&self, ctx: &Ctx) -> Result<()> {
        let path = path(&ctx.paths);
        if *self == Record::default() {
            return match failpoint::step("remove").and_then(|()| fs::remove_file(&path)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    Err(Error::io("remove", &path, &e))
                }
                _ => Ok(()),
            };
        }
        let bytes =
            serde_json::to_vec(self).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        fsx::write_private(&path, &bytes)
    }

    /// The new file of the change under way holds `sha256`: written before
    /// it gets its name, so that whatever lies there can be told apart.
    pub fn known(&mut self, ctx: &Ctx, sha256: String) -> Result<Build> {
        let run = self
            .run
            .as_mut()
            .ok_or_else(|| Error::new(Code::Internal, "no change of the version is under way"))?;
        run.to.sha256 = sha256;
        let to = run.to.clone();
        self.write(ctx)?;
        Ok(to)
    }

    /// The change under way, put at `stage`.
    pub fn at(&mut self, ctx: &Ctx, stage: Stage, why: Option<Failure>) -> Result<()> {
        if let Some(run) = &mut self.run {
            run.stage = stage;
            run.why = why;
        }
        self.write(ctx)
    }

    /// The change under way is over and came to nothing.
    pub fn failed(&mut self, why: Failure) {
        if let Some(run) = self.run.take() {
            self.failed = Some(Failed {
                version: run.to.version,
                why,
                back: run.back,
            });
        }
    }

    /// For Setup; None when there is nothing to say. The kept version is
    /// named only while its file is there. Somebody who replaced the
    /// AppImage by hand since may run the kept version or the failed one,
    /// or a newer one than that: both are then no news.
    pub fn to_api(&self) -> Option<UpdateState> {
        let state = UpdateState {
            running: self.run.as_ref().map(|r| r.to.version.clone()),
            previous: self
                .previous
                .as_ref()
                .filter(|b| b.version != OWN)
                .filter(|b| fs::symlink_metadata(&b.file).is_ok_and(|m| m.is_file()))
                .map(|b| b.version.clone()),
            failed: self
                .failed
                .as_ref()
                .filter(|f| f.version != OWN && (f.back || update::newer(&f.version)))
                .map(|f| UpdateFailed {
                    version: f.version.clone(),
                    why: f.why.sentence().to_owned(),
                }),
        };
        (state != UpdateState::default()).then_some(state)
    }
}

//! The record of a rename or root move under way:
//! `<state>/moves/<name>.json`, written before the first folder moves and
//! again before each step, removed once the config holds the outcome or
//! every step is undone. A failed config write is decided from the config
//! as it reads then (`Journal::conclude`): a config that names the outcome
//! or cannot be read keeps the record, and the sources of copies stay. A kill between the folder moves and the config
//! write leaves it behind; without it the HOME, the overlay storage and
//! the prefix records would stand at the new place while the config names
//! the old one, and nothing would say so.
//!
//! A start, delete, rename or host login of a sandbox the record names is
//! refused while the outcome is not in the config ([`unfinished`]); the
//! same operation, run again, first undoes the recorded steps from what
//! is on disk ([`settle`]) and then runs as asked. An outcome that is in the config
//! is finished: the sources of copies are removed and the record goes.
//! While a root move's old copies still stand, a delete or rename of a
//! sandbox it moved is refused too ([`copies_left`]).
//!
//! What [`settle`] does with a root move record, by the config's root
//! folder (compared resolved, never as text) and the commit mark:
//!
//! | committed | config root folder | action                               |
//! |-----------|--------------------|--------------------------------------|
//! | either    | the new root       | finish: each source whose copy stands goes |
//! | no        | the old root       | undo every step from the disk        |
//! | yes       | the old root       | refuse, nothing removed              |
//! | either    | another folder     | refuse, nothing removed              |
//!
//! A committed source may be half removed: undone, its copy (the one
//! complete tree) would go. A root respelled by hand names the same
//! folder and finishes.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::{Code, Sid};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsx;
use crate::run::Ctx;

use super::{Step, overlay, rebase_records, remove_moved, rename};

/// Most bytes a record is read with.
const RECORD_MAX: u64 = 1 << 20;

/// What the config holds once the operation is done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::sandbox) enum Outcome {
    /// Sandbox `from` is named `to`.
    Renamed { from: Sid, to: Sid },
    /// The sandbox root is `root`, as the config spells it.
    Root { root: String },
}

impl Outcome {
    /// The file name of the record: one per sandbox renamed, one root
    /// move.
    fn file(&self) -> String {
        match self {
            Outcome::Renamed { from, .. } => format!("rename-{from}.json"),
            Outcome::Root { .. } => "root.json".to_owned(),
        }
    }

    /// Whether `cfg` holds the outcome. A root counts by its folder: a
    /// root respelled by hand (another path to the same folder) holds it.
    pub(super) fn done(&self, ctx: &Ctx, cfg: &Config) -> bool {
        match self {
            Outcome::Renamed { from, to } => {
                cfg.sandboxes.iter().any(|s| s.name == *to)
                    && !cfg.sandboxes.iter().any(|s| s.name == *from)
            }
            Outcome::Root { root } => {
                cfg.app.sandbox_root == *root
                    || root_is(ctx, cfg, &ctx.paths.expand_home(root).unwrap_or_default())
            }
        }
    }

    /// How a message names the operation.
    pub(super) fn shown(&self) -> String {
        match self {
            Outcome::Renamed { from, to } => format!("the rename of sandbox {from} to {to}"),
            Outcome::Root { root } => format!("the move of the sandbox root to {root}"),
        }
    }

    /// What a person runs to finish it.
    pub(super) fn again(&self) -> String {
        match self {
            Outcome::Renamed { from, .. } => format!("rename sandbox {from} again"),
            Outcome::Root { .. } => "move the sandbox root again".to_owned(),
        }
    }
}

/// The record on disk.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::sandbox) struct Record {
    /// The sandboxes whose folders move, under their old and new names.
    pub(in crate::sandbox) sids: Vec<Sid>,
    pub(in crate::sandbox) outcome: Outcome,
    /// Each step as written before it ran: the last one may not have run.
    pub(super) steps: Vec<Step>,
    /// Written before the commit removes the first copy source: from
    /// here a source may be half removed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) committed: bool,
}

impl Record {
    fn path(&self, ctx: &Ctx) -> PathBuf {
        ctx.paths.moves_dir().join(self.outcome.file())
    }

    /// Writes the record (temp file, fsync, rename, folder fsync).
    pub(in crate::sandbox) fn write(&self, ctx: &Ctx) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| {
            Error::new(
                Code::MoveFailed,
                format!(
                    "the record of {} cannot be written: {e}",
                    self.outcome.shown()
                ),
            )
        })?;
        fsx::failpoint::uncounted(|| fsx::write_atomic(&self.path(ctx), &bytes))
    }

    /// Removes the record; a failure is logged, the next run settles it.
    pub(in crate::sandbox) fn remove(&self, ctx: &Ctx) {
        let path = self.path(ctx);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("the move record {} stays: {e}", path.display()),
        }
    }
}

/// Every record of the state folder; one that cannot be read is an error
/// naming it: what it names is unknown, so nothing may run past it.
fn records(ctx: &Ctx) -> Result<Vec<Record>> {
    let dir = ctx.paths.moves_dir();
    let names = match fs::read_dir(&dir) {
        Ok(entries) => entries
            .map(|e| e.map(|e| e.path()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(|e| Error::io("read", &dir, &e))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io("read", &dir, &e)),
    };
    let mut out = Vec::new();
    for path in names {
        // Only a record's own names: a foreign file names no move, and
        // read as one it would block every sandbox.
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let own = name == "root.json"
            || name
                .strip_prefix("rename-")
                .and_then(|n| n.strip_suffix(".json"))
                .is_some_and(|n| Sid::parse(n).is_ok());
        if !own {
            continue;
        }
        match read(&path) {
            Ok(Some(record)) => out.push(record),
            Ok(None) => {}
            Err(why) => {
                return Err(Error::new(
                    Code::MoveUnfinished,
                    format!(
                        "the move record {} cannot be read ({why}): a rename or root move \
                         was cut short; look at the sandbox folders and remove the record \
                         by hand",
                        path.display()
                    ),
                ));
            }
        }
    }
    Ok(out)
}

fn read(path: &Path) -> std::result::Result<Option<Record>, String> {
    let bytes = match fsx::Folder::open_beneath(path.parent().unwrap_or(Path::new("/")), &[], false)
        .and_then(|dir| dir.read_regular(path.file_name().unwrap_or_default(), RECORD_MAX))
    {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// Refuses a start, delete, rename or host login of `sid` while a record
/// names it and its
/// outcome is not in `cfg` (`Code::MoveUnfinished`, saying what to run). A
/// rename record whose outcome is in the config is removed: nothing of it
/// is left to do. A root move record is left for the next root move,
/// which removes the copy sources it names under the global lock.
pub(in crate::sandbox) fn unfinished(ctx: &Ctx, cfg: &Config, sid: &Sid) -> Result<()> {
    for record in records(ctx)? {
        if !record.sids.contains(sid) {
            continue;
        }
        if record.outcome.done(ctx, cfg) {
            if matches!(record.outcome, Outcome::Renamed { .. }) {
                record.remove(ctx);
            }
            continue;
        }
        return Err(cut_short(&record.outcome));
    }
    Ok(())
}

/// Refuses a delete or rename of `sid` while a root move record that
/// names it keeps an old copy (`Code::MoveUnfinished`): only the next root
/// move removes it. Deleted meanwhile, the sandbox's old copy, Steam login
/// and all, would stay with nothing naming it; renamed, the copy would no
/// longer be found.
pub(in crate::sandbox) fn copies_left(ctx: &Ctx, sid: &Sid) -> Result<()> {
    for record in records(ctx)? {
        if !record.sids.contains(sid) || !matches!(record.outcome, Outcome::Root { .. }) {
            continue;
        }
        for step in &record.steps {
            if let Step::Copied { from, .. } = step
                && exists(from)?
            {
                return Err(Error::new(
                    Code::MoveUnfinished,
                    format!(
                        "{} left the old copy {}: {} to finish it",
                        record.outcome.shown(),
                        from.display(),
                        record.outcome.again()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Whether the configured sandbox root is the folder `root`, both
/// resolved.
fn root_is(ctx: &Ctx, cfg: &Config, root: &Path) -> bool {
    !root.as_os_str().is_empty()
        && cfg
            .sandbox_root(&ctx.paths)
            .is_ok_and(|r| fsx::canonicalize_lax(&r) == fsx::canonicalize_lax(root))
}

/// The root a root move record moved its HOMEs out of: the folder of the
/// first moved HOME. None for a record that moved none.
fn old_root(record: &Record) -> Option<&Path> {
    record.steps.iter().find_map(|s| match s {
        Step::Renamed { from, .. } | Step::Copied { from, .. } => from.parent(),
        _ => None,
    })
}

fn cut_short(outcome: &Outcome) -> Error {
    Error::new(
        Code::MoveUnfinished,
        format!(
            "{} was cut short, its folders may stand at the old or the new place: {} to finish it",
            outcome.shown(),
            outcome.again()
        ),
    )
}

/// Settles every record `mine` picks, before the operation that wrote it
/// runs again under the same lock: an outcome in `cfg` is finished (the
/// sources of copies go), any other is undone step by step from what is
/// on disk. `Code::MoveUnfinished` when a step cannot be undone (both
/// places hold a folder, the source of a copy is gone, the config names
/// the new name beside the old one); the record stays then.
pub(in crate::sandbox) fn settle(
    ctx: &Ctx,
    cfg: &Config,
    mine: impl Fn(&Record) -> bool,
) -> Result<()> {
    for record in records(ctx)? {
        if !mine(&record) {
            continue;
        }
        if let Outcome::Root { root } = &record.outcome
            && !record.outcome.done(ctx, cfg)
        {
            if record.committed {
                // Its sources may be half removed; only the copies at the
                // new root are complete. Removing the record by hand would
                // start sessions on the half-removed HOMEs.
                return Err(Error::new(
                    Code::MoveUnfinished,
                    format!(
                        "{} was cut short after its commit had begun and the config names \
                         another root than {root}; set the sandbox root to {root} again: its \
                         copies there are complete",
                        record.outcome.shown()
                    ),
                ));
            }
            if !old_root(&record).is_none_or(|old| root_is(ctx, cfg, old)) {
                return Err(by_hand(
                    &record,
                    "the config names neither the old root nor the new one",
                ));
            }
        }
        if record.outcome.done(ctx, cfg) {
            for step in &record.steps {
                if let Step::Copied { from, to } = step
                    && exists(from)?
                    && exists(to)?
                    && let Err(e) = remove_moved(from)
                {
                    log::warn!("the old copy {} stays: {e}", from.display());
                }
            }
        } else {
            if let Outcome::Renamed { to, .. } = &record.outcome
                && cfg.sandboxes.iter().any(|s| s.name == *to)
            {
                return Err(by_hand(
                    &record,
                    &format!("a sandbox {to} exists beside it"),
                ));
            }
            for step in record.steps.iter().rev() {
                undo_found(ctx, step).map_err(|why| by_hand(&record, &why))?;
            }
        }
        log::info!("{} settled", record.outcome.shown());
        record.remove(ctx);
    }
    Ok(())
}

fn by_hand(record: &Record, why: &str) -> Error {
    Error::new(
        Code::MoveUnfinished,
        format!(
            "{} was cut short and cannot be undone: {why}; move the folders by hand and remove \
             {}",
            record.outcome.shown(),
            record.outcome.file()
        ),
    )
}

/// Undoes `step` as far as the disk shows it ran: a rename whose target
/// stands and whose source does not goes back, a copy whose source stands
/// is removed, overlay storage at the new key alone moves back.
fn undo_found(ctx: &Ctx, step: &Step) -> std::result::Result<(), String> {
    let look = |p: &Path| exists(p).map_err(|e| e.detail);
    match step {
        Step::Renamed { from, to } => match (look(from)?, look(to)?) {
            (false, true) => {
                rename(to, from).map_err(|e| format!("{} cannot move back: {e}", to.display()))
            }
            (true, true) => Err(format!(
                "both {} and {} hold a folder",
                from.display(),
                to.display()
            )),
            _ => Ok(()),
        },
        Step::Copied { from, to } => {
            if !look(from)? {
                return Err(format!("the source {} of a copy is gone", from.display()));
            }
            remove_moved(to).map_err(|e| format!("the copy {} stays: {e}", to.display()))
        }
        Step::Rekeyed { from, to } => {
            let (src, dst) = (
                overlay::root_of_key(ctx, from),
                overlay::root_of_key(ctx, to),
            );
            if look(&dst)? && !look(&src)? {
                overlay::move_key(ctx, to, from).map_err(|e| e.detail)?;
            }
            Ok(())
        }
        Step::Rebased { old, new } => rebase_records(ctx, new, old).map_err(|e| e.detail),
        Step::Created { dir } => {
            // Not empty or gone: either way nothing of this operation's
            // own is in it to remove.
            let _ = fs::remove_dir(dir);
            Ok(())
        }
    }
}

/// Whether `path` names an entry, a link not followed.
fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::io("look at", path, &e)),
    }
}

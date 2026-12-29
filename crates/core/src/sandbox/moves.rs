//! The steps of a rename and of a root move, each with its undo: folder
//! moves, new folders, overlay storage moves and the path rebase of the
//! prefix records. A failed operation undoes its steps in reverse order, so
//! every sandbox stays usable at its old place. Each step is written to the
//! operation's record before it runs ([`intent`]): a kill between the
//! folder moves and the config write is undone by the same operation run
//! again, and a start, delete, rename or host login of a sandbox it names
//! is refused until then.
//!
//! A HOME and a root are moved, made and removed by the paths the config
//! gives them: no session writes the folders above a HOME, and `rename(2)`
//! moves a link as a link. Below them, a tree is removed through a
//! [`Folder`], each link as a link. A game folder `games/<id>` is a
//! session place: its records are read and written by name below it, no
//! link followed.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::session_files::limits::{
    BACKUPS_FILE_BYTES, JOURNAL_FILE_BYTES, SWITCH_FILE_BYTES,
};
use podstage_proto::session_files::paths::{BACKUPS, GAMES_DIR, JOURNALS, SWITCH};
use serde_json::Value;

use podstage_proto::Sid;
use serde::{Deserialize, Serialize};

use crate::config::{self, Config};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder};
use crate::prefix::gamedir::{Got, read_in, write_in};
use crate::run::{Cmd, Ctx, Outcome, Progress};

use super::overlay;

mod intent;

pub(super) use intent::{Outcome as Done, copies_left, settle, unfinished};

/// The prefix records of a game that may name paths in a sandbox HOME,
/// with their size limits: `backups.json`, the open journal, and the
/// finished ones under `journals/` (0.10's layout, kept).
const RECORDS: [(&str, u64); 2] = [(BACKUPS, BACKUPS_FILE_BYTES), (SWITCH, SWITCH_FILE_BYTES)];

/// One step done, and how it is undone.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    /// `from` was renamed to `to`.
    Renamed { from: PathBuf, to: PathBuf },
    /// `from` was copied to `to` (another file system); `from` stays
    /// until [`Journal::commit`].
    Copied { from: PathBuf, to: PathBuf },
    /// Overlay storage moved from key `from` to key `to`.
    Rekeyed { from: String, to: String },
    /// Paths at or below `old` in the prefix records now name `new`.
    Rebased { old: PathBuf, new: PathBuf },
    /// The folder `dir` was created; the undo removes it while empty.
    Created { dir: PathBuf },
}

/// The steps of one operation, in order, and its record on disk.
pub(super) struct Journal<'a> {
    ctx: &'a Ctx,
    done: Vec<Step>,
    record: intent::Record,
}

impl<'a> Journal<'a> {
    /// Starts an operation that moves the folders of `sids` and is done
    /// once the config holds `outcome`: its record is written before the
    /// first step. `Code::MoveFailed` (or the write's code) when it cannot
    /// be written; nothing moved then.
    pub(super) fn new(ctx: &'a Ctx, sids: Vec<Sid>, outcome: Done) -> Result<Journal<'a>> {
        let record = intent::Record {
            sids,
            outcome,
            steps: Vec::new(),
            committed: false,
        };
        record.write(ctx)?;
        Ok(Journal {
            ctx,
            done: Vec::new(),
            record,
        })
    }

    /// Writes `step` to the record before it runs.
    fn intend(&mut self, step: &Step) -> Result<()> {
        self.record.steps.push(step.clone());
        self.record.write(self.ctx)
    }

    /// Renames `from` to `to` (same file system). `Code::MoveFailed` when
    /// it fails.
    pub(super) fn rename(&mut self, from: &Path, to: &Path) -> Result<()> {
        let step = Step::Renamed {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        self.intend(&step)?;
        rename(from, to).map_err(|e| move_failed(from, to, &e))?;
        self.done.push(step);
        Ok(())
    }

    /// Creates the folder `dir` and the folders above it that are missing,
    /// each recorded: the undo removes them, deepest first, while they are
    /// empty. `Code::MoveFailed` when one cannot be created.
    pub(super) fn create_dir(&mut self, dir: &Path) -> Result<()> {
        let mut missing = Vec::new();
        let mut at = Some(dir);
        while let Some(path) = at {
            match fs::symlink_metadata(path) {
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::NotFound => missing.push(path.to_owned()),
                Err(e) => return Err(create_failed(path, &e)),
            }
            at = path.parent();
        }
        for path in missing.into_iter().rev() {
            let step = Step::Created { dir: path.clone() };
            self.intend(&step)?;
            fs::create_dir(&path).map_err(|e| create_failed(&path, &e))?;
            self.done.push(step);
        }
        Ok(())
    }

    /// Moves the folder `from` to `to`, which must not exist: a rename, or
    /// on another file system a copy (`cp -a`) whose source goes at
    /// [`Journal::commit`]. The copy counts once `cp` exited 0 and the file
    /// system of `to` is synced (`syncfs`): without the sync a power loss
    /// after the commit could leave truncated files at `to` and no source.
    /// A failed copy or sync removes what it left at `to`. `cp -a` enters
    /// a mount point below `from` and copies it whole; the commit's
    /// removal stops there ([`Folder::remove_all`]), so a HOME that holds
    /// one is refused before the move (`folder_problem`).
    pub(super) fn relocate(
        &mut self,
        from: &Path,
        to: &Path,
        progress: &dyn Progress,
    ) -> Result<()> {
        let renamed = Step::Renamed {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        self.intend(&renamed)?;
        match rename(from, to) {
            Ok(()) => {
                self.done.push(renamed);
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            Err(e) => return Err(move_failed(from, to, &e)),
        }
        let copied = Step::Copied {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        self.record.steps.pop();
        self.intend(&copied)?;
        progress.step(&format!("copying {} to {}", from.display(), to.display()));
        let cmd = Cmd::new("cp")
            .args(["-a", "--reflink=auto", "--"])
            .arg(from)
            .arg(to)
            .timeout(Duration::MAX);
        let why = match self.ctx.run.run(&cmd) {
            Outcome::Ran { status: 0, .. } => None,
            Outcome::Ran { status, err, .. } => Some(format!("cp exited {status}: {}", err.trim())),
            Outcome::NoAnswer => Some("cp gave no answer".to_owned()),
            Outcome::NotFound => Some("cp is not installed".to_owned()),
        };
        let why = why.or_else(|| {
            sync_copy(to)
                .err()
                .map(|e| format!("the copy cannot be written to disk: {e}"))
        });
        if let Some(why) = why {
            if let Err(e) = remove_moved(to) {
                log::error!("the partial copy {} stays: {e}", to.display());
            }
            return Err(Error::new(
                Code::MoveFailed,
                format!("cannot copy {} to {}: {why}", from.display(), to.display()),
            ));
        }
        self.done.push(copied);
        Ok(())
    }

    /// Moves overlay storage from key `from` to key `to` (see
    /// [`overlay::move_key`]).
    pub(super) fn rekey(&mut self, from: &str, to: &str) -> Result<()> {
        if from == to {
            return Ok(());
        }
        let step = Step::Rekeyed {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        self.intend(&step)?;
        if overlay::move_key(self.ctx, from, to)? {
            self.done.push(step);
        }
        Ok(())
    }

    /// Points every path at or below `old` in the prefix records at `new`
    /// (see [`rebase_records`]).
    pub(super) fn rebase(&mut self, old: &Path, new: &Path) -> Result<()> {
        if old == new {
            return Ok(());
        }
        // Recorded first: a failure part way leaves files the undo brings
        // back (a rebase of a path not present is no change).
        let step = Step::Rebased {
            old: old.to_owned(),
            new: new.to_owned(),
        };
        self.intend(&step)?;
        self.done.push(step);
        rebase_records(self.ctx, old, new)
    }

    /// Undoes every step, last first. A step that cannot be undone is
    /// logged with what is left where; the others are still undone. The
    /// record goes once every step is undone; else it stays, and the
    /// operation run again undoes the rest from what is on disk.
    pub(super) fn undo(self) {
        let mut whole = true;
        for step in self.done.into_iter().rev() {
            let failed = match &step {
                Step::Renamed { from, to } => rename(to, from)
                    .err()
                    .map(|e| format!("{} stays at {}: {e}", from.display(), to.display())),
                Step::Copied { to, .. } => remove_moved(to)
                    .err()
                    .map(|e| format!("the copy {} stays: {e}", to.display())),
                Step::Rekeyed { from, to } => overlay::move_key(self.ctx, to, from)
                    .err()
                    .map(|e| format!("overlay storage {from} stays at {to}: {e}")),
                Step::Rebased { old, new } => rebase_records(self.ctx, new, old)
                    .err()
                    .map(|e| format!("prefix records keep {}: {e}", new.display())),
                Step::Created { dir } => fs::remove_dir(dir)
                    .err()
                    .map(|e| format!("the new folder {} stays: {e}", dir.display())),
            };
            if let Some(failed) = failed {
                log::error!("undo incomplete: {failed}");
                whole = false;
            }
        }
        if whole {
            self.record.remove(self.ctx);
        }
    }

    /// Ends the operation after a failed step. The config write is the
    /// last step, and one that failed at its folder sync has the new file
    /// in place already ([`fsx::write_atomic`]): so the config as it reads
    /// now decides. It holds the outcome: the config comes back, and the
    /// record and every copy source stay (no [`Journal::commit`]): the
    /// rename of the file may not survive a power loss, and an old config
    /// that comes back then meets the record with every source intact, so
    /// its undo removes copies, never the one complete tree. The next
    /// operation on the sandboxes finishes it ([`settle`], [`unfinished`]).
    /// It does not hold the outcome: every step is undone and `failed`
    /// comes back. It cannot be read: nothing is undone and the record
    /// stays, so the operation run again settles it from the config then;
    /// `Code::MoveUnfinished`. An undo with the config naming the new place
    /// would leave every HOME at the old one and nothing that says so.
    pub(super) fn conclude(self, failed: Error) -> Result<Config> {
        fsx::failpoint::reached("move conclude", &self.ctx.paths.config_file());
        match config::load(self.ctx) {
            Ok(cfg) if self.record.outcome.done(self.ctx, &cfg) => {
                log::warn!(
                    "{} holds: the config names it although its write answered: {}; its record \
                     and the old copies stay until the next operation finishes them",
                    self.record.outcome.shown(),
                    failed.detail
                );
                Ok(cfg)
            }
            Ok(_) => {
                self.undo();
                Err(failed)
            }
            Err(e) => Err(Error::new(
                Code::MoveUnfinished,
                format!(
                    "{}: its config write answered \"{}\" and the config cannot be read now \
                     ({}); nothing is undone: {} once the config reads",
                    self.record.outcome.shown(),
                    failed.detail,
                    e.detail,
                    self.record.outcome.again()
                ),
            )),
        }
    }

    /// Ends the operation once the config holds its outcome: the record is
    /// marked committed, then the sources of copies are removed, then the
    /// record. Cut short after the mark, the record tells the next root
    /// move that a source may be half removed: it never undoes the copy
    /// then ([`settle`]). A mark that cannot be written keeps every source
    /// and the record, for the next root move to finish. A source that
    /// cannot be removed stays and is named in `progress` and the log; the
    /// move itself holds.
    pub(super) fn commit(mut self, progress: &dyn Progress) {
        let copies = self.done.iter().any(|s| matches!(s, Step::Copied { .. }));
        if copies {
            self.record.committed = true;
            if let Err(e) = self.record.write(self.ctx) {
                let line = format!(
                    "{} holds; its old copies stay until the next root move: {}",
                    self.record.outcome.shown(),
                    e.detail
                );
                log::warn!("{line}");
                progress.step(&line);
                return;
            }
        }
        for step in self.done {
            if let Step::Copied { from, .. } = step
                && let Err(e) = {
                    fsx::failpoint::reached("move commit", &from);
                    remove_moved(&from)
                }
            {
                let line = format!("the old copy {} stays: {e}", from.display());
                log::warn!("{line}");
                progress.step(&line);
            }
        }
        self.record.remove(self.ctx);
    }
}

/// Flushes the file system that holds the copy `to` (`syncfs`): every
/// file `cp` wrote is on disk once this returns. One failpoint step, and
/// the named point `copy sync` before it.
fn sync_copy(to: &Path) -> io::Result<()> {
    fsx::failpoint::reached("copy sync", to);
    fsx::failpoint::step("copy sync")?;
    Folder::open_beneath(to, &[], false)?.sync_fs()
}

/// One rename, after the write step of the failpoints.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fsx::failpoint::step("folder rename")?;
    fs::rename(from, to)
}

/// Removes the tree `path` without following a link in it: its folder
/// (a path the config gives) is opened, the entry is removed by name
/// below it ([`Folder::remove_all`]), a link as a link, never across a
/// mount. A missing `path` or folder is no error. A 0555 folder refuses
/// its entries (`PermissionDenied`): the delete of a HOME then goes to the
/// user namespace, where a container's sub-uid files can go.
pub(super) fn remove_all(path: &Path) -> io::Result<()> {
    remove_with(path, Folder::remove_all)
}

/// [`remove_all`] for a copy source, a copy or a partial copy of a move
/// ([`Folder::remove_all_writable`]): a 0555 folder `cp -a` kept from a
/// wine prefix does not stop it, so a partial copy never blocks the retry
/// and a source never stays half removed for it.
pub(super) fn remove_moved(path: &Path) -> io::Result<()> {
    remove_with(path, Folder::remove_all_writable)
}

fn remove_with(path: &Path, remove: fn(&Folder, &OsStr) -> io::Result<()>) -> io::Result<()> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no folder entry to remove",
        ));
    };
    match Folder::open_beneath(parent, &[], false) {
        Ok(folder) => remove(&folder, name),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// A step's failure as the operation reports it: a file error
/// (`Code::Internal`, the config write's) is `Code::MoveFailed`, every
/// other code stays.
pub(super) fn failed_move(mut e: Error) -> Error {
    if e.code == Code::Internal {
        e.code = Code::MoveFailed;
    }
    e
}

fn create_failed(dir: &Path, e: &io::Error) -> Error {
    Error::new(
        Code::MoveFailed,
        format!("cannot create {}: {e}", dir.display()),
    )
}

fn move_failed(from: &Path, to: &Path, e: &io::Error) -> Error {
    Error::new(
        Code::MoveFailed,
        format!("cannot move {} to {}: {e}", from.display(), to.display()),
    )
}

/// Points every JSON string at or below `old` in each game's prefix
/// records (keys and values) at `new`, every other byte of a file kept.
/// File by file, each opened by name below its game folder; a file that
/// is no regular file or does not parse as JSON is left as it is, logged
/// with the reason. Left unchanged after a HOME moved, every backup of a
/// prefix in that HOME reads as gone and a later delete keeps its folder,
/// silently. The caller holds the global lock (either
/// mode), which keeps prefix moves and backup deletes out.
pub(super) fn rebase_records(ctx: &Ctx, old: &Path, new: &Path) -> Result<()> {
    let (Some(old), Some(new)) = (old.to_str(), new.to_str()) else {
        return Err(Error::new(
            Code::MoveFailed,
            "a sandbox path that is no UTF-8 cannot be rebased in the prefix records",
        ));
    };
    let games = ctx.paths.games_dir();
    let games_folder =
        match Folder::open_beneath(&ctx.paths.data_dir, &[OsStr::new(GAMES_DIR)], false) {
            Ok(folder) => folder,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(Error::io("read", &games, &e)),
        };
    let mut ids = games_folder
        .names()
        .map_err(|e| Error::io("read", &games, &e))?;
    ids.sort();
    for id in ids {
        // A session writes `games/<id>`: every record is opened by name
        // below it, a link there is never followed. An entry that is no
        // folder holds no records.
        let Ok(dir) = games_folder.open_dir(&id) else {
            continue;
        };
        let path = games.join(&id);
        let [(backups, backups_max), (switch, switch_max)] = RECORDS;
        rebase_record(&dir, &path.join(backups), backups, backups_max, old, new)?;
        if let Ok(history) = dir.open_dir(OsStr::new(JOURNALS)) {
            let mut finished: Vec<String> = history
                .names()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|n| n.into_string().ok())
                .filter(|n| n.ends_with(".json"))
                .collect();
            finished.sort();
            let at = path.join(JOURNALS);
            for name in finished {
                rebase_record(
                    &history,
                    &at.join(&name),
                    &name,
                    JOURNAL_FILE_BYTES,
                    old,
                    new,
                )?;
            }
        }
        rebase_record(&dir, &path.join(switch), switch, switch_max, old, new)?;
    }
    Ok(())
}

/// [`rebase_records`] of record `name` of `folder` (at `file`): a missing
/// one is skipped; one that is no regular file, over `limit`, or does not
/// parse as JSON is logged and left as it is.
fn rebase_record(
    folder: &Folder,
    file: &Path,
    name: &str,
    limit: u64,
    old: &str,
    new: &str,
) -> Result<()> {
    let skipped = |why: &dyn std::fmt::Display| {
        log::warn!(
            "prefix record {} skipped, its paths stay: {why}",
            file.display()
        );
    };
    let text = match read_in(folder, name, limit) {
        Got::Missing => return Ok(()),
        Got::Refused(why) => {
            skipped(&format!("it {why}"));
            return Ok(());
        }
        Got::Bytes(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                skipped(&"it is no UTF-8");
                return Ok(());
            }
        },
    };
    if let Err(e) = serde_json::from_str::<Value>(&text) {
        skipped(&format!("it does not parse as JSON ({e})"));
        return Ok(());
    }
    match swap_strings(&text, old, new) {
        Ok(Some(swapped)) => {
            write_in(folder, name, swapped.as_bytes()).map_err(|e| Error::io("write", file, &e))
        }
        Ok(None) => Ok(()),
        Err(why) => {
            skipped(&why);
            Ok(())
        }
    }
}

/// `text` (valid JSON) with each string literal that is `old` or starts
/// with `old/` rewritten to start with `new`; None when none is. Only
/// whole literals change, so key order and layout stay. `Err` names a
/// literal that cannot be read; nothing changes then.
fn swap_strings(text: &str, old: &str, new: &str) -> std::result::Result<Option<String>, String> {
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    let mut rest = text;
    while let Some(open) = rest.find('"') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        let at = text.len() - tail.len();
        let end = literal_end(tail).ok_or(format!("the string at byte {at} has no end"))?;
        let literal = &tail[..end];
        let decoded: String = serde_json::from_str(literal)
            .map_err(|e| format!("the string at byte {at} cannot be read ({e})"))?;
        let below = decoded
            .strip_prefix(old)
            .filter(|r| r.is_empty() || r.starts_with('/'));
        match below {
            Some(r) => {
                let moved = format!("{new}{r}");
                let encoded = serde_json::to_string(&moved)
                    .map_err(|e| format!("the string at byte {at} cannot be written ({e})"))?;
                out.push_str(&encoded);
                changed = true;
            }
            None => out.push_str(literal),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    Ok(changed.then_some(out))
}

/// The byte length of the string literal at the start of `s` (which
/// starts with `"`), closing quote included.
fn literal_end(s: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, b) in s.bytes().enumerate().skip(1) {
        match b {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return Some(i + 1),
            _ => {}
        }
    }
    None
}

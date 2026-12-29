//! The steps of a switch and their runner. Each step reads the disk and
//! does only what is missing: a kill between any two file system calls
//! leaves a state the next run of the same switch completes. The journal
//! is written after each step; before each, its rows are compared with
//! the config as it is then ([`rows::check`]): a row that fails stops the
//! step with nothing moved.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::session_files::paths::{SAVES_DIR, SHARED_VAULT};
use podstage_proto::session_files::{BackupEntry, JournalOp, JournalStep, MoveMethod, SwitchFile};
use podstage_proto::{Code, GameId};

use super::backups::{self, Why};
use super::folders::{PREFIX, World};
use super::gamedir::GameDir;
use super::{copy, journal, pin, rows, vault};
use crate::config::{self, PrefixBase, PrefixMode};
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::games::model::Game;
use crate::games::own;
use crate::run::{Ctx, Progress};
use crate::sources::proton;

/// How a run of the steps ended.
pub(crate) enum Ended {
    Done,
    /// A leftover copy is still written: the game waits.
    Busy(String),
}

/// What the steps of one switch work with.
pub(crate) struct Steps<'a> {
    pub ctx: &'a Ctx,
    pub world: &'a World,
    pub game: &'a Game,
    pub dir: &'a GameDir,
    pub progress: &'a dyn Progress,
}

/// A step failed: the change stays unfinished, its reason is this text.
pub(super) fn failed(text: impl Into<String>) -> Error {
    Error::new(Code::PrefixChangeFailed, text.into())
}

pub(super) fn io_failed(what: &str, path: &Path, e: &io::Error) -> Error {
    failed(format!(
        "{what} {}: {}",
        path.display(),
        crate::fsx::errno_name(e)
    ))
}

pub(super) fn next(step: JournalStep) -> JournalStep {
    match step {
        JournalStep::Move => JournalStep::Vault,
        JournalStep::Vault => JournalStep::Pin,
        JournalStep::Pin => JournalStep::Backups,
        JournalStep::Backups => JournalStep::Own,
        JournalStep::Own => JournalStep::Commit,
        JournalStep::Commit | JournalStep::Done => JournalStep::Done,
    }
}

/// The planned backups of a journal, in list order: `others` as not
/// chosen, the source of a copy (never a detach's: the desktop's live
/// prefix) as copied source, `kept` with its umu reason.
pub(crate) fn planned(j: &SwitchFile) -> Vec<(String, String, Why)> {
    let mut out: Vec<(String, String, Why)> = Vec::new();
    for (n, p) in j.others.iter().flat_map(|m| m.0.iter()) {
        out.push((p.clone(), n.clone(), Why::NotChosen));
    }
    if j.method == Some(MoveMethod::Copy) && j.op != JournalOp::Detach {
        out.push((
            j.source.clone().unwrap_or_default(),
            j.sandbox.clone().unwrap_or_default(),
            Why::CopiedSource,
        ));
    }
    let why = |n: &str| {
        j.kept_why
            .as_ref()
            .and_then(|w| w.0.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str()))
    };
    for (n, p) in j.kept.iter().flat_map(|m| m.0.iter()) {
        out.push((p.clone(), n.clone(), backups::umu_why(why(n))));
    }
    out
}

impl Steps<'_> {
    pub(super) fn say(&self, text: &str) {
        super::say(self.progress, &self.game.id, text);
    }

    pub(super) fn write(&self, j: &SwitchFile) -> Result<()> {
        journal::write(self.dir, j)
    }

    /// Runs the steps of `j` from its step on. A failure is kept in the
    /// journal (`error`), so the left-out reason names it.
    pub fn run(&self, j: &mut SwitchFile) -> Result<Ended> {
        j.error = None;
        j.busy = None;
        while j.step != JournalStep::Done {
            if let Err(fail) = rows::check(j, self.world, self.game) {
                return Err(Error::new(
                    Code::MoveUnfinished,
                    format!(
                        "the prefix change journal {} {fail}; nothing moves until it is fixed",
                        self.dir
                            .path()
                            .join(podstage_proto::session_files::paths::SWITCH)
                            .display()
                    ),
                ));
            }
            match self.step(j) {
                Ok(None) => {}
                Ok(Some(busy)) => {
                    self.say(&format!("waits, an earlier copy still writes to {busy}"));
                    j.busy = Some(busy.clone());
                    let _ = self.write(j);
                    return Ok(Ended::Busy(busy));
                }
                Err(e) => {
                    self.say(&format!("failed, {}", e.detail));
                    j.error = Some(e.detail.clone());
                    let _ = self.write(j);
                    return Err(e);
                }
            }
            j.step = next(j.step);
            self.write(j)?;
        }
        Ok(Ended::Done)
    }

    /// One step; `Some(path)` when a leftover copy is still written.
    fn step(&self, j: &mut SwitchFile) -> Result<Option<String>> {
        match (j.op, j.step) {
            (JournalOp::ToShared | JournalOp::Detach, JournalStep::Move) => self.move_step(j),
            (JournalOp::ToShared | JournalOp::Detach, JournalStep::Vault) => {
                for line in vault::merge(self.ctx, self.world, j, &self.game.id)? {
                    self.say(&line);
                }
                Ok(None)
            }
            (JournalOp::ToShared | JournalOp::Detach, JournalStep::Pin) => {
                self.baseline(j);
                Ok(None)
            }
            (JournalOp::ToShared | JournalOp::Detach, JournalStep::Backups) => {
                self.record_backups(j)?;
                Ok(None)
            }
            (JournalOp::Detach, JournalStep::Own) => {
                self.rename_own(j)?;
                Ok(None)
            }
            (JournalOp::ToParallel, JournalStep::Move) => {
                self.set_aside(j)?;
                Ok(None)
            }
            (JournalOp::ToParallel, JournalStep::Backups) => {
                self.relist(j)?;
                Ok(None)
            }
            (_, JournalStep::Commit) => {
                self.commit(j)?;
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    /// Step pin: the build of the pinned tool in the chosen sandbox is
    /// recorded as the one that last ran the prefix. No build found: no
    /// record, the first run writes it.
    fn baseline(&self, j: &SwitchFile) {
        let version = proton::read_build(&self.dir.path(), Path::new(PREFIX));
        let version = if version.is_empty() {
            "none".to_owned()
        } else {
            version
        };
        let pin = j.pin.clone().unwrap_or_default();
        if pin.is_empty() {
            self.say(&format!("no Proton pin; prefix version {version}"));
            return;
        }
        let sc = j
            .sandbox
            .as_deref()
            .filter(|s| !s.is_empty())
            .and_then(|s| {
                self.world
                    .cfg
                    .sandboxes
                    .iter()
                    .find(|x| x.name.as_str() == s)
            });
        let (Some(sc), Some(place)) = (sc, j.sandbox.as_deref().and_then(|s| self.world.place(s)))
        else {
            self.say(&format!(
                "Proton pinned to {pin}; nothing ran the prefix here yet"
            ));
            return;
        };
        if j.op == JournalOp::Detach || j.method == Some(MoveMethod::Empty) {
            self.say(&format!(
                "Proton pinned to {pin}; nothing ran the prefix here yet"
            ));
            return;
        }
        let build = proton::tool_build(self.ctx, sc, &place.home, &pin).unwrap_or_default();
        if build.is_empty() {
            self.say(&format!(
                "Proton pinned to {pin}; no build of it found in {}, no baseline until the first run",
                sc.name
            ));
            return;
        }
        match pin::record(self.ctx, &self.game.id, sc.name.as_str(), &pin, &build) {
            Ok(()) => self.say(&format!(
                "Proton pinned to {pin}; {build} in {} recorded as the build that last ran the prefix; \
                 prefix version {version}",
                sc.name
            )),
            Err(e) => self.say(&format!("Proton pinned to {pin}; the build record is not written: {}", e.detail)),
        }
    }

    /// Where an admitted path of this change lies, for its size.
    fn size_of(&self, path: &str) -> u64 {
        backups::admitted(self.world, &self.game.id, Some(self.game), path)
            .map_or(0, |s| backups::measure(&s))
    }

    /// Step backups: this change's backups join `backups.json`, merged by
    /// path, each sized once and logged.
    fn record_backups(&self, j: &SwitchFile) -> Result<()> {
        let mut mine = planned(j);
        if let Some(r) = j.replaced.as_deref().filter(|r| !r.is_empty())
            && self
                .dir
                .folder()
                .lstat(Path::new(r).file_name().unwrap_or_default())
                .ok()
                .flatten()
                .is_some()
        {
            mine.push((r.to_owned(), String::new(), Why::Replaced));
        }
        if let Some(r) = j.vault_replaced.as_deref().filter(|r| !r.is_empty()) {
            let shared = Folder::open_beneath(
                &self.world.data,
                &[OsStr::new(SAVES_DIR), OsStr::new(SHARED_VAULT)],
                false,
            );
            if shared.is_ok_and(|f| {
                f.lstat(Path::new(r).file_name().unwrap_or_default())
                    .ok()
                    .flatten()
                    .is_some()
            }) {
                mine.push((r.to_owned(), String::new(), Why::Replaced));
            }
        }
        let measured = super::now_iso(self.ctx);
        let entries: Vec<BackupEntry> = mine
            .iter()
            .map(|(path, sandbox, why)| BackupEntry {
                path: path.clone(),
                sandbox: sandbox.clone(),
                why: why.as_str().to_owned(),
                size: Some(self.size_of(path)),
                measured: Some(measured.clone()),
                extra: Default::default(),
            })
            .collect();
        let _lock = backups::locked(self.dir)?;
        let mut listed = backups::read(self.dir)?;
        // Resolved on both sides: one folder listed under two spellings
        // would be two entries, and deleting one leaves the other naming
        // nothing.
        let real = |p: &str| crate::fsx::canonicalize_lax(Path::new(p));
        let new: Vec<BackupEntry> = entries
            .iter()
            .filter(|e| !listed.iter().any(|l| real(&l.path) == real(&e.path)))
            .cloned()
            .collect();
        if !new.is_empty() {
            listed.extend(new);
            backups::write(self.dir, &listed)?;
        }
        for e in &entries {
            self.say(&format!("backup {} ({})", e.path, e.why));
        }
        Ok(())
    }

    /// Step own of a detach: each sandbox's own copy of a file in the
    /// copied prefix takes the key of the file's new path. A copy already
    /// at the new key is never overwritten.
    fn rename_own(&self, j: &SwitchFile) -> Result<()> {
        let base = self.ctx.paths.own_dir();
        for [old, new] in j.own.as_deref().unwrap_or_default() {
            let (o, n) = (Path::new(old), Path::new(new));
            let Some(rest) = o.parent().and_then(|p| p.strip_prefix(&base).ok()) else {
                continue;
            };
            let parts: Vec<&OsStr> = rest.iter().collect();
            let folder = match Folder::open_beneath(&base, &parts, false) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(io_failed("cannot open", o.parent().unwrap_or(&base), &e)),
            };
            let (on, nn) = (
                o.file_name().unwrap_or_default(),
                n.file_name().unwrap_or_default(),
            );
            let has = |x: &OsStr| folder.lstat(x).ok().flatten().is_some();
            match (has(on), has(nn)) {
                (true, false) => {
                    folder
                        .rename(on, &folder, nn)
                        .map_err(|e| io_failed("cannot rename", o, &e))?;
                    self.say(&format!("own copy {old} renamed to {new}"));
                }
                (true, true) => self.say(&format!("own copy {new} exists, {old} is left as it is")),
                _ => {}
            }
        }
        Ok(())
    }

    /// Step move of a to_parallel: each backup listed where a sandbox runs
    /// its own prefix from now on is renamed beside it. A folder another
    /// game of the config runs in is not renamed: it stays where it is and
    /// stays listed there.
    fn set_aside(&self, j: &SwitchFile) -> Result<()> {
        let live = backups::live(self.world, Some(&self.game.id));
        for (old, new) in j.aside.iter().flat_map(|m| m.0.iter()) {
            let (o, n) = (Path::new(old), Path::new(new));
            if live.iter().any(|l| backups::overlaps(l, o)) {
                self.say(&format!(
                    "backup {old} is used by another game; it stays where it is"
                ));
                continue;
            }
            let Some(place) = self.world.places.iter().find(|p| o.starts_with(&p.home)) else {
                continue;
            };
            let rest = o
                .parent()
                .and_then(|p| p.strip_prefix(&place.home).ok())
                .unwrap_or(Path::new(""));
            let parts: Vec<&OsStr> = rest.iter().collect();
            let folder = match Folder::open_beneath(&place.home, &parts, false) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(io_failed("cannot open", o, &e)),
            };
            let (on, nn) = (
                o.file_name().unwrap_or_default(),
                n.file_name().unwrap_or_default(),
            );
            let has = |x: &OsStr| folder.lstat(x).map_err(|e| io_failed("cannot read", o, &e));
            match (has(on)?.is_some(), has(nn)?.is_some()) {
                (true, false) => {
                    folder
                        .rename(on, &folder, nn)
                        .map_err(|e| io_failed("cannot rename", o, &e))?;
                    self.say(&format!("backup {old} set aside as {new}"));
                }
                (true, true) => {
                    let empty = folder
                        .open_dir(on)
                        .and_then(|d| copy::is_empty(&d))
                        .unwrap_or(false);
                    if !empty {
                        return Err(failed(format!("both {old} and {new} exist")));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Step backups of a to_parallel: the list names the backups at their
    /// new place; an entry whose folder is gone is dropped.
    fn relist(&self, j: &SwitchFile) -> Result<()> {
        let _lock = backups::locked(self.dir)?;
        let listed = backups::read(self.dir)?;
        let exists = |p: &str| {
            backups::admitted(self.world, &self.game.id, Some(self.game), p)
                .is_some_and(|s| backups::measure_present(&s))
        };
        let mut kept = Vec::new();
        let real = |p: &str| crate::fsx::canonicalize_lax(Path::new(p));
        for e in &listed {
            // Resolved, as the aside list was chosen.
            let new = j
                .aside
                .iter()
                .flat_map(|m| m.0.iter())
                .find(|(k, _)| real(k) == real(&e.path))
                .map(|(_, v)| v);
            match new {
                None => kept.push(e.clone()),
                Some(v) if exists(v) => {
                    let mut moved = e.clone();
                    moved.path = v.clone();
                    self.say(&format!("backup {v} listed"));
                    kept.push(moved);
                }
                Some(_) if exists(&e.path) => kept.push(e.clone()),
                Some(_) => self.say(&format!("backup {} is gone, dropped from the list", e.path)),
            }
        }
        if kept != listed {
            backups::write(self.dir, &kept)?;
        }
        Ok(())
    }

    /// Step commit: the config takes the change. A to_shared and a detach
    /// run the game on the shared prefix and set the pin; a detach also
    /// drops the desktop's folder and re-roots `own_files` as they are now
    /// (`desktop_appid` and `source` stay). A to_parallel runs it per
    /// sandbox and sets `save_sync`. No commit clears `env`. Every commit
    /// drops `prefix_base`: it is read only in desktop, which no switch
    /// ends in.
    fn commit(&self, j: &SwitchFile) -> Result<()> {
        let id = self.game.id.clone();
        let s = self.world.s(&id);
        let found = config::update(self.ctx, |cfg| {
            let Some(e) = cfg.games.iter_mut().find(|g| g.id == id) else {
                return Ok(false);
            };
            e.prefix_base = PrefixBase::default();
            match j.op {
                JournalOp::ToParallel => {
                    e.prefix_mode = PrefixMode::Parallel;
                    if let Some(Some(sync)) = j.save_sync {
                        e.save_sync = sync;
                    }
                }
                _ => {
                    if j.op == JournalOp::Detach {
                        if let Some(d) = self.desktop_base() {
                            e.own_files = e
                                .own_files
                                .iter()
                                .map(|raw| {
                                    reroot(self.world, &id, raw, &d, &s)
                                        .unwrap_or_else(|| raw.clone())
                                })
                                .collect();
                        }
                        e.prefix_path = String::new();
                    }
                    e.prefix_mode = PrefixMode::Shared;
                    if let Some(pin) = j.pin.as_deref().filter(|p| !p.is_empty()) {
                        e.compat_tool = pin.to_owned();
                    }
                }
            }
            Ok(true)
        })?;
        self.say(if !found {
            "the game is no longer in the config, nothing to commit"
        } else {
            match j.op {
                JournalOp::ToShared => "done, the game runs on the shared prefix",
                JournalOp::Detach => "done, the game runs on its own copy of the desktop's prefix",
                _ => "done, each sandbox runs its own prefix, the shared one stays as the template",
            }
        });
        Ok(())
    }

    /// D as the entry names it now, walked.
    fn desktop_base(&self) -> Option<PathBuf> {
        rows::desktop_folder(self.world, self.game).ok().flatten()
    }
}

/// The file an `own_files` line of `game` names, walked through the fence
/// of a switch ([`World::walk`]); None for a line whose walk is refused.
fn own_file(world: &World, game: &GameId, raw: &str) -> Option<PathBuf> {
    let expanded = world.paths.expand_home(config::trim_space(raw)).ok()?;
    world.walk(game, &expanded).ok()
}

/// `raw` (an `own_files` line of `game`) moved from below `base` (D,
/// walked) to the same place below `new_base`; None for a line outside
/// `base` and for one whose walk is refused: a line reached through a
/// sandbox HOME or a folder of this program names no file below D.
pub(crate) fn reroot(
    world: &World,
    game: &GameId,
    raw: &str,
    base: &Path,
    new_base: &Path,
) -> Option<String> {
    let file = own_file(world, game, raw)?;
    let rest = file.strip_prefix(base).ok()?;
    Some(new_base.join(rest).to_string_lossy().into_owned())
}

/// The own-copy renames of a detach: a file below D moves to the same
/// place below S, each sandbox's own copy of it to the new path's key.
pub(crate) fn own_moves(
    ctx: &Ctx,
    world: &World,
    game: &Game,
    base: &Path,
) -> (Vec<[String; 2]>, Vec<String>) {
    let s = world.s(&game.id);
    let mut moves = Vec::new();
    let mut files = Vec::new();
    let raw = world
        .cfg
        .games
        .iter()
        .find(|g| g.id == game.id)
        .map(|g| g.own_files.clone())
        .unwrap_or_default();
    for line in raw {
        match reroot(world, &game.id, &line, base, &s).zip(own_file(world, &game.id, &line)) {
            Some((new, old_file)) => {
                for p in &world.places {
                    moves.push([
                        own::copy_path(&ctx.paths, &p.sid, &game.id, &old_file)
                            .to_string_lossy()
                            .into_owned(),
                        own::copy_path(&ctx.paths, &p.sid, &game.id, Path::new(&new))
                            .to_string_lossy()
                            .into_owned(),
                    ]);
                }
                files.push(new);
            }
            None => files.push(line),
        }
    }
    (moves, files)
}

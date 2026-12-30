//! One carry in one sandbox HOME: the record read, each game settled,
//! set aside, held, kept or moved, and the record written.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::session_files::{GameAppidsFile, Loose, MovingAppid};
use podstage_proto::{Code, Sid};

use super::{
    COMPATDATA, CarryReport, appids_bytes, carried, prefix_stamp, read_appids, read_stamp,
};
use super::{GAME_APPIDS, write_home_file};
use crate::config::SANDBOX_HOME;
use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind as Entry, canonicalize_lax};
use crate::games::model::Game;
use crate::prefix::backups::Listed;
use crate::prefix::{self, backups, desktop};
use crate::run::Ctx;
use crate::saves::engine::{names_root_read, rebase};
use crate::saves::plan;

/// The session root of the own prefix at `appid`, as identities name it.
fn session_root(appid: u64) -> PathBuf {
    PathBuf::from(format!("{SANDBOX_HOME}/{COMPATDATA}/{appid}/pfx"))
}

/// The save vault of `game` seen from sandbox `sid`
/// ([`plan::vault_dir`]): another choice than the session's reads a vault
/// the session does not sync.
fn vault_of(ctx: &Ctx, sid: &Sid, game: &Game) -> PathBuf {
    plan::vault_dir(&ctx.paths, sid, game)
}

/// What [`State::movable`] decides for one game.
enum Go {
    /// Nothing to move; the record takes the new appid.
    Nothing,
    /// Held; the record keeps the old appid.
    Hold,
    Move,
}

/// A carry held for the next call: the record keeps the old appid.
pub(super) struct Held {
    pub code: Code,
    /// Why, without the game: "a desktop process uses <folder> (pid N)".
    pub why: String,
}

/// What [`carry_in`] did: the lines, and the games it held by id.
pub(super) struct Carried {
    pub report: CarryReport,
    pub held: BTreeMap<String, Held>,
}

/// Carries `games` in the sandbox `sid` at `home` and writes the record;
/// `all` is every game of the config. The record is written also when a
/// carry fails: the moves done stay recorded.
pub(super) fn carry_in(
    ctx: &Ctx,
    sid: &Sid,
    home: &Path,
    games: &[&Game],
    all: &[Game],
) -> Result<Carried> {
    let last = match read_appids(home) {
        Ok(last) => last,
        Err(e) => return Ok(unread(games, &e)),
    };
    let listed: BTreeSet<&str> = all
        .iter()
        .chain(games.iter().copied())
        .map(|g| g.id.as_str())
        .collect();
    let record = last
        .appids
        .iter()
        .filter(|(k, _)| listed.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let moving = match &last.moving {
        Some(Loose::Typed(m)) => m
            .iter()
            .filter(|(k, _)| listed.contains(k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        _ => BTreeMap::new(),
    };
    let taken: BTreeSet<u64> = all
        .iter()
        .chain(games.iter().copied())
        .map(|g| u64::from(g.appid()))
        .collect();
    let mut st = State {
        ctx,
        sid,
        home,
        compat: home.join(COMPATDATA),
        record,
        moving,
        written: last,
        report: CarryReport::default(),
        held: BTreeMap::new(),
    };
    let done = games.iter().try_for_each(|g| st.carry(g, &taken));
    let wrote = st.write();
    done?;
    wrote?;
    Ok(Carried {
        report: st.report,
        held: st.held,
    })
}

/// Every carried game of `games` held because the record does not read; no
/// prefix moves and nothing is written.
fn unread(games: &[&Game], e: &Error) -> Carried {
    let mut report = CarryReport::default();
    let mut held = BTreeMap::new();
    for g in games.iter().filter(|g| carried(g)) {
        let why = format!("the shortcut id record does not read: {}", e.detail);
        report
            .problems
            .push(format!("{}: prefix moves at the next start, {why}", g.id));
        held.insert(g.id.as_str().to_owned(), Held { code: e.code, why });
    }
    Carried { report, held }
}

struct State<'a> {
    ctx: &'a Ctx,
    sid: &'a Sid,
    home: &'a Path,
    /// `compatdata` below the HOME, as a path for messages and reads.
    compat: PathBuf,
    record: BTreeMap<String, Loose<u64>>,
    moving: BTreeMap<String, Loose<MovingAppid>>,
    /// The record as it is on disk.
    written: GameAppidsFile,
    report: CarryReport,
    held: BTreeMap<String, Held>,
}

impl State<'_> {
    fn carry(&mut self, g: &Game, taken: &BTreeSet<u64>) -> Result<()> {
        let id = g.id.as_str().to_owned();
        if let Some(why) = prefix::left_out(self.ctx, g) {
            if carried(g) {
                self.hold(g, Code::MoveUnfinished, why);
            }
            return Ok(());
        }
        let mut prev = match self.record.get(&id) {
            Some(Loose::Typed(appid)) => Some(*appid),
            _ => None,
        };
        if self.moving.contains_key(&id)
            && let Some(at) = self.settle(g)?
        {
            self.record.insert(id.clone(), Loose::Typed(at));
            prev = Some(at);
        }
        let now = u64::from(g.appid());
        if carried(g)
            && let Some(old) = prev
            && old != now
        {
            // Read once for both places: unread, a backup at the target
            // reads as Steam's folder and keeps the move, one at the old
            // appid moves into the live slot.
            let listed = match backups::list(self.ctx, &g.id) {
                Ok(listed) => listed,
                Err(e) => {
                    self.hold(g, e.code, format!("its backups do not read: {}", e.detail));
                    return Ok(());
                }
            };
            if !self.set_aside(g, now, &listed)? {
                return Ok(());
            }
            let go = if taken.contains(&old) {
                Go::Nothing
            } else {
                self.movable(g, old, now, &listed)?
            };
            match go {
                Go::Hold => return Ok(()),
                Go::Nothing => {}
                Go::Move => self.move_folder(g, old, now)?,
            }
        }
        self.record.insert(id, Loose::Typed(now));
        Ok(())
    }

    /// Holds `g`'s carry for the next call, with a line.
    fn hold(&mut self, g: &Game, code: Code, why: String) {
        self.report
            .problems
            .push(format!("{}: prefix moves at the next start, {why}", g.id));
        self.held
            .insert(g.id.as_str().to_owned(), Held { code, why });
    }

    /// `compatdata` opened beneath the HOME with no link followed; None
    /// when it does not exist.
    fn compat_folder(&self) -> Result<Option<Folder>> {
        let parts: Vec<&OsStr> = Path::new(COMPATDATA).iter().collect();
        match Folder::open_beneath(self.home, &parts, false) {
            Ok(folder) => Ok(Some(folder)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::io("open", &self.compat, &e)),
        }
    }

    /// Sets a backup of `g` listed at its prefix at `now` aside
    /// ([`backups::set_aside`]): left in place, the sandbox runs that old
    /// prefix as its live one, the own prefix stays at the old appid and
    /// the list offers a live folder, silently. The list is read unlocked
    /// first, its lock taken only for a backup at the target: held for any
    /// delete, the start would seed the new appid and the own prefix would
    /// stay at the old one for good. False, with a line, while a delete of
    /// a backup holds the lock or the list does not read: the carry waits
    /// for the next call.
    fn set_aside(&mut self, g: &Game, now: u64, listed: &[Listed]) -> Result<bool> {
        let dst = self.compat.join(now.to_string());
        let dst_text = dst.to_string_lossy().into_owned();
        // Resolved on both sides, as `movable` compares: a backup listed
        // under another spelling of the HOME is the same folder.
        let dst_real = canonicalize_lax(&dst);
        if !listed
            .iter()
            .any(|l| canonicalize_lax(Path::new(&l.entry.path)) == dst_real)
        {
            return Ok(true);
        }
        match backups::set_aside(self.ctx, g, self.sid) {
            Ok(Some(new)) => {
                self.report
                    .problems
                    .push(format!("{}: backup {dst_text} set aside as {new}", g.id));
                Ok(true)
            }
            Ok(None) => {
                self.report.problems.push(format!(
                    "{}: backup {dst_text} is gone, dropped from the list",
                    g.id
                ));
                Ok(true)
            }
            Err(e) if e.code == Code::Busy => {
                self.hold(g, Code::Busy, "a backup of it is being deleted".to_owned());
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// Whether the folder at appid `old` moves to `now`.
    fn movable(&mut self, g: &Game, old: u64, now: u64, listed: &[Listed]) -> Result<Go> {
        let Some(compat) = self.compat_folder()? else {
            return Ok(Go::Nothing);
        };
        let (src_name, dst_name) = (old.to_string(), now.to_string());
        let (src, dst) = (self.compat.join(&src_name), self.compat.join(&dst_name));
        let is_dir = match compat
            .lstat(OsStr::new(&src_name))
            .map_err(|e| Error::io("look at", &src, &e))?
        {
            Some(m) if m.kind == Entry::Dir => true,
            Some(m) if m.kind == Entry::Link => fs::metadata(&src).is_ok_and(|m| m.is_dir()),
            _ => false,
        };
        if !is_dir {
            return Ok(Go::Nothing);
        }
        // A listed backup at the old appid stays: moved, the list would
        // measure an empty path and a later switch to parallel would no
        // longer set it aside.
        // Resolved as `set_aside` compares: one rule for both lists.
        let src_real = canonicalize_lax(&src);
        if listed
            .iter()
            .any(|l| canonicalize_lax(Path::new(&l.entry.path)) == src_real)
        {
            return Ok(Go::Nothing);
        }
        let empty_dir = match compat
            .lstat(OsStr::new(&dst_name))
            .map_err(|e| Error::io("look at", &dst, &e))?
        {
            None => true,
            Some(m) if m.kind == Entry::Dir => compat
                .open_dir(OsStr::new(&dst_name))
                .and_then(|d| d.names())
                .map_err(|e| Error::io("list", &dst, &e))?
                .is_empty(),
            Some(_) => false,
        };
        if !empty_dir {
            self.report.problems.push(format!(
                "{}: prefix {} kept, {} already exists",
                g.id,
                src.display(),
                dst.display()
            ));
            return Ok(Go::Nothing);
        }
        if let Some((_, pid)) = desktop::users(self.ctx, std::slice::from_ref(&src)).first() {
            let why = format!("a desktop process uses {} (pid {pid})", src.display());
            self.hold(g, Code::DesktopUsesPrefix, why);
            return Ok(Go::Hold);
        }
        Ok(Go::Move)
    }

    /// The move under way on disk first, then the rename (over an empty
    /// folder in one step), the sync of `compatdata`, then the identities.
    fn move_folder(&mut self, g: &Game, old: u64, now: u64) -> Result<()> {
        let id = g.id.as_str().to_owned();
        let (src_name, dst_name) = (old.to_string(), now.to_string());
        let src = self.compat.join(&src_name);
        let compat = self.compat_folder()?.ok_or_else(|| {
            Error::new(Code::NotFound, format!("{} is gone", self.compat.display()))
        })?;
        let ino = compat
            .lstat(OsStr::new(&src_name))
            .map_err(|e| Error::io("look at", &src, &e))?
            .map_or(0, |m| m.ino);
        let entry = (old, now, ino, prefix_stamp(&compat, OsStr::new(&src_name)));
        self.moving.insert(id.clone(), Loose::Typed(entry));
        self.write()?;
        crate::fsx::failpoint::reached("carry rename", &src);
        if let Err(e) = compat.replace(OsStr::new(&src_name), OsStr::new(&dst_name)) {
            self.moving.remove(&id);
            return Err(Error::io("move", &src, &e));
        }
        compat
            .sync()
            .map_err(|e| Error::io("sync", &self.compat, &e))?;
        self.report.moved.push(g.name.clone());
        self.rebase_saves(g, old, now);
        Ok(())
    }

    /// Finishes `g`'s move under way, left by a kill: the new appid when
    /// the folder sits there and not at the old one, its identities
    /// rebased; None, the entry dropped, when it did not move.
    ///
    /// The moved folder: the entry's inode at the new appid, and its stamp
    /// or the agreed state of the vault already on the new root
    /// ([`names_root_read`]; the rebase writes the state first, only after
    /// the rename). The inode alone could match another folder made there
    /// (a freed inode goes to the next entry); the stamp alone changes with
    /// a Wine run there before this call; a snapshot's identity on the new
    /// root can be left from an earlier period at that appid. Left open: a
    /// kill between the rename and the state's rebase, then a Wine run
    /// there. The entry goes and the identities stay on the old root,
    /// silently: the next sync takes the pairs for new (both sides kept),
    /// the snapshots from before the rename stop restoring.
    fn settle(&mut self, g: &Game) -> Result<Option<u64>> {
        let id = g.id.as_str();
        let entry = match self.moving.get(id) {
            Some(Loose::Typed(entry)) => Some(*entry),
            _ => None,
        };
        let proven = match entry {
            Some(entry) => self.proven(g, entry)?,
            None => false,
        };
        let (Some((old, new, _, _)), true) = (entry, proven) else {
            self.moving.remove(id);
            return Ok(None);
        };
        self.rebase_saves(g, old, new);
        Ok(Some(new))
    }

    /// Whether the move `entry` of `g` is done. An error, the entry kept,
    /// when a needed answer cannot be read: no answer is never read as
    /// "did not move", the entry is the only proof of the move.
    fn proven(&self, g: &Game, (old, new, ino, stamp): MovingAppid) -> Result<bool> {
        let Some(compat) = self.compat_folder()? else {
            return Ok(false);
        };
        let look = |appid: u64| {
            let name = appid.to_string();
            compat
                .lstat(OsStr::new(&name))
                .map_err(|e| Error::io("look at", &self.compat.join(&name), &e))
        };
        if look(old)?.is_some() || !look(new)?.is_some_and(|m| m.ino == ino) {
            return Ok(false);
        }
        let dir = self.compat.join(new.to_string());
        let unread = match read_stamp(&compat, OsStr::new(&new.to_string())) {
            Ok(now) if now == stamp => return Ok(true),
            Ok(_) => None,
            Err(e) => Some(Error::io("read", &dir, &e)),
        };
        let vault = vault_of(self.ctx, self.sid, g);
        if names_root_read(&vault, &session_root(new).to_string_lossy())? {
            return Ok(true);
        }
        unread.map_or(Ok(false), Err)
    }

    /// The identities of `g`'s vault from appid `old` to `new`, once the
    /// folder sits at `new`; the entry under way goes when that worked. A
    /// vault that cannot be written keeps its identities and the entry,
    /// with a line: the next sync takes the pairs for new (both sides
    /// kept), the next call tries again.
    fn rebase_saves(&mut self, g: &Game, old: u64, new: u64) {
        let vault = vault_of(self.ctx, self.sid, g);
        match rebase(self.ctx, &vault, &[(session_root(old), session_root(new))]) {
            Ok(()) => {
                self.moving.remove(g.id.as_str());
            }
            Err(e) => self.report.problems.push(format!(
                "{}: save records in {} keep the old shortcut id, {}; the next sync takes \
                 the pairs for new, the next start tries again",
                g.id,
                vault.display(),
                e.detail
            )),
        }
    }

    /// Writes the record when it differs from the one on disk; the write
    /// syncs the folder, so a move recorded under way is on disk before
    /// its rename.
    fn write(&mut self) -> Result<()> {
        let out = GameAppidsFile {
            appids: self.record.clone(),
            moving: (!self.moving.is_empty()).then(|| Loose::Typed(self.moving.clone())),
        };
        if out == self.written {
            return Ok(());
        }
        write_home_file(self.home, GAME_APPIDS, &appids_bytes(&out)?)?;
        self.written = out;
        Ok(())
    }
}

//! The appid carry (R-GAM-21, R-PFX-05): a sandbox's own prefix of a
//! parallel proton game follows the game to its new shortcut appid (a
//! rename, another start file), at every start and right after the write
//! that changed the appid. Missed, Steam makes an empty prefix at the new
//! appid and the saves in the old one go unused, silently.
//!
//! `game-appids.json` in the sandbox HOME keeps the last appid per game
//! id and, under `~moving`, the moves under way: old appid, new appid, the
//! moved folder's inode and its prefix stamp. Every file and folder of the
//! HOME is reached beneath it with no link followed: a session writes
//! there, and a link it left would move or write a folder elsewhere.

mod state;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path};

use podstage_proto::session_files::limits::GAME_APPIDS_FILE_BYTES;
use podstage_proto::session_files::paths::GAME_APPIDS;
use podstage_proto::session_files::{GameAppidsFile, Loose};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{self, Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind as Entry};
use crate::games::model::{self, Game, Kind, PrefixMode, Roots};
use crate::locks::{self, SESSION_WAIT};
use crate::prefix::{self, Pfx};
use crate::run::Ctx;
use crate::sandbox;
use crate::saves::text::json_indent1;
use state::carry_in;

/// Steam's folder below a HOME.
pub(crate) const STEAM_DIR: &str = ".local/share/Steam";
/// Steam's per-app compat data below a HOME.
pub(crate) use crate::games::model::COMPATDATA;

/// What one carry did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CarryReport {
    /// The names of the games whose prefix moved, in the order given.
    pub moved: Vec<String>,
    /// One line per move held, kept or not settled and per backup set
    /// aside or dropped from the list.
    pub problems: Vec<String>,
}

impl CarryReport {
    /// The log lines: the moves, then the problems.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.moved.is_empty() {
            out.push(format!(
                "Proton prefix moved to the new shortcut id: {}",
                self.moved.join(", ")
            ));
        }
        out.extend(self.problems.iter().cloned());
        out
    }
}

/// Moves the own prefix of each carried game of `games` in sandbox `sid`
/// to the game's current shortcut appid. `games` are the games of this
/// start (or the one game a rename changed); the record keeps the appid of
/// every game of the config, hidden and left out included, and drops ids
/// the config no longer lists. The caller holds the session lock of `sid`
/// and no session of it runs.
///
/// A carried game is a parallel proton game without a prefix in `env`; any
/// other game only records its appid. A changed appid moves the folder
/// unless the old appid is a game of the config now (that prefix is the
/// other game's), the old folder is a listed backup, or a non-empty entry
/// sits at the new appid (kept, reported; an empty folder there is
/// replaced). A backup listed at the new appid is set aside first. A
/// desktop process running Wine in the old folder holds the move and the
/// record keeps the old appid: the next call carries. A game whose prefix
/// change did not finish keeps its old appid too.
///
/// Order per game: the move under way into the record (synced), the
/// rename, the sync of `compatdata`, the vault's identities
/// (`saves::engine::rebase`, `state.json` first), the record. Identities
/// follow the folder, never lead it: rebased onto a folder no sync ran on,
/// the agreed state would mirror that folder's saves over the host's,
/// silently. A kill after the rename is finished by the next call, which
/// settles the move under way on its inode plus its stamp or the agreed
/// state; a folder or state it cannot read is `Err` with the move under
/// way kept. A failed rename is `Err` after the record is written with
/// the moves done: the start stops before its container runs.
pub fn run(ctx: &Ctx, sid: &Sid, games: &[&Game]) -> Result<CarryReport> {
    let (cfg, all) = load(ctx)?;
    let sc = cfg
        .sandboxes
        .iter()
        .find(|s| &s.name == sid)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no sandbox {sid}")))?;
    let home = cfg.home_dir(&ctx.paths, sc)?;
    Ok(carry_in(ctx, sid, &home, games, &all)?.report)
}

/// Carries `game`'s own prefix to its new appid in every sandbox of the
/// config now, right after the write that changed the appid from
/// `old_appid` to `new_appid`: a prefix switch before a sandbox's next
/// start would look for the prefix at the new appid and miss it, silently.
/// A sandbox whose session lock is busy, whose session runs, whose Steam
/// is open, or where podman does not answer keeps its carry for its next
/// start, and so does a game whose prefix change did not finish. A sandbox
/// without a Steam folder holds no `compatdata` and is left alone: writing
/// the record there would make its HOME, and a HOME reads as set up.
/// Returns the log lines (each also logged); never fails: the write is
/// done, the start carries what is left.
pub fn after_rename(ctx: &Ctx, old_appid: u32, new_appid: u32, game: &Game) -> Vec<String> {
    let mut lines = Vec::new();
    if old_appid == new_appid || !carried(game) {
        return lines;
    }
    let later = |why: &str| {
        format!(
            "{}: prefix moves at each sandbox's next start, {why}",
            game.name
        )
    };
    if let Some(why) = prefix::left_out(ctx, game) {
        lines.push(later(&why));
    } else {
        match load(ctx) {
            Err(e) => lines.push(later(&e.detail)),
            Ok((cfg, all)) => {
                for sc in &cfg.sandboxes {
                    lines.extend(carry_now(ctx, &cfg, sc, game, &all));
                }
            }
        }
    }
    for line in &lines {
        log::info!("{line}");
    }
    lines
}

/// [`after_rename`] in sandbox `sid`.
fn carry_now(
    ctx: &Ctx,
    cfg: &Config,
    sc: &SandboxConfig,
    game: &Game,
    all: &[Game],
) -> Vec<String> {
    let sid = &sc.name;
    let later = |why: &str| {
        vec![format!(
            "{}: prefix in {sid} moves at its next start, {why}",
            game.name
        )]
    };
    let home = match cfg.home_dir(&ctx.paths, sc) {
        Ok(home) => home,
        Err(e) => return later(&e.detail),
    };
    match steam_folder(&home) {
        Ok(true) => {}
        Ok(false) => return Vec::new(),
        Err(e) => return later(&e.detail),
    }
    let carried = (|| {
        let _lock = locks::sandbox(ctx, sid, SESSION_WAIT).map_err(|e| {
            if e.code == Code::Busy {
                Error::new(Code::Busy, "a session of it is starting or stopping")
            } else {
                e
            }
        })?;
        sandbox::require_stopped(ctx, sid)?;
        sandbox::steam_closed(ctx, sid, &home)?;
        carry_in(ctx, sid, &home, &[game], all).map(|c| c.report)
    })();
    match carried {
        Ok(report) => report
            .lines()
            .into_iter()
            .map(|line| format!("{sid}: {line}"))
            .collect(),
        Err(e) => later(&e.detail),
    }
}

/// The carry each sandbox's next start would do first, for `game` before
/// a prefix switch (to shared, to parallel, detach) looks at the
/// sandboxes' folders. A rename saved while a sandbox was blocked leaves
/// its own prefix at the old appid until then: looked for at the new one,
/// a switch to shared misses it and starts the game empty or from another
/// sandbox, that prefix unused and unlisted. A game the carry does not
/// move records its new appid: kept old, the first start after a later
/// switch to parallel would carry a stale folder there into the live one.
/// All silently.
///
/// A carry held in a sandbox refuses the switch with its reason
/// (`DesktopUsesPrefix` for a desktop process in the old folder, `Busy`
/// while a backup listed at the target is being deleted, the list's code
/// when the backups do not read, `MoveUnfinished`); the carries of the
/// sandboxes before it are done and logged. The backups lock is asked only
/// for a backup listed at the target: a delete of another backup never
/// refuses the switch. A sandbox without a Steam folder holds no
/// `compatdata` and is skipped: writing the record there would make its
/// HOME, and a HOME reads as set up. Returns the lines, each also logged.
/// The caller holds the session lock and checked that no session runs and
/// no Steam is open. Only for a fresh prefix change: a change that did not
/// finish keeps the appid it recorded.
pub fn before_switch(ctx: &Ctx, cfg: &Config, game: &Game) -> Result<Vec<String>> {
    let all = model::all(cfg, &Roots::resolve(&ctx.paths))?;
    let mut lines = Vec::new();
    for sc in &cfg.sandboxes {
        let sid = &sc.name;
        let home = cfg.home_dir(&ctx.paths, sc)?;
        if !steam_folder(&home)? {
            continue;
        }
        let done = carry_in(ctx, sid, &home, &[game], &all).map_err(|e| {
            Error::new(
                e.code,
                format!(
                    "the prefix of {} in {sid} did not move to its new shortcut id: {}",
                    game.name, e.detail
                ),
            )
        })?;
        for line in done.report.lines() {
            let line = format!("{sid}: {line}");
            log::info!("{line}");
            lines.push(line);
        }
        if let Some(held) = done.held.get(game.id.as_str()) {
            let detail = if held.code == Code::DesktopUsesPrefix {
                format!(
                    "{}, the prefix of {} in {sid} at its old shortcut id; close it and try again",
                    held.why, game.name
                )
            } else {
                format!(
                    "the prefix of {} in {sid} cannot move to its new shortcut id: {}",
                    game.name, held.why
                )
            };
            return Err(Error::new(held.code, detail));
        }
    }
    Ok(lines)
}

/// Drops removed game `game` from the appid record of every sandbox of
/// the config. Kept, a later game under that id reads as the removed one
/// renamed and its first start moves the removed game's prefix to it,
/// silently. A game the config still lists keeps its record: cleared, its
/// next start takes it for new and leaves its prefix at the old appid. A
/// sandbox without a Steam folder is left alone: writing the record would
/// make its HOME, and a HOME reads as set up. Runs without the session
/// lock: a start of that sandbox at the same moment can write the id back
/// or lose its own record update; its next start records again, no prefix
/// moves. Logs a failure per sandbox and goes on; never fails: the remove
/// is written, a failure here would leave its cleanup undone.
pub fn forget(ctx: &Ctx, game: &GameId) {
    let cfg = match config::load(ctx) {
        Ok(cfg) => cfg,
        Err(e) => {
            log::info!("appid records of {game} not cleared, {}", e.detail);
            return;
        }
    };
    if cfg.games.iter().any(|g| &g.id == game) {
        return;
    }
    for sc in &cfg.sandboxes {
        let done = cfg
            .home_dir(&ctx.paths, sc)
            .and_then(|home| forget_in(&home, game));
        if let Err(e) = done {
            log::info!(
                "{}: appid record of {game} not cleared, {}",
                sc.name,
                e.detail
            );
        }
    }
}

fn forget_in(home: &Path, game: &GameId) -> Result<()> {
    if !steam_folder(home)? {
        return Ok(());
    }
    let mut file = read_appids(home)?;
    let mut hit = false;
    if let Some(Loose::Typed(moving)) = &mut file.moving
        && moving.remove(game.as_str()).is_some()
    {
        hit = true;
        if moving.is_empty() {
            file.moving = None;
        }
    }
    hit |= file.appids.remove(game.as_str()).is_some();
    if !hit {
        return Ok(());
    }
    let bytes = appids_bytes(&file)?;
    if read_home_file(home, GAME_APPIDS, GAME_APPIDS_FILE_BYTES).as_deref() == Some(&bytes) {
        return Ok(());
    }
    write_home_file(home, GAME_APPIDS, &bytes)
}

/// `game` runs in the sandbox's `compatdata/<shortcut appid>`: a parallel
/// proton game without a prefix in `env`. Any other proton game's folder
/// there is a listed backup or a leftover.
pub fn carried(game: &Game) -> bool {
    game.kind == Kind::Proton
        && game.prefix().mode() == PrefixMode::Parallel
        && !game.prefix().from_env()
}

/// The newest mtime in nanoseconds of the files at the top of compat
/// folder `name` of `compat` and of its `pfx`, links not followed: both
/// folders are opened by name below `compat` (a session writes the
/// prefix), an entry that is a link counts as no file. 0 for none. Proton
/// and umu-run rewrite `pfx.lock` and the registry there on every run; a
/// rename keeps the times. What cannot be read counts as no file.
pub(crate) fn prefix_stamp(compat: &Folder, name: &OsStr) -> i64 {
    newest_mtime(compat, name, false).unwrap_or(0)
}

/// [`prefix_stamp`] as an answer: an error for a folder or file that is
/// there but cannot be read, or a link where a folder is needed other
/// than umu-run's own `pfx` ([`pfx_in`], also by a name from before a
/// carry); a missing `pfx` counts as empty.
pub(crate) fn read_stamp(compat: &Folder, name: &OsStr) -> io::Result<i64> {
    newest_mtime(compat, name, true)
}

/// The `pfx` of prefix folder `top`, a compat folder of a sandbox HOME, by
/// [`prefix::pfx_of`]. umu-run names the folder by its session path and
/// never rewrites an existing link; a carry renames the folder: a link to
/// any compat folder of the HOME by its session or its host path (the
/// folder's name now or before a carry) is its own. Without that, the
/// strict stamp of a renamed umu prefix is an error, and the move under
/// way stops every later start.
pub(crate) fn pfx_in(top: &Folder) -> io::Result<Pfx> {
    let session = Path::new(config::SANDBOX_HOME).join(COMPATDATA);
    let host = top.real_path()?;
    let compat = |t: &Path, dir: Option<&Path>| {
        t.parent() == dir && matches!(t.components().next_back(), Some(Component::Normal(_)))
    };
    prefix::pfx_of(top, &|t| {
        compat(t, Some(session.as_path())) || compat(t, host.parent())
    })
}

fn newest_mtime(compat: &Folder, name: &OsStr, strict: bool) -> io::Result<i64> {
    let mut newest = 0;
    let skip = |e: &io::Error| !strict || e.kind() == io::ErrorKind::NotFound;
    let top = match compat.open_dir(name) {
        Ok(dir) => dir,
        Err(e) if skip(&e) => return Ok(0),
        Err(e) => return Err(e),
    };
    let other = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "pfx is another link or no folder",
        )
    };
    let pfx = match pfx_in(&top).and_then(|p| match p {
        Pfx::Folder => top.open_dir(OsStr::new("pfx")).map(Some),
        Pfx::Home | Pfx::Missing => Ok(None),
        Pfx::Other => Err(other()),
    }) {
        Ok(dir) => dir,
        Err(e) if skip(&e) => None,
        Err(e) => return Err(e),
    };
    for d in std::iter::once(&top).chain(pfx.as_ref()) {
        let names = match d.names() {
            Ok(names) => names,
            Err(e) if skip(&e) => continue,
            Err(e) => return Err(e),
        };
        for entry in names {
            let meta = match d.lstat(&entry) {
                Ok(Some(meta)) => meta,
                Ok(None) => continue,
                Err(_) if !strict => continue,
                Err(e) => return Err(e),
            };
            if meta.kind == Entry::Regular {
                let ns = meta
                    .mtime
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX));
                newest = newest.max(ns);
            }
        }
    }
    Ok(newest)
}

/// File `rel` below `home`, its folders opened with no link followed;
/// None when it is missing, no regular file, larger than `limit` or
/// cannot be read.
pub(crate) fn read_home_file(home: &Path, rel: &str, limit: u64) -> Option<Vec<u8>> {
    let (dirs, name) = split(rel);
    let folder = Folder::open_beneath(home, &dirs, false).ok()?;
    folder.read_regular(name, limit).ok().flatten()
}

/// Writes file `rel` below `home` atomically, mode 0644, its folders
/// opened (made when missing) with no link followed.
pub(crate) fn write_home_file(home: &Path, rel: &str, bytes: &[u8]) -> Result<()> {
    let (dirs, name) = split(rel);
    let path = home.join(rel);
    Folder::open_beneath(home, &dirs, true)
        .and_then(|folder| folder.write_atomic(name, 0o644, |f| f.write_all(bytes)))
        .map_err(|e| Error::io("write", &path, &e))
}

fn split(rel: &str) -> (Vec<&OsStr>, &OsStr) {
    let mut parts: Vec<&OsStr> = Path::new(rel).iter().collect();
    let name = parts.pop().unwrap_or_default();
    (parts, name)
}

/// The config and every game of it, parsed.
fn load(ctx: &Ctx) -> Result<(Config, Vec<Game>)> {
    let cfg = config::load(ctx)?;
    let all = model::all(&cfg, &Roots::resolve(&ctx.paths))?;
    Ok((cfg, all))
}

/// Whether `home` holds a Steam folder (a link to one counts); an answer
/// other than "there" or "not there" is an error.
fn steam_folder(home: &Path) -> Result<bool> {
    let path = home.join(STEAM_DIR);
    match fs::metadata(&path) {
        Ok(meta) => Ok(meta.is_dir()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::io("look at", &path, &e)),
    }
}

/// The record of `home`; empty when it is missing. One that is there and
/// does not read is an error, never the empty record: read as empty, no
/// prefix moves and the write replaces the old appids, so a prefix at an old
/// appid stays there unused, silently.
fn read_appids(home: &Path) -> Result<GameAppidsFile> {
    let path = home.join(GAME_APPIDS);
    let bytes = fsx::beneath::read(home, Path::new(GAME_APPIDS), GAME_APPIDS_FILE_BYTES)
        .map_err(|e| Error::io("read", &path, &e))?;
    let Some(bytes) = bytes else {
        return Ok(GameAppidsFile {
            appids: BTreeMap::new(),
            moving: None,
        });
    };
    serde_json::from_slice(&bytes).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("{} is not valid: {e}", path.display()),
        )
    })
}

/// The record as the reference writes it: indent 1, keys sorted, a final
/// newline.
fn appids_bytes(file: &GameAppidsFile) -> Result<Vec<u8>> {
    let mut bytes = json_indent1(file)
        .map_err(|e| Error::new(Code::Internal, format!("cannot write JSON: {e}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs::{self, File};
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use super::{prefix_stamp, read_stamp};
    use crate::fsx::Folder;

    fn touch(path: &Path, secs: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = File::create(path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    }

    fn stamp(compat: &Path, name: &str) -> (i64, bool) {
        let folder = Folder::open_beneath(compat, &[], false).unwrap();
        let name = OsStr::new(name);
        (
            prefix_stamp(&folder, name),
            read_stamp(&folder, name).is_ok(),
        )
    }

    /// The stamps read the prefix below `compatdata` with no link
    /// followed: a `pfx` or a prefix folder that is a link counts no file
    /// of the folder it points at, and the strict read refuses it.
    #[test]
    fn test_prefix_stamps_count_nothing_through_a_planted_link() {
        podstage_testkit::covers!("F-GAM-10", "F-GAM-11", "F-SAV-12");
        let dir = tempfile::Builder::new().prefix("carry-").tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (compat, outside) = (root.join("compatdata"), root.join("outside"));
        touch(&outside.join("pfx/user.reg"), 2_000_000_000);
        touch(&compat.join("480/pfx/user.reg"), 1_000);
        touch(&compat.join("480/pfx.lock"), 500);
        assert_eq!(stamp(&compat, "480"), (1_000_000_000_000, true));

        fs::remove_dir_all(compat.join("480/pfx")).unwrap();
        symlink(outside.join("pfx"), compat.join("480/pfx")).unwrap();
        assert_eq!(stamp(&compat, "480"), (500_000_000_000, false));

        symlink(&outside, compat.join("620")).unwrap();
        assert_eq!(stamp(&compat, "620"), (0, false));
    }

    /// umu-run's own layout: `pfx` a link to the prefix folder itself, by
    /// its path in the session or on the host, or `pfx -> .` as podstage
    /// writes it after a move. It holds the folder's own files: both
    /// stamps read the folder, the strict one answers.
    #[test]
    fn test_prefix_stamps_read_umus_own_pfx_link() {
        podstage_testkit::covers!("F-GAM-10", "F-SAV-11", "F-SAV-12");
        let dir = tempfile::Builder::new().prefix("carry-").tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let compat = root.join("compatdata");
        touch(&compat.join("480/drive_c/a"), 700);
        touch(&compat.join("480/user.reg"), 900);
        let in_session = Path::new(crate::config::SANDBOX_HOME)
            .join(super::COMPATDATA)
            .join("480");
        for target in [
            Path::new("."),
            Path::new("./"),
            &in_session,
            &compat.join("480"),
        ] {
            let _ = fs::remove_file(compat.join("480/pfx"));
            symlink(target, compat.join("480/pfx")).unwrap();
            assert_eq!(stamp(&compat, "480"), (900_000_000_000, true), "{target:?}");
        }
        // A carry renamed the folder from 620: umu's link keeps the old
        // name, by either spelling. It is still the folder's own.
        for target in [in_session.with_file_name("620"), compat.join("620")] {
            fs::remove_file(compat.join("480/pfx")).unwrap();
            symlink(&target, compat.join("480/pfx")).unwrap();
            assert_eq!(stamp(&compat, "480"), (900_000_000_000, true), "{target:?}");
        }
        // Any other link is no prefix folder of this HOME.
        for target in [
            in_session.with_file_name("620/sub"),
            in_session.parent().unwrap().with_file_name("other"),
            root.join("elsewhere/620"),
        ] {
            fs::remove_file(compat.join("480/pfx")).unwrap();
            symlink(&target, compat.join("480/pfx")).unwrap();
            assert_eq!(
                stamp(&compat, "480"),
                (900_000_000_000, false),
                "{target:?}"
            );
        }
    }
}

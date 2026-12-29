//! The session files the runner reads and writes (session files level 1):
//! `games.json` in, `playing.json`, `played.json`, `refused.json`,
//! `saves-elsewhere.json` and the build record out. Each lies below its
//! root (the sandbox HOME, a game's folder) and is opened beneath it with
//! no link followed. A write that fails is logged and never stops the
//! game: the next start or a reader's fallback covers it.

use std::ffi::OsStr;
use std::path::Path;

use podstage_proto::session_files::limits::{
    GAMES_FILE_BYTES, LOCK_HOLDER_FILE_BYTES, PLAYED_FILE_BYTES, PLAYING_FILE_BYTES,
    SAVES_ELSEWHERE_FILE_BYTES,
};
use podstage_proto::session_files::paths::{
    GAMES, HOLDER_SUFFIX, LOCK_SUFFIX, PLAYED, PLAYING, PROTON_BUILD, REFUSED, SAVES_ELSEWHERE,
    SHARE_LOCKS,
};
use podstage_proto::session_files::{
    GamesFile, LockHolderFile, Loose, ManifestGame, PlayedFile, PlayingFile, ProtonBuildFile,
    RefusedFile, SavesElsewhereFile, SavesElsewhereRecord,
};
use podstage_proto::{GameId, Sid};
use serde::Serialize;

use crate::fsx::Folder;
use crate::run::Ctx;
use crate::saves::text::{iso_utc, json_compact, json_indent1, unix_secs};
use crate::sources::proton::read_build;
use crate::sys::ProcRead;

use super::claims;

/// Mode of the files the runner writes.
const FILE_MODE: u32 = 0o644;

/// The games list the host wrote into `home`. Err: the refusal line, which
/// names the file; an empty or unparsable list reads as a missing one.
pub(super) fn manifest(home: &Path) -> Result<GamesFile, String> {
    let path = home.join(GAMES);
    let bytes = read(home, GAMES, GAMES_FILE_BYTES)
        .map_err(|e| format!("cannot read the game list {}: {e}", path.display()))?
        .ok_or_else(|| {
            format!(
                "cannot read the game list {}: it is missing",
                path.display()
            )
        })?;
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("cannot read the game list {}: {e}", path.display()))
}

/// Now as the lock holder record and the build record spell it: local
/// time with its offset as `+hhmm`. The session gets no time zone, so its
/// local time is UTC.
pub(super) fn local_now(ctx: &Ctx) -> String {
    iso_utc(unix_secs(ctx.clock.now()), "+0000")
}

/// Now as `playing.json` and `played.json` spell it: UTC, `+00:00`.
fn utc_now(ctx: &Ctx) -> String {
    iso_utc(unix_secs(ctx.clock.now()), "+00:00")
}

/// `refused.json` for game `id`: the runner exits 75, the service shows the
/// notice for 60 s. Without it the game returns to the library silently.
pub(super) fn refused(ctx: &Ctx, home: &Path, id: &GameId) {
    let file = RefusedFile {
        game: id.clone(),
        since: u64::try_from(unix_secs(ctx.clock.now())).unwrap_or(0),
    };
    write(home, REFUSED, &file, Form::Compact);
}

/// The holder record of lock file `lock` in this session's share folder
/// `share`, None when it does not read.
pub(super) fn holder_record(share: &Path, lock: &OsStr) -> Option<LockHolderFile> {
    let stem = lock.to_str()?.strip_suffix(LOCK_SUFFIX)?;
    let folder = Folder::open_beneath(share, &[OsStr::new(SHARE_LOCKS)], false).ok()?;
    let bytes = folder
        .read_regular(
            OsStr::new(&format!("{stem}{HOLDER_SUFFIX}")),
            LOCK_HOLDER_FILE_BYTES,
        )
        .ok()??;
    serde_json::from_slice(&bytes).ok()
}

/// Records the build of `tool` about to run `game`'s prefix in the game's
/// `proton-build`, nothing without a build record, a tool or a build.
/// `other` replaces the configured tool's name when Steam runs another
/// one: the record names what ran the prefix (R-GRN-05). Measured here,
/// not on the host: Steam may update the tool during the session, and the
/// next start compares against the build that really ran (F-GRN-06).
///
/// The record's path is a claim ([`claims::build_record`]): written only
/// for this session (`session`), to `<game>/proton-build` below
/// `<data>/games` (`games`), the game's folder opened with no link
/// followed. Only the session's shared-prefix games are bound there.
pub(super) fn build_record(
    ctx: &Ctx,
    game: &ManifestGame,
    session: &Sid,
    games: &Path,
    tool: &str,
    other: &str,
) {
    let Some(record) = &game.build_record else {
        return;
    };
    if record.path.is_empty() || tool.is_empty() {
        return;
    }
    if !claims::build_record(game, session) {
        log::warn!(
            "{}: the build record {} is no build record of this session, not written",
            game.name,
            record.path
        );
        return;
    }
    let build = read_build(Path::new(tool), Path::new(""));
    if build.is_empty() {
        return;
    }
    let file = ProtonBuildFile {
        build,
        sandbox: record.sandbox.to_string(),
        tool: if other.is_empty() {
            record.tool.clone()
        } else {
            other.to_owned()
        },
        at: local_now(ctx),
    };
    let shown = games.join(&game.id).join(PROTON_BUILD);
    match Folder::open_beneath(games, &[OsStr::new(&game.id)], false) {
        Ok(folder) => write_in(
            &folder,
            OsStr::new(PROTON_BUILD),
            &file,
            Form::Compact,
            &shown,
        ),
        Err(e) => log::warn!("cannot write {}: {e}", shown.display()),
    }
}

/// `playing.json`: the game this runner runs, with the runner's pid, its
/// start time and the session's stamp. A restarted launcher adopts the
/// game by them; a record without them reads as stale.
pub(super) fn playing(ctx: &Ctx, home: &Path, list: &GamesFile, id: &GameId, name: &str) {
    let pid = std::process::id();
    let file = PlayingFile {
        id: id.clone(),
        name: name.to_owned(),
        since: utc_now(ctx),
        pid,
        pid_start: match ctx.procs.stat(pid) {
            ProcRead::Found(stat) => Some(stat.start_time),
            ProcRead::Gone | ProcRead::Unknown => None,
        },
        started: list.started,
    };
    write(home, PLAYING, &file, Form::Compact);
}

/// Removes `playing.json` while it names game `id`: a game started after
/// this one keeps its record.
pub(super) fn clear_playing(home: &Path, id: &str) {
    let Ok(Some(bytes)) = read(home, PLAYING, PLAYING_FILE_BYTES) else {
        return;
    };
    let names_it = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .is_some_and(|v| v.get("id").and_then(|i| i.as_str()) == Some(id));
    if names_it && let Some((folder, file)) = beneath(home, PLAYING, false) {
        let _ = folder.remove(file);
    }
}

/// Merges the end of game `id` into `played.json`. A file that does not
/// read is kept and nothing is recorded (kept-file rule). Two games ending
/// in the same instant can lose one entry; its next end writes it again.
pub(super) fn played(ctx: &Ctx, home: &Path, id: &str) {
    let mut map: PlayedFile = match read(home, PLAYED, PLAYED_FILE_BYTES) {
        Ok(None) => PlayedFile::new(),
        Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
            Ok(map) => map,
            Err(e) => {
                log::warn!("{PLAYED} does not read, the end is not recorded: {e}");
                return;
            }
        },
        Err(e) => {
            log::warn!("{PLAYED} cannot be read, the end is not recorded: {e}");
            return;
        }
    };
    map.insert(id.to_owned(), Loose::Typed(utc_now(ctx)));
    write(home, PLAYED, &map, Form::Indent1);
}

/// Sets (`set`) or removes game `id`'s record in `saves-elsewhere.json`:
/// the game starts without save sync, or with it again. Records of another
/// session (their `started` is not this list's) are dropped. A file that
/// does not read counts as empty: it is the runner's own notice file.
pub(super) fn saves_elsewhere(ctx: &Ctx, home: &Path, list: &GamesFile, id: &GameId, set: bool) {
    let read_map = read(home, SAVES_ELSEWHERE, SAVES_ELSEWHERE_FILE_BYTES)
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice::<SavesElsewhereFile>(&b).ok());
    let had = read_map.is_some();
    let mut map = read_map.unwrap_or_default();
    let before = map.clone();
    map.retain(|_, r| r.started == list.started);
    if set {
        map.insert(
            id.clone(),
            SavesElsewhereRecord {
                since: u64::try_from(unix_secs(ctx.clock.now())).unwrap_or(0),
                started: list.started,
            },
        );
    } else {
        map.remove(id);
    }
    if map != before || (set && !had) {
        write(home, SAVES_ELSEWHERE, &map, Form::Compact);
    }
}

/// How a file is spelled.
enum Form {
    /// One line, Python's `json.dumps`.
    Compact,
    /// `json.dumps(indent=1, sort_keys=True)`.
    Indent1,
}

/// `rel` below `root`, read whole up to `limit` bytes; None when missing.
fn read(root: &Path, rel: &str, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    match beneath(root, rel, false) {
        Some((folder, file)) => folder.read_regular(file, limit),
        None => Ok(None),
    }
}

/// Writes `value` with a trailing LF to `rel` below `root` through a temp
/// file and a rename, the folders made as needed; a failure is logged.
fn write<T: Serialize>(root: &Path, rel: &str, value: &T, form: Form) {
    let shown = root.join(rel);
    match beneath(root, rel, true) {
        Some((folder, file)) => write_in(&folder, file, value, form, &shown),
        None => log::warn!(
            "cannot write {}: its folder cannot be opened",
            shown.display()
        ),
    }
}

/// Writes `value` with a trailing LF to `file` in `folder` through a temp
/// file and a rename; a failure is logged with the path `shown`.
fn write_in<T: Serialize>(folder: &Folder, file: &OsStr, value: &T, form: Form, shown: &Path) {
    let bytes = match form {
        Form::Compact => json_compact(value),
        Form::Indent1 => json_indent1(value),
    };
    let written = bytes.map_err(std::io::Error::other).and_then(|mut bytes| {
        bytes.push(b'\n');
        folder.write_atomic(file, FILE_MODE, |f| {
            use std::io::Write;
            f.write_all(&bytes)
        })
    });
    if let Err(e) = written {
        log::warn!("cannot write {}: {e}", shown.display());
    }
}

/// The folder of `rel` below `root`, opened beneath it with no link
/// followed (made when `create`), and the file's name.
fn beneath<'a>(root: &Path, rel: &'a str, create: bool) -> Option<(Folder, &'a OsStr)> {
    let rel = Path::new(rel);
    let file = rel.file_name()?;
    let parts: Vec<&OsStr> = rel.parent().map(|p| p.iter().collect()).unwrap_or_default();
    Folder::open_beneath(root, &parts, create)
        .ok()
        .map(|folder| (folder, file))
}

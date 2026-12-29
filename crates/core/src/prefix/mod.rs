//! Prefixes outside a single game run: the lock of a prefix that lies
//! outside every sandbox HOME ([`lock`]), the desktop's use of a prefix
//! ([`desktop`]), the switches between prefix kinds with their journal
//! ([`switch`]), the folders a switch leaves as backups ([`backups`]), the
//! seed of a sandbox's own prefix ([`seed`]) and the Proton pin of a
//! shared one ([`pin`]).
//!
//! Every byte stays in a source, a target or a listed backup: nothing here
//! deletes a prefix on its own (R-PFX-01). The only removals are
//! [`delete`] of a game's shared prefix and [`backups::delete`] of one
//! listed backup, both on request. The files of a game's shared folder
//! (`DATA_DIR/games/<game>`) are written by sessions of a game on the
//! shared prefix as well: every path read from them is a claim (R-PFX-07,
//! the journal rule of the session files contract), compared with the
//! folders computed here before anything uses it.

pub mod backups;
pub mod desktop;
pub mod lock;
pub mod pin;
pub mod seed;
pub mod switch;

mod aside;
mod checks;
mod copy;
mod detach;
mod folders;
pub(crate) mod gamedir;
mod guard;
mod journal;
mod leftover;
mod moving;
mod resume;
mod rows;
mod steps;
mod survey;
mod vault;

use std::ffi::OsStr;
use std::io;
use std::time::UNIX_EPOCH;

use podstage_proto::session_files::paths::{GAMES_DIR, SAVES_DIR, SHARED_VAULT};
use podstage_proto::{Code, GameId};
use serde::Serialize;

use crate::error::{Error, Result};
use crate::fsx::{self, Folder};
use crate::run::{Ctx, Progress};

pub use checks::outside_pair;
pub(crate) use folders::PREFIX;
pub use journal::{detach_open, left_out, unfinished_naming};
pub(crate) use leftover::{Leftover, leftovers, stored_ids};

/// Bytes of the regular files below entry `name` of `parent`, links not
/// followed; 0 for a missing entry or one that cannot be read.
pub(crate) use copy::size as entry_size;
pub(crate) use copy::{Pfx, has_pfx, pfx_of};

/// What [`delete_after`] removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deleted {
    /// `DATA_DIR/games/<game>/prefix` was there and is gone.
    pub prefix: bool,
    /// `DATA_DIR/saves/_shared/<game>` was there and is gone.
    pub vault: bool,
}

/// Deletes the shared prefix of `game` and its shared vault, under the
/// global lock (exclusive) and the prefix lock, both held to the end; the
/// game's backups and `backups.json` stay. `write` runs under the same
/// locks, after every refusal and before a folder goes: the removal of the
/// game's entry (`ops::games::delete`). A `write` that fails deletes
/// nothing, and no start can make the prefix anew between the write and
/// the removal. Returns what `write` returned and the removal's result:
/// its error (`DeleteFailed`, `Internal`) comes after the write, which
/// stays.
///
/// Refused before `write`, nothing removed: `SessionRunning` while a
/// session that shows the game runs or a sandbox Steam that shows it is
/// open (Proton would run in the half deleted prefix or make it anew),
/// `OtherSession` beside a session of 0.10, `NoAnswer` when podman does
/// not answer, `LockBusy` while a game runs on the prefix,
/// `MoveUnfinished` while a change of the game's prefix stopped half way
/// (its next run would rename into a missing folder). Both folders are
/// opened beneath their roots, no link followed: a link planted in the
/// game folder is removed as a link.
pub fn delete_after<T>(
    ctx: &Ctx,
    game: &GameId,
    write: impl FnOnce() -> Result<T>,
) -> Result<(T, Result<Deleted>)> {
    let global = guard::global(ctx)?;
    let world = folders::World::load(ctx)?;
    let g = world.game(game)?;
    let _guard = guard::for_delete(ctx, &global, &world, g)?;
    if let Some(why) = journal::left_out(ctx, g) {
        return Err(Error::new(
            Code::MoveUnfinished,
            format!("{}: {why}; its prefix stays until the change ends", g.name),
        ));
    }
    let written = write()?;
    Ok((written, remove_shared(ctx, game)))
}

/// Removes the shared prefix and the shared vault of `game`; the caller
/// holds the locks of [`delete_after`].
fn remove_shared(ctx: &Ctx, game: &GameId) -> Result<Deleted> {
    let mut out = Deleted {
        prefix: false,
        vault: false,
    };
    if let Some(dir) = gamedir::GameDir::open(ctx, game, false)? {
        out.prefix = remove_entry(dir.folder(), OsStr::new(folders::PREFIX), &dir.path())?;
    }
    let shared = ctx.paths.saves_dir().join(SHARED_VAULT);
    match Folder::open_beneath(
        &ctx.paths.data_dir,
        &[OsStr::new(SAVES_DIR), OsStr::new(SHARED_VAULT)],
        false,
    ) {
        Ok(folder) => out.vault = remove_entry(&folder, OsStr::new(game.as_str()), &shared)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io("open", &shared, &e)),
    }
    log::info!("{game}: deleted the shared prefix and vault");
    Ok(out)
}

/// Removes `name` of `folder` with everything below it; false when it was
/// not there.
fn remove_entry(folder: &Folder, name: &OsStr, at: &std::path::Path) -> Result<bool> {
    let there = folder
        .lstat(name)
        .map_err(|e| Error::io("look at", &at.join(name), &e))?
        .is_some();
    if there {
        copy::remove_copy(folder, name).map_err(|e| {
            Error::new(
                Code::DeleteFailed,
                format!(
                    "{} is left: {}",
                    at.join(name).display(),
                    fsx::errno_name(&e)
                ),
            )
        })?;
    }
    Ok(there)
}

/// `DATA_DIR/games`, the folder of every game's shared folder.
fn games_dir(ctx: &Ctx) -> std::path::PathBuf {
    ctx.paths.data_dir.join(GAMES_DIR)
}

/// JSON as the reference writes it (`indent=1`, a final newline), keys in
/// the order of the type.
fn json<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    value
        .serialize(&mut ser)
        .map_err(|e| Error::new(Code::Internal, format!("cannot write JSON: {e}")))?;
    out.push(b'\n');
    Ok(out)
}

/// Seconds since the epoch, from the context's clock.
fn now_secs(ctx: &Ctx) -> u64 {
    ctx.clock
        .now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `(year, month, day, hour, minute, second)` in UTC of `secs`.
fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    // Days to a civil date (proleptic Gregorian), H. Hinnant's algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let part = |v: u64| u32::try_from(v).unwrap_or(0);
    (
        year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
        part(rest / 3600),
        part(rest / 60 % 60),
        part(rest % 60),
    )
}

/// Seconds since the epoch of `iso`, a time [`now_iso`] wrote
/// (`YYYY-MM-DDTHH:MM:SS+00:00`, `Z` for the offset accepted); None for
/// any other text or a time before 1970.
pub(crate) fn epoch_of(iso: &str) -> Option<u64> {
    let iso = iso
        .strip_suffix("+00:00")
        .or_else(|| iso.strip_suffix('Z'))?;
    let (date, time) = iso.split_once('T')?;
    let num = |t: &str| -> Option<i64> {
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.parse().ok())
            .flatten()
    };
    let mut d = date.split('-');
    let (y, mo, da) = (num(d.next()?)?, num(d.next()?)?, num(d.next()?)?);
    let mut t = time.split(':');
    let (h, mi, se) = (num(t.next()?)?, num(t.next()?)?, num(t.next()?)?);
    if d.next().is_some()
        || t.next().is_some()
        || !(1..=12).contains(&mo)
        || !(1..=31).contains(&da)
    {
        return None;
    }
    if h > 23 || mi > 59 || se > 60 {
        return None;
    }
    // A civil date to days (proleptic Gregorian), H. Hinnant's algorithm.
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if mo > 2 { mo - 3 } else { mo + 9 };
    let doy = (153 * mp + 2) / 5 + da - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + se).ok()
}

/// A change's stamp, `%Y%m%dT%H%M%SZ` in UTC: the journal's and the one
/// of every aside name it makes.
fn stamp(ctx: &Ctx) -> String {
    let (y, mo, d, h, mi, s) = civil(now_secs(ctx));
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// The time of a journal or a size, ISO 8601 in UTC with its offset.
fn now_iso(ctx: &Ctx) -> String {
    let (y, mo, d, h, mi, s) = civil(now_secs(ctx));
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}+00:00")
}

/// The kind as a journal names it.
fn kind_text(kind: crate::games::model::Kind) -> &'static str {
    use crate::games::model::Kind;
    match kind {
        Kind::Proton => "proton",
        Kind::Native => "native",
        Kind::Umu => "umu",
    }
}

/// `%Y%m%dT%H%M%S<micro>Z` in UTC: a copy's folder of its own name per
/// attempt, so a writer missed by every check never writes into the copy
/// being verified.
fn micro_stamp(ctx: &Ctx) -> String {
    let micros = ctx
        .clock
        .now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_micros());
    let (y, mo, d, h, mi, s) = civil(now_secs(ctx));
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}{micros:06}Z")
}

/// One line of a change: to the log and to `progress`, the game first.
fn say(progress: &dyn Progress, game: &GameId, text: &str) {
    let line = format!("{game}: {text}");
    log::info!("{line}");
    progress.step(&line);
}

#[cfg(test)]
mod tests {
    use super::{civil, epoch_of};

    #[test]
    fn test_civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil(981_173_106), (2001, 2, 3, 4, 5, 6));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
    }

    #[test]
    fn test_epoch_of_reads_what_now_iso_writes() {
        assert_eq!(epoch_of("1970-01-01T00:00:00+00:00"), Some(0));
        assert_eq!(epoch_of("2001-02-03T04:05:06+00:00"), Some(981_173_106));
        assert_eq!(epoch_of("2000-02-29T00:00:00Z"), Some(951_782_400));
        for bad in [
            "",
            "2001-02-03",
            "2001-13-01T00:00:00Z",
            "1969-12-31T23:59:59Z",
        ] {
            assert_eq!(epoch_of(bad), None, "{bad}");
        }
        assert_eq!(epoch_of("2001-02-03T04:05:06+02:00"), None);
    }
}

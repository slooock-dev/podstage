//! A sandbox's own prefix of a parallel game, copied from the shared one
//! (the template) through a hidden temp folder `.podstage-seed-<stamp>`
//! beside it and renamed into place: a kill never leaves half a prefix at
//! the live path. The next call removes a temp copy a kill left, unless
//! the copier 0.10 recorded beside it (`<temp>.copier`) may still write
//! into it: that one is never signalled and refuses the seed.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use podstage_proto::session_files::CopierFile;
use podstage_proto::session_files::limits::COPIER_FILE_BYTES;
use podstage_proto::session_files::paths::COPIER_SUFFIX;
use podstage_proto::{Code, Sid};

use super::folders::World;
use super::gamedir::{Got, read_in};
use super::{copy, desktop, journal, lock};
use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind};
use crate::games::model::{Game, Kind as GameKind, PrefixMode};
use crate::run::Ctx;
use crate::sys::ProcRead;

const SEED_PREFIX: &str = ".podstage-seed-";

/// Copier record `rec` names a process that may still run: its pid with
/// the recorded start time, or a pid that cannot be read. A record that
/// does not read names none.
pub(crate) fn copier_live(ctx: &Ctx, rec: &CopierFile) -> bool {
    match ctx.procs.start_time(rec.pid) {
        ProcRead::Found(start) => start.to_string() == rec.start,
        ProcRead::Gone => false,
        ProcRead::Unknown => true,
    }
}

fn copier_of(ctx: &Ctx, folder: &Folder, name: &str) -> bool {
    match read_in(folder, &format!("{name}{COPIER_SUFFIX}"), COPIER_FILE_BYTES) {
        Got::Bytes(b) => {
            serde_json::from_slice::<CopierFile>(&b).is_ok_and(|rec| copier_live(ctx, &rec))
        }
        _ => false,
    }
}

/// Copies the shared prefix into sandbox `sid`'s own folder P(n) of
/// parallel game `game` when that folder holds no Wine prefix (an empty
/// folder Steam made counts as none). The caller is the start of `sid`
/// and holds its session lock; the shared prefix's lock is taken for the
/// copy, so no game runs on the template meanwhile.
///
/// Returns a log line, empty when there is nothing to do (the folder has
/// a prefix, the game is not parallel, its prefix is in `env`). Not
/// seeded, with a line saying why: no template, a game runs on the
/// template or a desktop process uses it, a change of the game did not
/// finish, an earlier seed's copier may still write its temp copy, the
/// folder holds files but no prefix (left as it is), the folder is listed
/// in `backups.json`. A failed copy is `Err` and leaves no temp copy.
pub fn run(ctx: &Ctx, game: &Game, sid: &Sid) -> Result<String> {
    if game.prefix().mode() != PrefixMode::Parallel || game.prefix().from_env() {
        return Ok(String::new());
    }
    let world = World::load(ctx)?;
    let place = world
        .place(sid.as_str())
        .ok_or_else(|| Error::new(Code::NotFound, format!("no sandbox {sid}")))?;
    let Some(dest) = crate::games::model::prefix_dir(&place.home, game) else {
        return Ok(String::new());
    };
    let not = |why: String| Ok(format!("{}: not seeded in {sid}, {why}", game.name));
    let Some(rest) = dest.strip_prefix(&place.home).ok().map(Path::to_path_buf) else {
        return Ok(String::new());
    };
    let parts: Vec<&OsStr> = rest.iter().collect();
    let (name, dirs) = parts
        .split_last()
        .map(|(n, d)| (*n, d.to_vec()))
        .unwrap_or_default();
    let home = Folder::open_beneath(&place.home, &[], false)
        .map_err(|e| Error::io("open", &place.home, &e))?;
    // Opened without create: the folders are made only for a copy.
    let parent = match home.open_below(&dirs, false) {
        Ok(parent) => Some(parent),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(Error::io("open", dest.parent().unwrap_or(&place.home), &e));
        }
    };
    let has = parent
        .as_ref()
        .and_then(|p| p.open_dir(name).ok())
        .and_then(|d| copy::has_prefix(&d).ok())
        .unwrap_or(false);
    let mut lines = Vec::new();
    let leftovers: Vec<String> = match &parent {
        Some(parent) => parent
            .names()
            .map_err(|e| Error::io("list", &dest, &e))?
            .into_iter()
            .filter_map(|n| n.into_string().ok())
            .filter(|n| n.starts_with(SEED_PREFIX) && !n.ends_with(COPIER_SUFFIX))
            .collect(),
        None => Vec::new(),
    };
    for old in &leftovers {
        let Some(parent) = &parent else { break };
        if copier_of(ctx, parent, old) {
            return not(format!(
                "an earlier copy still writes to {}",
                dest.with_file_name(old).display()
            ));
        }
        copy::remove_copy(parent, OsStr::new(old))
            .map_err(|e| Error::io("remove", &dest.with_file_name(old), &e))?;
        let _ = parent.remove(OsStr::new(&format!("{old}{COPIER_SUFFIX}")));
        lines.push(format!(
            "{}: removed the unfinished seed copy {}",
            game.name,
            dest.with_file_name(old).display()
        ));
    }
    if has {
        return Ok(lines.join("; "));
    }
    let at = Below {
        home: &home,
        dirs: &dirs,
        parent: parent.as_ref(),
    };
    let line = seed_into(ctx, &world, game, sid, &at, name, &dest)?;
    lines.push(line);
    Ok(lines
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("; "))
}

/// Whether parallel game `game` has no own prefix in sandbox `sid` while
/// its shared prefix holds one (R-PFX-06): run so, Steam fills an empty
/// prefix there that a later seed never replaces, so the start leaves the
/// game out. True also when either folder cannot be looked at; false for a
/// game that is not parallel or names its prefix in `env`. The own folder
/// is opened beneath the HOME, no link followed: one planted there is no
/// prefix.
pub fn missing(ctx: &Ctx, game: &Game, sid: &Sid) -> bool {
    if game.prefix().mode() != PrefixMode::Parallel || game.prefix().from_env() {
        return false;
    }
    let Ok(world) = World::load(ctx) else {
        return true;
    };
    let Some(place) = world.place(sid.as_str()) else {
        return true;
    };
    let Some(dest) = crate::games::model::prefix_dir(&place.home, game) else {
        return false;
    };
    let template = match super::gamedir::GameDir::open(ctx, &game.id, false) {
        Ok(Some(dir)) => match dir.folder().open_dir(OsStr::new(super::folders::PREFIX)) {
            Ok(folder) => copy::has_prefix(&folder),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        },
        Ok(None) => Ok(false),
        Err(_) => return true,
    };
    match template {
        Ok(true) => {}
        Ok(false) => return false,
        Err(_) => return true,
    }
    let Ok(rest) = dest.strip_prefix(&place.home) else {
        return true;
    };
    let parts: Vec<&OsStr> = rest.iter().collect();
    match Folder::open_beneath(&place.home, &parts, false) {
        Ok(folder) => !copy::has_prefix(&folder).unwrap_or(false),
        Err(_) => true,
    }
}

/// The folder a seed copies into: opened when it exists, else made below
/// the HOME along `dirs` once the seed is sure to copy.
struct Below<'a> {
    home: &'a Folder,
    dirs: &'a [&'a OsStr],
    parent: Option<&'a Folder>,
}

fn seed_into(
    ctx: &Ctx,
    world: &World,
    game: &Game,
    sid: &Sid,
    at: &Below<'_>,
    name: &OsStr,
    dest: &Path,
) -> Result<String> {
    let not = |why: String| Ok(format!("{}: not seeded in {sid}, {why}", game.name));
    if let Some(stopped) = journal::left_out(ctx, game) {
        return not(stopped);
    }
    if let Some(dir) = super::gamedir::GameDir::open(ctx, &game.id, false)? {
        let listed = journal::backup_paths(&dir);
        if listed.iter().any(|p| Path::new(p) == dest) {
            return not(format!(
                "{} is listed as a backup of the game; delete it or drop it from the list first",
                dest.display()
            ));
        }
    }
    let template: PathBuf = world.s(&game.id);
    let Some(dir) = super::gamedir::GameDir::open(ctx, &game.id, false)? else {
        return Ok(format!(
            "{}: starts empty in {sid}, no shared prefix to seed from",
            game.name
        ));
    };
    let source = match dir.folder().open_dir(OsStr::new(super::folders::PREFIX)) {
        Ok(f) if copy::has_prefix(&f).unwrap_or(false) => f,
        _ => {
            return Ok(format!(
                "{}: starts empty in {sid}, no shared prefix to seed from",
                game.name
            ));
        }
    };
    let _held = match lock::take(ctx, &template) {
        Ok(g) => g,
        Err(e) => return not(format!("{} on the shared prefix", e.detail)),
    };
    if let Some((_, pid)) = desktop::users(ctx, std::slice::from_ref(&template)).first() {
        return not(format!(
            "a desktop process uses {} (pid {pid})",
            template.display()
        ));
    }
    let opened;
    let parent = match at.parent {
        Some(parent) => parent,
        None => {
            opened = at
                .home
                .open_below(at.dirs, true)
                .map_err(|e| Error::io("open", dest.parent().unwrap_or(dest), &e))?;
            &opened
        }
    };
    match parent.lstat(name) {
        Err(e) => return not(format!("{} cannot be read ({e})", dest.display())),
        Ok(Some(meta)) if meta.kind != Kind::Dir => {
            return not(format!(
                "{} holds files but no prefix; left as it is",
                dest.display()
            ));
        }
        Ok(Some(_)) => {
            let empty = parent
                .open_dir(name)
                .and_then(|d| copy::is_empty(&d))
                .unwrap_or(false);
            if !empty {
                return not(format!(
                    "{} holds files but no prefix; left as it is",
                    dest.display()
                ));
            }
        }
        Ok(None) => {}
    }
    let tmp = format!("{SEED_PREFIX}{}", super::stamp(ctx));
    let tmp_os = OsStr::new(&tmp);
    let made = (|| -> std::io::Result<()> {
        copy::copy_new(&source, parent, tmp_os, |into| {
            if game.kind == GameKind::Umu {
                copy::point_pfx_home(into)?;
            }
            Ok(())
        })?;
        // Replaces Steam's empty folder; a folder filled meanwhile fails
        // (ENOTEMPTY) and keeps what it holds.
        parent.replace(tmp_os, name)?;
        parent.sync()
    })();
    if let Err(e) = made {
        let _ = copy::remove_copy(parent, tmp_os);
        return Err(Error::new(
            Code::PrefixNotCopied,
            format!("{}: not seeded in {sid}, {e}", game.name),
        ));
    }
    Ok(format!(
        "{}: seeded {} from {}",
        game.name,
        dest.display(),
        template.display()
    ))
}

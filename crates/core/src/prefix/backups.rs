//! The folders a switch or a carry left in place (`backups.json` of the
//! game folder), their listing, the deletion of one on request and the
//! set-aside of one a sandbox is about to run as its own prefix.
//!
//! `backups.json` lies in a folder a session can write: an entry is acted
//! on (sized, set aside, deleted) only when its path equals, as text, a
//! folder the config computes for the game (journal rule, Backups): P(n)
//! or U(n) of a sandbox, `<P(n)>.backup-T`, `prefix.replaced-T` beside S
//! or `<game>.replaced-T` beside SV. Any other entry is shown as not
//! checked, never sized and never deleted. A deletion asked for such an
//! entry drops it only after its path, opened beneath a root of the config
//! (a sandbox HOME, the game folder, `saves/_shared`) with no link
//! followed, is absent; a present folder stays listed (`BackupKept`), a
//! path under no such root is dropped as junk. The two umu reasons are
//! never deleted here (R-PFX-01).

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::session_files::limits::{BACKUPS_FILE_BYTES, BACKUPS_LOCK_FILE_WAIT};
use podstage_proto::session_files::paths::{BACKUPS, BACKUPS_LOCK, SAVES_DIR, SHARED_VAULT};
use podstage_proto::session_files::{BackupEntry, BackupsFile, JournalStep, KeptWhy as UmuWhy};
use podstage_proto::{Code, GameId};

use super::folders::{World, is_aside_of, u_of};
use super::gamedir::{GameDir, Got};
use super::journal::{self, Loaded};
use super::{copy, desktop, rows};
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::games::model::{Game, Kind as GameKind, PrefixMode};
use crate::i18n::tr;
use crate::run::Ctx;

pub use super::aside::set_aside;

const NOT_CHOSEN: &str = crate::tr_key!("not chosen");
const COPIED_SOURCE: &str = crate::tr_key!("copied source");
const REPLACED: &str = crate::tr_key!("replaced");
pub(crate) const SHARED_UMU: &str =
    crate::tr_key!("umu-run's default folder, another umu game runs in it");
pub(crate) const KEPT_UMU: &str =
    crate::tr_key!("umu-run's default folder, an earlier switch kept it");

/// Why a folder is a backup: the five texts 0.10 writes as `why`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// An own prefix of a sandbox the switch did not take.
    NotChosen,
    /// The source of a copy across file systems.
    CopiedSource,
    /// What the shared prefix or the shared vault held before.
    Replaced,
    /// umu-run's default folder, another umu game runs in it.
    SharedUmu,
    /// umu-run's default folder, an earlier switch kept it.
    KeptUmu,
}

impl Why {
    pub const ALL: [Why; 5] = [
        Why::NotChosen,
        Why::CopiedSource,
        Why::Replaced,
        Why::SharedUmu,
        Why::KeptUmu,
    ];

    /// The text on disk, also the catalog key.
    pub fn as_str(self) -> &'static str {
        match self {
            Why::NotChosen => NOT_CHOSEN,
            Why::CopiedSource => COPIED_SOURCE,
            Why::Replaced => REPLACED,
            Why::SharedUmu => SHARED_UMU,
            Why::KeptUmu => KEPT_UMU,
        }
    }

    pub fn parse(text: &str) -> Option<Why> {
        Why::ALL.into_iter().find(|w| w.as_str() == text)
    }

    /// The reason in `lang`.
    pub fn label(self, lang: &str) -> String {
        tr(lang, self.as_str(), &[])
    }

    /// A folder kept for this reason may hold another game's prefix:
    /// never deleted here.
    pub fn umu(self) -> bool {
        matches!(self, Why::SharedUmu | Why::KeptUmu)
    }
}

/// What a listing knows of an entry's folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// A folder of the game the config computes, present.
    Found,
    /// A folder of the game the config computes, absent.
    Gone,
    /// No folder the config computes for the game: not tested.
    NotChecked,
}

/// One entry of `backups.json`, as listed.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub index: usize,
    pub entry: BackupEntry,
    pub why: Option<Why>,
    pub state: State,
}

/// The entries of `backups.json` of `game`, in file order, each with what
/// the listing knows; sizes are the stored ones. Also for a game no
/// longer in the config: its replaced names stay computed from its id.
/// A file that gives no list is `StoreInvalid`, naming it.
pub fn list(ctx: &Ctx, game: &GameId) -> Result<Vec<Listed>> {
    let world = World::load(ctx)?;
    let Some(dir) = GameDir::open(ctx, game, false)? else {
        return Ok(Vec::new());
    };
    let entries = read(&dir)?;
    let g = world.games.iter().find(|g| &g.id == game);
    Ok(entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let state = match admitted(&world, game, g, &entry.path) {
                Some(place) => match present(&place) {
                    Ok(true) => State::Found,
                    Ok(false) => State::Gone,
                    Err(_) => State::Found,
                },
                None => State::NotChecked,
            };
            Listed {
                index,
                why: Why::parse(&entry.why),
                entry,
                state,
            }
        })
        .collect())
}

/// [`list`] for the backups route (F-GAC-14): None when the game folder
/// holds no `backups.json` (a removed game without one is unknown). With
/// `walk` each admitted folder that is there is walked for its size
/// now (no link followed); a folder outside the game's own places keeps
/// its stored size: it is never walked.
pub fn listing(ctx: &Ctx, game: &GameId, walk: bool) -> Result<Option<Vec<Listed>>> {
    let Some(dir) = GameDir::open(ctx, game, false)? else {
        return Ok(None);
    };
    if std::fs::symlink_metadata(dir.path().join(BACKUPS)).is_err() {
        return Ok(None);
    }
    let mut listed = list(ctx, game)?;
    if walk {
        let world = World::load(ctx)?;
        let g = world.games.iter().find(|g| &g.id == game);
        for l in &mut listed {
            if l.state == State::Found
                && let Some(spot) = admitted(&world, game, g, &l.entry.path)
            {
                l.entry.size = Some(measure(&spot));
                l.entry.measured = Some(super::stamp(ctx));
            }
        }
    }
    Ok(Some(listed))
}

/// Where an admitted entry's folder lies: its root folder (opened by the
/// caller with no link followed below the root) and the parts below it.
#[derive(Debug, Clone)]
pub(crate) struct Spot {
    pub root: PathBuf,
    pub parts: Vec<String>,
}

impl Spot {
    pub(super) fn parent(&self) -> io::Result<Folder> {
        let dirs: Vec<&OsStr> = self.parts[..self.parts.len() - 1]
            .iter()
            .map(OsStr::new)
            .collect();
        Folder::open_beneath(&self.root, &dirs, false)
    }

    pub(super) fn name(&self) -> &OsStr {
        OsStr::new(self.parts.last().map_or("", String::as_str))
    }

    pub(crate) fn path(&self) -> PathBuf {
        self.parts.iter().fold(self.root.clone(), |p, x| p.join(x))
    }
}

pub(super) fn spot(root: &Path, path: &Path) -> Option<Spot> {
    let rest = path.strip_prefix(root).ok()?;
    let parts: Vec<String> = rest
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| Spot {
        root: root.to_path_buf(),
        parts,
    })
}

/// The entry's path is a folder the config computes for `game` (`g` its
/// entry, None for a game no longer in the config): where it lies.
pub(crate) fn admitted(world: &World, game: &GameId, g: Option<&Game>, path: &str) -> Option<Spot> {
    let p = Path::new(path);
    let game_dir = world.game_dir(game);
    let shared = world.data.join(SAVES_DIR).join(SHARED_VAULT);
    let name = p.file_name()?.to_str()?;
    let stamp_ok = |prefix: &str| {
        name.strip_prefix(prefix)
            .is_some_and(podstage_proto::session_files::is_stamp)
    };
    if p.parent() == Some(game_dir.as_path()) && stamp_ok("prefix.replaced-") {
        return spot(&game_dir, p);
    }
    if p.parent() == Some(shared.as_path()) && stamp_ok(&format!("{game}.replaced-")) {
        return spot(&shared, p);
    }
    let g = g?;
    for place in &world.places {
        let own = world.p(&place.home, g);
        let umu = u_of(&place.home, g);
        let hit = own.as_deref() == Some(p)
            || umu.as_deref() == Some(p)
            || own.as_deref().is_some_and(|o| is_aside_of(o, p));
        if hit {
            return spot(&place.home, p);
        }
    }
    None
}

pub(super) fn present(spot: &Spot) -> io::Result<bool> {
    match spot.parent() {
        Ok(parent) => Ok(parent.lstat(spot.name())?.is_some()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The entries of `backups.json`; none without the file.
pub(crate) fn read(dir: &GameDir) -> Result<BackupsFile> {
    let path = dir.path().join(BACKUPS);
    match dir.read(BACKUPS, BACKUPS_FILE_BYTES) {
        Got::Missing => Ok(Vec::new()),
        Got::Refused(why) => Err(Error::new(
            Code::StoreInvalid,
            format!("{} {why}", path.display()),
        )),
        Got::Bytes(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
            Error::new(
                Code::StoreInvalid,
                format!("{} does not read ({e})", path.display()),
            )
        }),
    }
}

pub(crate) fn write(dir: &GameDir, entries: &BackupsFile) -> Result<()> {
    dir.write(BACKUPS, &super::json(entries)?)
}

/// The backups lock of the game folder, waited for as the contract says:
/// `Busy` once the wait has passed; a lock file that cannot be opened or
/// locked keeps its own error.
pub(crate) fn locked(dir: &GameDir) -> Result<std::fs::File> {
    dir.lock(BACKUPS_LOCK, Duration::from_millis(BACKUPS_LOCK_FILE_WAIT))
        .map_err(|e| {
            if e.code != Code::Busy {
                return e;
            }
            Error::new(
                Code::Busy,
                format!("a backup of the game is being changed: {}", e.detail),
            )
        })
}

/// Deletes backup `index` of `game` (its folder and everything below it,
/// links removed, never followed) and drops it from the list; an entry
/// whose folder is gone is only dropped. `expect` is the path the caller
/// saw at `index`: another one there now is `BackupChanged`. Refused,
/// nothing deleted: `NotFound` for no such entry, `MoveUnfinished` while a
/// change of the game is half way, `BackupKept` for a folder kept for a
/// umu reason or by any journal, one no finished journal of the game
/// proves, one a game of the config runs in, inside or around, or one
/// another game shares; `DesktopUsesPrefix` while a desktop process uses
/// it. An entry naming no folder of the game: see the module.
pub fn delete(ctx: &Ctx, game: &GameId, index: usize, expect: &str) -> Result<BackupEntry> {
    let world = World::load(ctx)?;
    let dir = GameDir::open(ctx, game, false)?
        .ok_or_else(|| Error::new(Code::NotFound, format!("{game} has no backup {index}")))?;
    let _lock = locked(&dir)?;
    let mut entries = read(&dir)?;
    let entry = entries
        .get(index)
        .cloned()
        .ok_or_else(|| Error::new(Code::NotFound, format!("{game} has no backup {index}")))?;
    if expect != entry.path {
        return Err(Error::new(
            Code::BackupChanged,
            format!(
                "backup {index} is {} now, not {expect}; list the backups again",
                entry.path
            ),
        ));
    }
    let g = world.games.iter().find(|g| &g.id == game);
    let kept = |why: &str| {
        Error::new(
            Code::BackupKept,
            format!("{}: not deleted, {why}", entry.path),
        )
    };
    match journal::load(&dir, game) {
        Loaded::Unusable(_) => return Err(unfinished(&entry.path, game)),
        Loaded::Usable(j)
            if g.is_none_or(|g| !journal::finished(&j, g)) && j.step != JournalStep::Done =>
        {
            return Err(unfinished(&entry.path, game));
        }
        _ => {}
    }
    let Some(spot) = admitted(&world, game, g, &entry.path) else {
        return drop_unchecked(ctx, &world, &dir, &mut entries, index, &entry);
    };
    let there = present(&spot).map_err(|e| Error::io("look at", &spot.path(), &e))?;
    if there {
        let kept_by = journal::kept(ctx);
        if Why::parse(&entry.why).is_some_and(Why::umu) || kept_by.contains_key(&entry.path) {
            return Err(kept(
                "umu-run's default folder; delete it by hand once no game runs in it",
            ));
        }
        let in_sandbox = world.places.iter().any(|p| spot.root == p.home);
        if in_sandbox && !proven(&dir, &world, game, g, &entry.path) {
            return Err(kept("no finished change of the game names it"));
        }
        if let Some(live) = live(&world, None)
            .into_iter()
            .find(|l| overlaps(l, &spot.path()))
        {
            return Err(kept(&format!("{} is in use", live.display())));
        }
        if let Some(g) = g
            && u_of(
                &world
                    .places
                    .iter()
                    .find(|p| p.home == spot.root)
                    .map_or_else(PathBuf::new, |p| p.home.clone()),
                g,
            )
            .is_some_and(|u| u == spot.path())
            && world.others_claim(game, &spot.path())
        {
            return Err(kept("another game computes this folder too"));
        }
        if let Some((_, pid)) = desktop::users(ctx, &[spot.path()]).first() {
            return Err(Error::new(
                Code::DesktopUsesPrefix,
                format!(
                    "{}: not deleted, a desktop process uses it (pid {pid})",
                    entry.path
                ),
            ));
        }
        let parent = spot
            .parent()
            .map_err(|e| Error::io("open", &spot.path(), &e))?;
        copy::remove_copy(&parent, spot.name()).map_err(|e| {
            Error::new(
                Code::DeleteFailed,
                format!("{}: {e}", spot.path().display()),
            )
        })?;
    }
    entries.remove(index);
    write(&dir, &entries)?;
    log::info!("{game}: deleted the backup {}", entry.path);
    Ok(entry)
}

fn unfinished(path: &str, game: &GameId) -> Error {
    Error::new(
        Code::MoveUnfinished,
        format!("{path}: not deleted, a prefix change of {game} did not finish"),
    )
}

/// The deletion of an entry that names no folder of the game: dropped
/// once its path, opened beneath a root of the config with no link
/// followed, is absent; kept while present; dropped as junk under no
/// root. No folder is ever removed for it.
fn drop_unchecked(
    ctx: &Ctx,
    world: &World,
    dir: &GameDir,
    entries: &mut BackupsFile,
    index: usize,
    entry: &BackupEntry,
) -> Result<BackupEntry> {
    let _ = ctx;
    let path = Path::new(&entry.path);
    let shared = world.data.join(SAVES_DIR).join(SHARED_VAULT);
    let roots: Vec<PathBuf> = world
        .places
        .iter()
        .map(|p| p.home.clone())
        .chain([dir.path(), shared])
        .collect();
    let under = roots.iter().find_map(|r| spot(r, path));
    if rows_clean(&entry.path)
        && let Some(spot) = under
    {
        match present(&spot) {
            Ok(false) => {}
            Ok(true) | Err(_) => {
                return Err(Error::new(
                    Code::BackupKept,
                    format!(
                        "{}: not deleted, it names no folder of this game and the folder is there; \
                         remove it by hand",
                        entry.path
                    ),
                ));
            }
        }
    }
    entries.remove(index);
    write(dir, entries)?;
    log::info!(
        "{}: dropped the backup entry {} from the list",
        dir.path().display(),
        entry.path
    );
    Ok(entry.clone())
}

fn rows_clean(path: &str) -> bool {
    super::folders::clean_path(path)
}

/// A finished journal of the game names the folder (`others`, `aside`,
/// the source of any change but a detach), by value.
fn proven(dir: &GameDir, world: &World, game: &GameId, g: Option<&Game>, path: &str) -> bool {
    let Some(g) = g else {
        return false;
    };
    let mut journals = journal::history(dir, game);
    if let Loaded::Usable(j) = journal::load(dir, game)
        && journal::finished(&j, g)
    {
        journals.push(*j);
    }
    journals
        .iter()
        .any(|j| rows::proof(j, world, g).iter().any(|v| v == path))
}

/// The folders a game of the config runs in: every host folder (shared
/// and desktop prefixes), each sandbox's own prefix of every game in
/// mode parallel, hidden ones included, and every prefix an env names.
/// `except`: a game whose own folders do not count.
pub(crate) fn live(world: &World, except: Option<&GameId>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for g in world.games.iter().filter(|g| Some(&g.id) != except) {
        if let Some(h) = g.prefix().host_folder() {
            out.push(h.path().to_path_buf());
        }
        for place in &world.places {
            if g.kind == GameKind::Native {
                continue;
            }
            if g.prefix().from_env() {
                if let Some(dir) = g
                    .prefix()
                    .compat_dir()
                    .and_then(|c| c.strip_prefix(crate::config::SANDBOX_HOME))
                {
                    out.push(place.home.join(dir.trim_start_matches('/')));
                }
            } else if g.prefix().mode() == PrefixMode::Parallel
                && let Some(p) = crate::games::model::prefix_dir(&place.home, g)
            {
                out.push(p);
            }
        }
    }
    out
}

/// `a` and `b` are one folder, or one lies inside the other.
pub(crate) fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// The size and kind of an admitted entry's folder, for the backups step.
pub(crate) fn measure(spot: &Spot) -> u64 {
    match spot.parent() {
        Ok(parent) => copy::size(&parent, spot.name()),
        Err(_) => 0,
    }
}

/// The admitted entry's folder is there; one that cannot be read counts
/// as there.
pub(crate) fn measure_present(spot: &Spot) -> bool {
    present(spot).unwrap_or(true)
}

/// The why of a kept umu folder as the journal names it.
pub(crate) fn umu_why(text: Option<&str>) -> Why {
    if text == Some(UmuWhy::KeptUmu.as_str()) {
        Why::KeptUmu
    } else {
        Why::SharedUmu
    }
}

//! The host folders a game needs in the session container, and the lists
//! pressure-vessel needs to show them to the game.
//!
//! [`rows`] and [`merge`] are pure; [`for_session`] is the one function
//! here that looks at the filesystem.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_proto::GameId;

use crate::config::{SANDBOX_HOME, is_system_path};

use super::model::{Game, Kind, pure};

/// Why a folder is mounted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The target's folder.
    Target,
    Workdir,
    /// A compat tool given as a folder: without it the runner refuses the
    /// start.
    Proton,
    /// A prefix outside the sandbox (writable).
    Prefix,
    /// The prefix lock folder (writable).
    Lock,
    /// One of the entry's own `mounts`.
    Added,
}

impl Origin {
    /// The name the editors and the recordings use.
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Target => "target",
            Origin::Workdir => "workdir",
            Origin::Proton => "proton",
            Origin::Prefix => "prefix",
            Origin::Lock => "lock",
            Origin::Added => "added",
        }
    }
}

/// One folder a game needs in the session, at its host path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountRow {
    pub path: PathBuf,
    /// A plain writable bind; read-only otherwise (an overlay in the
    /// session).
    pub writable: bool,
    pub origin: Origin,
}

/// A folder of a game the session starts without. [`Cause::Absent`]: that
/// game breaks, the others do not. [`Cause::HidesSystem`]: the game must
/// not run at all, and `games::model::left_out` leaves it out; the caller
/// that passed such a game anyway still binds nothing over the system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// The first game that needs it.
    pub game: GameId,
    pub path: PathBuf,
    pub cause: Cause,
}

/// Why a folder of a kept game, a library or an extra mount is not
/// mounted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// Not a folder on the host (missing, or not a directory).
    Absent,
    /// It resolves into a system path ([`hidden`]): never bound.
    HidesSystem,
    /// Its path holds a `:` or is not UTF-8, or, mounted as an overlay, it
    /// or its overlay storage path holds a `,`: podman's `-v` splits at a
    /// `:`, and the overlay options at a `,`, which fails the whole start
    /// (`podman::argv`).
    Unspellable,
    /// A part of its path is a symbolic link inside the folder named here
    /// (`podman::argv`): a mount of this session or that mount's overlay
    /// upper, where the container resolves the destination inside its own
    /// tree; or a folder a session container of this instance can write,
    /// where podman follows the link on the host. Either way the mount
    /// would land where the link points.
    LinkInside(PathBuf),
    /// It is, holds or lies in the folder named here (`podman::argv`): the
    /// program's config folder, the data folder's `setup`, `state`,
    /// overlay storage or saves, or another sandbox's HOME. A record in
    /// `setup` or `state` decides which file a unit starts; the stores
    /// and a HOME hold other sandboxes' data and Steam sign-in. No session
    /// may see or write them.
    OwnFolder(PathBuf),
    /// It lies below `/home/<name>` of another name than the host user's
    /// while the session's `/home` is the read-only link folder
    /// (`podman::argv`): the runtime cannot create the mount point there,
    /// and the whole start would fail.
    OtherHome,
    /// The part of its path named here could not be resolved, for the
    /// reason given (gone, cannot be looked at or read, a chain of links
    /// too long): where the mount would land is not known
    /// (`podman::argv`).
    Unresolved(PathBuf, String),
    /// The host cannot read it (a library or its `steamapps`, the compat
    /// tools folder), with the reason (`podman::argv`). Mounted, it would
    /// fail the start or show nothing; read as gone, a game of it would
    /// look uninstalled.
    Unreadable(String),
}

impl Cause {
    /// English, for logs and the manifest; surfaces translate by variant.
    pub fn detail(&self) -> String {
        match self {
            Cause::Absent => "not a folder on the host".to_owned(),
            Cause::HidesSystem => "it would hide the session's own system".to_owned(),
            Cause::Unspellable => "its path holds ':' or is not UTF-8, or it is mounted as an \
                                   overlay and it or its overlay storage path holds ','"
                .to_owned(),
            Cause::LinkInside(outer) => format!(
                "a part of its path is a symbolic link inside {}, which this session mounts or \
                 a session of this instance can write: the mount would land where the link points",
                outer.display()
            ),
            Cause::OwnFolder(folder) => format!(
                "it is, holds or lies in {}, podstage's own files or another sandbox's HOME, \
                 which no session may see",
                folder.display()
            ),
            Cause::OtherHome => {
                "it lies in another user's folder below /home, which is read-only in the session"
                    .to_owned()
            }
            Cause::Unresolved(part, why) => format!(
                "{} on its path could not be resolved ({why}): where the mount would land is \
                 not known",
                part.display()
            ),
            Cause::Unreadable(why) => format!("the host cannot read it: {why}"),
        }
    }
}

/// The session's `/home/<user>` link: the host home is `/home/<user>` and
/// resolves to `home`. Found by the caller; None when the host needs none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeLink {
    pub user: String,
    pub home: PathBuf,
}

/// `PRESSURE_VESSEL_FILESYSTEMS_RW` and `_RO` of a game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PvLists {
    pub rw: Vec<PathBuf>,
    pub ro: Vec<PathBuf>,
}

/// The folders `game` needs, in this order: the target's folder (an
/// absolute target), the workdir, a compat tool folder, the host prefix
/// folder (`Prefix::host_folder`; an owned one with its game folder
/// `games/<id>`, the user's as it is) and the lock folder, then the own
/// mounts. Derived folders are read-only except prefix and lock (Wine
/// writes the prefix, the runner takes the lock). A target, workdir or
/// tool folder that is relative or a system path is skipped: the session
/// has it already.
///
/// The system path guard is here, whatever the caller ran before: an own
/// mount, a prefix or a lock folder that resolves into a system path
/// (`/etc`, `/run`, `/home/player`) is never a row. [`hidden`] names it;
/// `games::model::left_out` leaves every game with a hidden folder out
/// (`Reason::HidesSystem`: without its prefix or its lock the game must
/// not run), and [`for_session`] reports it as [`Cause::HidesSystem`].
pub fn rows(game: &Game) -> Vec<MountRow> {
    sort(game).0
}

/// The folders [`rows`] drops because they would hide the session's own
/// system or HOME, in row order: the host prefix folder, the lock folder,
/// own mounts.
pub fn hidden(game: &Game) -> Vec<PathBuf> {
    sort(game).1
}

/// `(rows, hidden)` of `game`.
fn sort(game: &Game) -> (Vec<MountRow>, Vec<PathBuf>) {
    let mut derived: Vec<(PathBuf, Origin)> = Vec::new();
    if game.target.starts_with('/') {
        let target = pure(&game.target);
        let parent = target.parent().unwrap_or(Path::new("/")).to_path_buf();
        derived.push((parent, Origin::Target));
    }
    if let Some(workdir) = &game.workdir {
        derived.push((pure(workdir), Origin::Workdir));
    }
    if game.kind != Kind::Native && game.compat_tool.starts_with('/') {
        derived.push((pure(&game.compat_tool), Origin::Proton));
    }
    if let Some(host) = game.prefix().host_folder() {
        let dir = match host.path().parent() {
            Some(game_dir) if host.owned() => game_dir,
            _ => host.path(),
        };
        derived.push((dir.to_path_buf(), Origin::Prefix));
        if let Some(locks) = game.prefix().lock_dir() {
            derived.push((locks.to_path_buf(), Origin::Lock));
        }
    }
    let mut out = Vec::new();
    let mut hidden = Vec::new();
    for (path, origin) in derived {
        let writable = matches!(origin, Origin::Prefix | Origin::Lock);
        if path.is_absolute() && !is_system_path(&path) {
            out.push(MountRow {
                path,
                writable,
                origin,
            });
        } else if writable && is_system_path(&path) {
            hidden.push(path);
        }
    }
    for mount in &game.mounts {
        if mount.hides_system() {
            hidden.push(mount.path.clone());
        } else {
            out.push(MountRow {
                path: mount.path.clone(),
                writable: mount.writable,
                origin: Origin::Added,
            });
        }
    }
    (out, hidden)
}

/// The game runs on a prefix this program owns (a shared prefix): its game
/// folder `games/<id>` is bound by `podman::argv` from
/// `Parts::shared_prefixes`, never as a row. The one test for both sides:
/// [`for_session`] leaves out the folder of exactly these games and the
/// session start names exactly these; a game on one side only gets its
/// prefix bound twice (the start is refused) or not at all (Wine
/// makes a fresh prefix in the container, silently).
pub fn owned_prefix(game: &Game) -> bool {
    game.prefix().host_folder().is_some_and(|h| h.owned())
}

/// [`rows`] without podstage's own folders (the lock folder, the folder of
/// an owned prefix): the folders the entry's own paths name, as the
/// editors list them.
pub fn entry_rows(game: &Game) -> Vec<MountRow> {
    let owned = owned_prefix(game);
    rows(game)
        .into_iter()
        .filter(|r| r.origin != Origin::Lock && !(owned && r.origin == Origin::Prefix))
        .collect()
}

/// `rows` once per folder, sorted by path, writable if any row is. A
/// folder inside another one is dropped when the outer one gives the same
/// or more access; a writable folder inside a read-only one stays, as its
/// own bind on top of the overlay. The origin is the first row's. Merging
/// parts first and then their results gives the same list.
pub fn merge(rows: Vec<MountRow>) -> Vec<MountRow> {
    let mut by_path: BTreeMap<PathBuf, MountRow> = BTreeMap::new();
    for row in rows {
        by_path
            .entry(row.path.clone())
            .and_modify(|kept| kept.writable |= row.writable)
            .or_insert(row);
    }
    let covered = |row: &MountRow| {
        by_path.values().any(|outer| {
            outer.path != row.path
                && row.path.starts_with(&outer.path)
                && (outer.writable || !row.writable)
        })
    };
    by_path
        .values()
        .filter(|row| !covered(row))
        .cloned()
        .collect()
}

/// The folders of `games` (a session's kept games) that exist on the host,
/// merged, and the ones the session goes without, each once: a folder
/// [`hidden`] names ([`Cause::HidesSystem`]), or one that is not a
/// directory once its symlinks are followed (as `is_dir`) or cannot be
/// looked up ([`Cause::Absent`]). The caller merges the sandbox's
/// `extra_mounts` in with [`merge`].
///
/// The lock folder and an owned prefix's game folder `games/<id>` are no
/// rows here, only in [`rows`] (the pressure-vessel lists, the own folder
/// checks): `podman::argv` binds both itself, the lock folder read-only
/// and the game folder from `Parts::shared_prefixes`, as the session-files
/// contract says. A row of either would give podman one destination
/// twice, and a writable lock folder lets a session replace the lock
/// files, so two runners take one prefix silently. A hidden one is still
/// reported.
pub fn for_session(games: &[Game]) -> (Vec<MountRow>, Vec<Missing>) {
    let mut found = Vec::new();
    let mut missing: Vec<Missing> = Vec::new();
    let mut skip = |game: &Game, path: PathBuf, cause: Cause| {
        if !missing.iter().any(|m| m.path == path) {
            missing.push(Missing {
                game: game.id.clone(),
                path,
                cause,
            });
        }
    };
    for game in games {
        let (rows, hidden) = sort(game);
        for path in hidden {
            skip(game, path, Cause::HidesSystem);
        }
        let owned = owned_prefix(game);
        let bound = |row: &MountRow| match row.origin {
            Origin::Lock => true,
            Origin::Prefix => owned,
            _ => false,
        };
        for row in rows.into_iter().filter(|r| !bound(r)) {
            if fs::metadata(&row.path).is_ok_and(|m| m.is_dir()) {
                found.push(row);
            } else {
                skip(game, row.path, Cause::Absent);
            }
        }
    }
    (merge(found), missing)
}

/// The pressure-vessel lists of a game's `rows`: merged as [`merge`] does
/// (a folder in both lists has no defined winner), a path with `:` left
/// out (the lists' separator). Proton and umu-run show the game only
/// `/home/player` and their own paths: a folder missing here fails the
/// game with a bare exit code. With a `link`, a folder below its home is
/// listed in its `/home/<user>` spelling too.
pub fn pv_lists(rows: &[MountRow], link: Option<&HomeLink>) -> PvLists {
    let usable = rows
        .iter()
        .filter(|r| !r.path.as_os_str().as_encoded_bytes().contains(&b':'))
        .cloned()
        .collect();
    let mut out = PvLists::default();
    for row in merge(usable) {
        let alias = link.and_then(|l| alias(&row.path, l));
        let list = if row.writable {
            &mut out.rw
        } else {
            &mut out.ro
        };
        list.push(row.path);
        list.extend(alias);
    }
    out
}

/// `path` in the resolved spelling when it lies below `/home/<user>` of
/// the link: the inverse of [`alias`].
pub fn unalias(path: &Path, link: &HomeLink) -> Option<PathBuf> {
    let rel = path
        .strip_prefix(Path::new("/home").join(&link.user))
        .ok()?;
    Some(if rel.as_os_str().is_empty() {
        link.home.clone()
    } else {
        link.home.join(rel)
    })
}

/// `path` in its `/home/<user>` spelling when it lies below the link's
/// home. A user named like the sandbox user gets none: `/home/player` is
/// the sandbox HOME.
pub fn alias(path: &Path, link: &HomeLink) -> Option<PathBuf> {
    if Path::new(SANDBOX_HOME).file_name() == Some(link.user.as_ref()) {
        return None;
    }
    let rel = path.strip_prefix(&link.home).ok()?;
    let base = Path::new("/home").join(&link.user);
    Some(if rel.as_os_str().is_empty() {
        base
    } else {
        base.join(rel)
    })
}

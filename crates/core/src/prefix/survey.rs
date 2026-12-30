//! What a switch finds before it plans: each sandbox's own prefix with
//! its newness, the vaults and roots, the pin, the names a replaced
//! prefix and vault get.

use super::checks::refused;
use super::folders::{World, in_session};
use super::gamedir::GameDir;
use super::journal::{self};
use super::{copy, pin, rows};
use crate::config::trim_space;
use crate::error::Result;
use crate::fsx::{Folder, Kind};
use crate::games::model::{Game, Kind as GameKind};
use crate::run::Ctx;
use crate::sources::proton;
use podstage_proto::session_files::Ordered;
use podstage_proto::session_files::paths::SAVES_DIR;
use podstage_proto::{Code, GameId};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The newest mtime of the files at the top of a compat folder and its
/// `pfx`: Proton and umu rewrite the registry there on every run.
pub(super) fn stamp_of(folder: &Folder) -> u128 {
    let mut newest = 0;
    let mut scan = |f: &Folder| {
        for (name, kind) in f.entries().into_iter().flatten().flatten() {
            if kind == Kind::Regular
                && let Ok(Some(meta)) = f.lstat(&name)
                && let Ok(d) = meta.mtime.duration_since(std::time::UNIX_EPOCH)
            {
                newest = newest.max(d.as_nanos());
            }
        }
    };
    scan(folder);
    if let Ok(pfx) = folder.open_dir(OsStr::new("pfx")) {
        scan(&pfx);
    }
    newest
}

/// The survey of a to_shared: per sandbox of the config, shown or hidden.
#[derive(Default)]
pub(super) struct Survey {
    /// Folders that exist, for the desktop check.
    pub(super) sources: Vec<PathBuf>,
    /// Those holding a prefix, with their newness.
    pub(super) prefixes: Vec<(String, PathBuf, u128)>,
    pub(super) vaults: Vec<(String, String)>,
    pub(super) roots: Vec<(String, String)>,
    pub(super) unread: Vec<String>,
    pub(super) notes: Vec<String>,
}

/// The folder `path` below `home`: its parent opened beneath the HOME with
/// no link followed, and its entry (None: absent). Err: why it cannot be
/// told apart.
pub(super) fn look(
    home: &Path,
    path: &Path,
) -> std::result::Result<Option<(Folder, Kind)>, String> {
    let Some(rest) = path.parent().and_then(|p| p.strip_prefix(home).ok()) else {
        return Err(format!(
            "{} lies outside its HOME {}",
            path.display(),
            home.display()
        ));
    };
    let parts: Vec<&OsStr> = rest.iter().collect();
    let parent = match Folder::open_beneath(home, &parts, false) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "{} ({})",
                path.display(),
                crate::fsx::errno_name(&e)
            ));
        }
    };
    let name = path.file_name().unwrap_or_default();
    match parent.lstat(name) {
        Ok(None) => Ok(None),
        Ok(Some(meta)) => Ok(Some((parent, meta.kind))),
        Err(e) => Err(format!(
            "{} ({})",
            path.display(),
            crate::fsx::errno_name(&e)
        )),
    }
}

pub(super) fn holds_prefix(parent: &Folder, name: &OsStr) -> bool {
    parent
        .open_dir(name)
        .ok()
        .and_then(|d| copy::has_prefix(&d).ok())
        .unwrap_or(false)
}

pub(super) fn survey(
    ctx: &Ctx,
    world: &World,
    game: &Game,
    chosen: Option<&str>,
) -> Result<Survey> {
    let mut s = Survey::default();
    let taken = journal::taken(ctx, &game.id);
    for place in &world.places {
        let name = place.sid.to_string();
        s.vaults.push((
            name.clone(),
            world.v(&name, &game.id).to_string_lossy().into_owned(),
        ));
        let own = world.p(&place.home, game);
        let root = own
            .as_ref()
            .and_then(|p| in_session(&place.home, p))
            .map(|p| {
                if game.kind == GameKind::Proton {
                    format!("{p}/pfx")
                } else {
                    p
                }
            });
        let candidate = own.clone();
        if let Some(r) = root {
            s.roots.push((name.clone(), r));
        }
        let Some(path) = candidate else { continue };
        let text = path.to_string_lossy().into_owned();
        if taken.contains(&text) {
            s.notes.push(format!("{text} is another game's; not used"));
            continue;
        }
        let why = match look(&place.home, &path) {
            Err(why) => Some(format!("the prefix of {name} cannot be read: {why}")),
            Ok(Some((_, Kind::Link))) => Some(format!(
                "the prefix of {name} is a symbolic link: {text}; move it by hand"
            )),
            Ok(Some((parent, _))) => {
                s.sources.push(path.clone());
                let fname = path.file_name().unwrap_or_default();
                if holds_prefix(&parent, fname) {
                    let newness = parent.open_dir(fname).map(|d| stamp_of(&d)).unwrap_or(0);
                    s.prefixes.push((name.clone(), path.clone(), newness));
                }
                None
            }
            Ok(None) => {
                let steam = place.home.join(crate::paths::steam_home::ROOT);
                match std::fs::symlink_metadata(&steam) {
                    Ok(m) if m.is_dir() => None,
                    _ => Some(format!(
                        "the prefix of {name} is missing: {text}; {} holds no Steam folder",
                        place.home.display()
                    )),
                }
            }
        };
        if let Some(why) = why {
            if chosen == Some(name.as_str()) {
                return Err(refused(Code::PrefixChangeFailed, why));
            }
            s.notes
                .push(format!("{why}; left where it is, not listed as a backup"));
            s.unread.push(why);
        }
    }
    Ok(s)
}

pub(super) fn ordered(items: impl IntoIterator<Item = (String, String)>) -> Ordered<String> {
    Ordered(items.into_iter().collect())
}

/// The tool the prefix keeps: the sandbox Steam's mapping for the
/// shortcut in `sandbox` (only a tool name is taken), else the entry's
/// `compat_tool`, else that sandbox's default, then [`pin::pin_for`].
pub(super) fn pin_of(
    ctx: &Ctx,
    world: &World,
    game: &Game,
    sandbox: Option<&str>,
) -> Result<String> {
    let mut found = String::new();
    if let Some(place) = sandbox.and_then(|s| world.place(s)) {
        found = proton::mapped_tool(&place.home, game.appid()).unwrap_or_default();
        if found.is_empty() {
            found = trim_space(&game.compat_tool).to_owned();
        }
        if found.is_empty() {
            found = proton::default_tool(ctx, &place.home).unwrap_or_default();
        }
        if found.starts_with("steamlinuxruntime") || !rows::tool_name(&found) {
            found.clear();
        }
    }
    pin::pin_for(ctx, game, &found)
}

/// `replaced` and `vault_replaced` of a new change: S and SV go aside
/// when they hold anything, never under the game's new prefix.
pub(super) fn replaced_names(
    world: &World,
    dir: &GameDir,
    game: &GameId,
    stamp: &str,
) -> (String, String) {
    let full = |f: &Folder, n: &str| {
        f.lstat(OsStr::new(n)).ok().flatten().is_some()
            && !f
                .open_dir(OsStr::new(n))
                .and_then(|d| copy::is_empty(&d))
                .unwrap_or(false)
    };
    let replaced = if full(dir.folder(), super::folders::PREFIX) {
        world.replaced(game, stamp).to_string_lossy().into_owned()
    } else {
        String::new()
    };
    let shared = Folder::open_beneath(
        &world.data,
        &[
            OsStr::new(SAVES_DIR),
            OsStr::new(podstage_proto::session_files::paths::SHARED_VAULT),
        ],
        false,
    );
    let vault = if shared.is_ok_and(|f| full(&f, game.as_str())) {
        world
            .vault_replaced(game, stamp)
            .to_string_lossy()
            .into_owned()
    } else {
        String::new()
    };
    (replaced, vault)
}

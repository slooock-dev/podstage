//! Prefix folders no session runs and no backup lists. Reads only, no
//! sizes. Nothing here may delete: a folder named here can hold saves.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::{GameId, Sid};

use super::folders::{PREFIX, World};
use super::{backups, survey};
use crate::config::PrefixMode;
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind};
use crate::games::model;
use crate::run::Ctx;

/// A prefix no session runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Leftover {
    /// `games/<id>/prefix` of a game without an entry.
    Orphan { game: GameId, path: PathBuf },
    /// A sandbox's own prefix of a game that is shared now or hidden there;
    /// hidden, it is used again once the game is shown.
    Parallel {
        sandbox: Sid,
        game: GameId,
        path: PathBuf,
        hidden: bool,
    },
}

/// Every game id with a folder under `games/`, listed or not, sorted;
/// none without the folder. Links are not followed.
pub(crate) fn stored_ids(ctx: &Ctx) -> Result<Vec<GameId>> {
    let dir = ctx.paths.games_dir();
    let fail = |e: io::Error| Error::io("list", &dir, &e);
    let folder = match Folder::open_beneath(&dir, &[], false) {
        Ok(folder) => folder,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(fail(e)),
    };
    let mut out = Vec::new();
    for name in folder.names().map_err(fail)? {
        let is_dir = folder
            .lstat(&name)
            .map_err(fail)?
            .is_some_and(|m| m.kind == Kind::Dir);
        if let Some(Ok(id)) = name.to_str().map(GameId::parse)
            && is_dir
        {
            out.push(id);
        }
    }
    out.sort();
    Ok(out)
}

/// The leftover prefixes: the orphans, then per sandbox its parallel
/// ones. A folder a backup lists (links resolved) is that backup. Steam
/// makes an empty `compatdata/<appid>` for every game it lists: only a
/// folder that holds a prefix counts.
pub(crate) fn leftovers(ctx: &Ctx) -> Result<Vec<Leftover>> {
    let world = World::load(ctx)?;
    let stored = stored_ids(ctx)?;
    let mut listed = Vec::new();
    let ids = world.games.iter().map(|g| &g.id).chain(&stored);
    for id in ids {
        // A list that does not read is reported with the backups.
        for entry in backups::list(ctx, id).unwrap_or_default() {
            listed.push(fsx::canonicalize_lax(Path::new(&entry.entry.path)));
        }
    }
    let is_listed = |path: &Path| listed.contains(&fsx::canonicalize_lax(path));
    let mut out = Vec::new();
    let games = ctx.paths.games_dir();
    for id in &stored {
        if world.games.iter().any(|g| &g.id == id) {
            continue;
        }
        let path = games.join(id.as_str()).join(PREFIX);
        let there = Folder::open_beneath(&games, &[OsStr::new(id.as_str())], false)
            .and_then(|f| f.lstat(OsStr::new(PREFIX)))
            .is_ok_and(|m| m.is_some());
        if there && !is_listed(&path) {
            out.push(Leftover::Orphan {
                game: id.clone(),
                path,
            });
        }
    }
    for (sandbox, place) in world.cfg.sandboxes.iter().zip(&world.places) {
        for game in &world.games {
            let hidden = sandbox.hidden_games.contains(&game.id);
            let mode = game.prefix().mode();
            if !(mode == PrefixMode::Shared || hidden && mode == PrefixMode::Parallel) {
                continue;
            }
            let Some(path) = model::parallel_dir(&place.home, game) else {
                continue;
            };
            if holds(&place.home, &path) && !is_listed(&path) {
                out.push(Leftover::Parallel {
                    sandbox: place.sid.clone(),
                    game: game.id.clone(),
                    path,
                    hidden,
                });
            }
        }
    }
    Ok(out)
}

/// `path`, below the sandbox HOME `home`, holds a prefix; no link below
/// the HOME is followed.
fn holds(home: &Path, path: &Path) -> bool {
    let Ok(rest) = path.strip_prefix(home) else {
        return false;
    };
    let mut parts: Vec<&OsStr> = rest.iter().collect();
    let Some(name) = parts.pop() else {
        return false;
    };
    Folder::open_beneath(home, &parts, false)
        .is_ok_and(|parent| survey::holds_prefix(&parent, name))
}

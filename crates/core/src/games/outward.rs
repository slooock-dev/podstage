//! Links below a game folder that lead out of every game folder.
//!
//! A device may mount any folder inside `app.game_dirs` writable, so a
//! session can replace a folder there with a link. Once no entry writes
//! the folder above it any more, no folder of
//! [`super::places::writable`] holds the link, and the start's link check
//! (`podman::argv::links`) follows it as the user's own: podman binds
//! wherever it points (`~/Games/evil` to `~/.ssh`, writable). So every
//! game folder counts as a place a session can write, for the links that
//! leave the game folders: a game with such a link on the way to a folder
//! it mounts is left out of the start
//! ([`super::model::Reason::LinkOutOfGameFolders`]). A link whose target
//! lies inside a game folder reaches nothing a device could not name and
//! is followed. Removed, this check exposes the host folder such a link
//! names to the session, writable where the row is, silently. The walk
//! is the start's link check's (`podman::argv::links::outward_link`).

use std::path::PathBuf;

use crate::config::Config;
use crate::error::Result;
use crate::paths;
use crate::podman::argv::outward_link;
use crate::run::Ctx;

use super::model::Game;
use super::mounts;

/// The game folders of `cfg`, folded, then each as it resolves
/// ([`paths::with_canonical`]): a comparison meets a folder in either
/// spelling. A `~` form without a known home is the config's error.
pub fn folders(ctx: &Ctx, cfg: &Config) -> Result<Vec<PathBuf>> {
    let dirs = cfg.game_dirs(&ctx.paths)?;
    Ok(paths::with_canonical(
        dirs.iter().map(|d| paths::normalize(d)).collect(),
    ))
}

/// The first link on the way to a folder `game` mounts
/// ([`mounts::rows`]) that lies below a game folder of `folders` and
/// leads out of all of them, None without one.
pub fn link_of(game: &Game, folders: &[PathBuf]) -> Option<PathBuf> {
    if folders.is_empty() {
        return None;
    }
    mounts::rows(game)
        .iter()
        .find_map(|row| outward_link(&row.path, folders))
}

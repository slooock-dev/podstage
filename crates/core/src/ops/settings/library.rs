//! The folder of this host's own Steam library (`host.steam_library`). Set
//! on the host only: a device that could name it would have a folder of its
//! choice made and every sandbox mount it. No route reads or changes it.

use std::path::{Path, PathBuf};

use crate::config::{self, field};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder};
use crate::games::model::Roots;
use crate::run::{Caller, Ctx};
use crate::saves::candidates::home_relative;
use crate::steam::shared::{self, Place};

const KEY: &str = "steam_library";

/// Where installs go now ([`shared::place`]).
pub fn steam_library(ctx: &Ctx) -> Result<Place> {
    shared::place(ctx, &config::load(ctx)?)
}

/// Sets the folder to `dir`, absolute or `~/...`, stored resolved and as
/// `~/...` inside the home; empty goes back to the default rule of
/// [`shared::place`], and the folder set before stays as it is. The folder
/// is made a library first ([`shared::make`]): only one that carries the
/// marker is told from the mount point of a drive that is away. Nothing is
/// made for a folder the config refuses or the desktop Steam has. The
/// answer is where installs go now.
pub fn set_steam_library(ctx: &Ctx, caller: Caller, dir: &str) -> Result<Place> {
    crate::ops::local_only(&caller, "a change of the Steam library's folder")?;
    let stored = match dir {
        "" => None,
        dir => Some(made(ctx, dir)?),
    };
    config::update(ctx, |cfg| {
        cfg.host.steam_library = stored;
        Ok(())
    })?;
    steam_library(ctx)
}

/// `dir` as a library, in the form the config stores.
fn made(ctx: &Ctx, dir: &str) -> Result<String> {
    let roots = Roots::resolve(&ctx.paths);
    let named = PathBuf::from(roots.expand(dir)?);
    if !named.is_absolute() {
        return Err(field(KEY, "an absolute path or ~/..."));
    }
    let folder = fsx::canonicalize_lax(&named);
    let stored = home_relative(&roots, &folder);
    let mut trial = config::load(ctx)?;
    trial.host.steam_library = Some(stored.clone());
    trial.validate_for(&ctx.paths)?;
    shared::beside_desktop(ctx, &folder)?;
    if folder == fsx::canonicalize_lax(&ctx.paths.default_steam_library()) {
        let data = &ctx.paths.data_dir;
        Folder::own(data).map_err(|e| Error::io("create", data, &e))?;
    }
    if !folder.parent().is_some_and(Path::is_dir) {
        return Err(field(KEY, "the folder above it does not exist"));
    }
    if folder.exists() && !folder.is_dir() {
        return Err(field(KEY, "is no folder"));
    }
    shared::make(&folder)?;
    Ok(stored)
}

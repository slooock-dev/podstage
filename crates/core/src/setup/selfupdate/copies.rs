//! The config and the device store as they were before another version was
//! started: a newer one may write a key or a file the older refuses to
//! read, and would then run without its settings and sign every device out.
//!
//! The copies hold what the store holds, hashes of tokens and the invite:
//! files of mode 0600 in folders of mode 0700. They are complete or not
//! there, since a cut copy put back would lose the rest: they are made
//! under another name and renamed.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::auth;
use crate::error::{Error, Result};
use crate::fsx::{self, failpoint};
use crate::paths::Paths;
use crate::run::Ctx;

const CONFIG: &str = "podstage.toml";

fn dir(paths: &Paths) -> PathBuf {
    paths.state_dir().join("update-copies")
}

fn unfinished(paths: &Paths) -> PathBuf {
    paths.state_dir().join("update-copies.new")
}

/// Whether complete copies are there.
pub(super) fn there(ctx: &Ctx) -> bool {
    dir(&ctx.paths).is_dir()
}

/// Copies both. The service does not run, so nothing changes meanwhile.
pub(super) fn take(ctx: &Ctx) -> Result<()> {
    drop_all(ctx)?;
    let to = unfinished(&ctx.paths);
    for (from, rel) in present(&ctx.paths)? {
        let bytes = fs::read(&from).map_err(|e| Error::io("read", &from, &e))?;
        fsx::write_private(&to.join(rel), &bytes)?;
    }
    // Nothing to copy is a complete copy too.
    fs::create_dir_all(&to).map_err(|e| Error::io("create", &to, &e))?;
    let done = dir(&ctx.paths);
    failpoint::step("rename")
        .and_then(|()| fs::rename(&to, &done))
        .map_err(|e| Error::io("rename", &to, &e))?;
    let state = ctx.paths.state_dir();
    fsx::sync_folder(&state).map_err(|e| Error::io("sync", &state, &e))
}

/// The config file and the files of the device store that exist, each with
/// its name among the copies.
fn present(paths: &Paths) -> Result<Vec<(PathBuf, PathBuf)>> {
    let config = (paths.config_file(), PathBuf::from(CONFIG));
    let store = auth::STORE_FILES.iter().map(|name| {
        (
            auth::store_dir(paths).join(name),
            Path::new("web").join(name),
        )
    });
    let mut found = Vec::new();
    for (path, rel) in std::iter::once(config).chain(store) {
        match fs::symlink_metadata(&path) {
            Ok(_) => found.push((path, rel)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io("read", &path, &e)),
        }
    }
    Ok(found)
}

/// Puts both back as they were: a file made since goes, one that did not
/// change is not written. Without complete copies nothing changes. Can be
/// repeated.
pub(super) fn put_back(ctx: &Ctx) -> Result<()> {
    if !there(ctx) {
        return Ok(());
    }
    let from = dir(&ctx.paths);
    for (path, rel) in present(&ctx.paths)? {
        if !from.join(&rel).exists() {
            failpoint::step("remove")
                .and_then(|()| fs::remove_file(&path))
                .map_err(|e| Error::io("remove", &path, &e))?;
        }
    }
    let config = from.join(CONFIG);
    if let Some(bytes) = read(&config)? {
        fsx::write_if_changed(&ctx.paths.config_file(), &bytes)?;
    }
    for name in auth::STORE_FILES {
        let Some(bytes) = read(&from.join("web").join(name))? else {
            continue;
        };
        let to = auth::store_dir(&ctx.paths).join(name);
        if !fs::read(&to).is_ok_and(|now| now == bytes) {
            fsx::write_private(&to, &bytes)?;
        }
    }
    Ok(())
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io("read", path, &e)),
    }
}

/// Removes the copies, complete or not.
pub(super) fn drop_all(ctx: &Ctx) -> Result<()> {
    let state = ctx.paths.state_dir();
    let Ok(folder) = fsx::Folder::own(&state) else {
        return Ok(());
    };
    for path in [dir(&ctx.paths), unfinished(&ctx.paths)] {
        failpoint::step("remove").map_err(|e| Error::io("remove", &path, &e))?;
        match folder.remove_all(path.file_name().unwrap_or(OsStr::new(""))) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(Error::io("remove", &path, &e));
            }
            _ => {}
        }
    }
    Ok(())
}

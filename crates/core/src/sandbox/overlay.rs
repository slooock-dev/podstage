//! Overlay storage: where a sandbox's writes onto the shared libraries
//! live. Each shared library mounts as an overlay with the host folder as
//! read-only lower layer; upper and work lie in
//! `<data dir>/overlays/<key>/<slot>/`, never inside the HOME (writing an
//! active overlay's upper through the HOME bind is undefined).
//!
//! The formulas are 0.10's and existing data depends on them: the key is
//! `sha1(resolved HOME)[:12]`, the slot `<parent name>-sha1(library)[:10]`.
//! A changed formula, or another rule of resolving the HOME, orphans the
//! sandbox-side game updates of every sandbox without a message.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use podstage_proto::Code;
use sha1::{Digest, Sha1};

use crate::error::{Error, Result};
use crate::fsx;
use crate::paths;
use crate::run::Ctx;

/// Upper and work of one library's overlay mount: siblings below `root`,
/// so they share a file system, as overlayfs requires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayDirs {
    /// The sandbox's overlay storage, `<data dir>/overlays/<key>`.
    pub root: PathBuf,
    pub upper: PathBuf,
    pub work: PathBuf,
}

/// The first 12 hex digits of the SHA-1 of `resolved_home`'s bytes. The
/// caller resolves ([`paths::resolve`]); [`root`] does.
pub fn key(resolved_home: &Path) -> String {
    hex_prefix(resolved_home.as_os_str().as_bytes(), 12)
}

/// `<name of the library's parent>-<first 10 hex digits of the SHA-1 of
/// the library path>`. The path is taken as written, not resolved, in
/// Python's `str(Path)` spelling: repeated slashes, a trailing slash and
/// `.` components dropped, `..` kept.
pub fn slot(library: &Path) -> String {
    let spelled: PathBuf = library
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    let parent = spelled.parent().and_then(|p| p.components().next_back());
    let name = match parent {
        Some(Component::Normal(name)) => name.to_string_lossy().into_owned(),
        Some(Component::ParentDir) => "..".to_owned(),
        _ => String::new(),
    };
    format!("{name}-{}", hex_prefix(spelled.as_os_str().as_bytes(), 10))
}

/// The overlay storage of the sandbox HOME `home`: `<data dir>/overlays/`
/// and the key of the resolved HOME. Creates nothing.
pub fn root(ctx: &Ctx, home: &Path) -> PathBuf {
    root_of_key(ctx, &key(&paths::resolve(home)))
}

/// The overlay storage of `key`.
pub fn root_of_key(ctx: &Ctx, key: &str) -> PathBuf {
    ctx.paths.overlays_dir().join(key)
}

/// Upper and work for `library` of the sandbox HOME `home`. Creates
/// nothing.
pub fn dirs(ctx: &Ctx, home: &Path, library: &Path) -> OverlayDirs {
    let root = root(ctx, home);
    let slot = root.join(slot(library));
    OverlayDirs {
        upper: slot.join("upper"),
        work: slot.join("work"),
        root,
    }
}

/// Moves the overlay storage of `old_home` to the key of `new_home`, both
/// resolved now. See [`move_key`].
pub fn rekey(ctx: &Ctx, old_home: &Path, new_home: &Path) -> Result<()> {
    move_key(
        ctx,
        &key(&paths::resolve(old_home)),
        &key(&paths::resolve(new_home)),
    )
    .map(drop)
}

/// Moves the storage of key `from` to key `to` with one rename in the
/// overlays folder. True when it moved something; nothing to move (no
/// storage, or one key) is no error. `Code::MoveFailed` when storage
/// exists under `to` already (two sandboxes' writes are never merged) or
/// the rename fails. A caller that moves the HOME computes `from` before
/// the HOME moves: resolved afterwards, a HOME that is a link would name
/// another key, and the storage would stay behind silently.
pub fn move_key(ctx: &Ctx, from: &str, to: &str) -> Result<bool> {
    if from == to {
        return Ok(false);
    }
    let (src, dst) = (root_of_key(ctx, from), root_of_key(ctx, to));
    match fs::symlink_metadata(&src) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(move_failed(&src, &dst, &e)),
    }
    if fs::symlink_metadata(&dst).is_ok() {
        return Err(Error::new(
            Code::MoveFailed,
            format!(
                "overlay storage {} exists already; it belongs to no sandbox \
                 at the new place and is not merged",
                dst.display()
            ),
        ));
    }
    fsx::failpoint::step("overlay storage rename")
        .and_then(|()| fs::rename(&src, &dst))
        .map_err(|e| move_failed(&src, &dst, &e))?;
    Ok(true)
}

fn move_failed(src: &Path, dst: &Path, e: &io::Error) -> Error {
    Error::new(
        Code::MoveFailed,
        format!(
            "cannot move the overlay storage {} to {}: {e}",
            src.display(),
            dst.display()
        ),
    )
}

/// The first `n` hex digits of the SHA-1 of `bytes`.
fn hex_prefix(bytes: &[u8], n: usize) -> String {
    let mut out = String::with_capacity(40);
    for b in Sha1::digest(bytes) {
        // Writing to a String does not fail.
        let _ = write!(out, "{b:02x}");
    }
    out.truncate(n);
    out
}

//! Moving recorded pair identities with a folder that was moved (R-SAV-08,
//! T-SAV-20, T-SAV-25).
//!
//! An identity names a root only while the folder there is the folder that
//! was synced. Rebased onto a folder no sync ran on, the agreed state goes
//! to other saves: the next pre reads them as the sandbox's changes and
//! mirrors them over the host's, silently. Call [`rebase`] only once the
//! folder sits at its new root (moved, never copied over or replaced).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::session_files::paths::VAULT_SNAPSHOTS;
use podstage_proto::session_files::{Loose, SnapshotIdentityFile, VaultStateFile, limits};

use crate::error::{Error, Result};
use crate::fsx::Kind;
use crate::run::Ctx;

use super::vault::{Vault, VaultGuard};

/// Identity `[host, path]` with its session path moved from root `old` to
/// `new`: the path equal to `old`, or below it (`old` without trailing
/// slashes, then `/`). Any other path stays: exact roots only. The one
/// rule of an identity move: the vault step of a prefix change calls it
/// too. A root that is empty or `/`, or an empty `new`, names no folder
/// and moves nothing: taken as a root, every identity would move onto it.
pub fn rebase_identity(ident: &[String; 2], old: &str, new: &str) -> [String; 2] {
    let (host, path) = (&ident[0], &ident[1]);
    let base = old.trim_end_matches('/');
    if base.is_empty() || new.is_empty() {
        return ident.clone();
    }
    if path == old {
        return [host.clone(), new.to_owned()];
    }
    match path.strip_prefix(base).filter(|rest| rest.starts_with('/')) {
        Some(rest) => [host.clone(), format!("{new}{rest}")],
        None => ident.clone(),
    }
}

/// Moves every recorded identity of the vault at `dir` along `moved`
/// (`(old root, new root)`, applied in order): `state.json` first, then
/// each snapshot's `*.json`. A file is rewritten only when it changes; a
/// snapshot file that cannot be read stays as it is. Run again after a
/// kill, it finishes the rest: the carry takes the state's identity on the
/// new root as proof of the move ([`names_root`]). No vault: nothing.
///
/// Takes the vault lock, creating a missing lock file (a host taker), and
/// waits at most `VaultLockFile.wait`. A `state.json` that cannot be read
/// refuses the whole rebase and names the file: the move stays unsettled.
pub fn rebase(ctx: &Ctx, dir: &Path, moved: &[(PathBuf, PathBuf)]) -> Result<()> {
    let vault = match Vault::open(dir) {
        Ok(vault) => vault,
        Err(e) if e.code == Code::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let text = |p: &PathBuf| {
        p.to_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::new(Code::Invalid, format!("{} is not UTF-8", p.display())))
    };
    let moves = moved
        .iter()
        .map(|(o, n)| Ok((text(o)?, text(n)?)))
        .collect::<Result<Vec<(String, String)>>>()?;
    let guard = vault.lock_creating(ctx)?;
    let mut state = vault.state()?;
    if rebase_state(&mut state, &moves) {
        guard.write_state(&state)?;
    }
    rebase_snapshots(&guard, |_| true, &moves)
}

/// `ident` moved along `moves` (`(old root, new root)`, in order).
fn along(ident: &[String; 2], moves: &[(String, String)]) -> [String; 2] {
    moves
        .iter()
        .fold(ident.clone(), |id, (o, n)| rebase_identity(&id, o, n))
}

/// Moves every identity of `state` along `moves`; true when one changed.
/// Writes nothing: the caller writes the state under its vault lock.
pub(crate) fn rebase_state(state: &mut VaultStateFile, moves: &[(String, String)]) -> bool {
    let mut changed = false;
    for entry in state.pairs.values_mut() {
        if let Some(Loose::Typed(ident)) = &entry.identity {
            let to = along(ident, moves);
            if to != *ident {
                entry.identity = Some(Loose::Typed(to));
                changed = true;
            }
        }
    }
    changed
}

/// Moves the identity in each `*.json` of the snapshots of `guard`'s
/// vault whose name `pick` takes along `moves`, under that guard. A file
/// is rewritten only when it changes; one that cannot be read stays.
pub(crate) fn rebase_snapshots(
    guard: &VaultGuard<'_>,
    pick: impl Fn(&str) -> bool,
    moves: &[(String, String)],
) -> Result<()> {
    let vault = guard.vault();
    let Ok(Some(snaps)) = vault.snapshots() else {
        return Ok(());
    };
    for name in vault.snapshot_names().into_iter().filter(|n| pick(n)) {
        let Ok(snap) = snaps.open_dir(OsStr::new(&name)) else {
            continue;
        };
        let at = vault.path().join(VAULT_SNAPSHOTS).join(&name);
        let mut files: Vec<String> = snap
            .names()
            .map_err(|e| Error::io("read", &at, &e))?
            .into_iter()
            .filter_map(|n| n.into_string().ok())
            .filter(|n| n.ends_with(".json"))
            .filter(|n| matches!(snap.lstat(OsStr::new(n)), Ok(Some(m)) if m.kind == Kind::Regular))
            .collect();
        files.sort();
        for file in files {
            let read = snap.read_regular(OsStr::new(&file), limits::SNAPSHOT_IDENTITY_FILE_BYTES);
            let Ok(Some(bytes)) = read else {
                continue;
            };
            let Ok(mut data) = serde_json::from_slice::<SnapshotIdentityFile>(&bytes) else {
                continue;
            };
            let Some(Loose::Typed(ident)) = &data.identity else {
                continue;
            };
            let to = along(ident, moves);
            if to != *ident {
                data.identity = Some(Loose::Typed(to));
                guard.write_identity(&snap, &at, OsStr::new(&file), &data)?;
            }
        }
    }
    Ok(())
}

/// Whether an identity of the agreed state of the vault at `dir` lies at
/// session root `root` (the root itself or below it). Snapshots are not
/// read: one on `root` does not prove that the folder there is the synced
/// one. No vault, or a state that cannot be read: false.
pub fn names_root(dir: &Path, root: &str) -> bool {
    names_root_read(dir, root).unwrap_or(false)
}

/// [`names_root`] with no answer kept apart: no vault is false, a vault or
/// state that cannot be read is the error. A caller that drops a proof on
/// false must not read the error as false.
pub fn names_root_read(dir: &Path, root: &str) -> Result<bool> {
    let base = root.trim_end_matches('/');
    let state = match Vault::open(dir) {
        Ok(vault) => vault.state()?,
        Err(e) if e.code == Code::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    Ok(state.pairs.values().any(|e| match &e.identity {
        Some(Loose::Typed([_, path])) => {
            path == base || path.strip_prefix(base).is_some_and(|r| r.starts_with('/'))
        }
        _ => false,
    }))
}

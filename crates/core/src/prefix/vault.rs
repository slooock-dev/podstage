//! The vault step of a switch to the shared prefix: the sandboxes' save
//! vaults merge into the shared vault SV (R-SAV-27). SV takes the chosen
//! sandbox's agreed state without its running marker, every identity on
//! that sandbox's prefix root moved to the shared root: its manifest
//! describes exactly the moved folder, so the first sync after the merge
//! records no conflict. Every source vault's snapshots move in as
//! `<ts>-<side>-from-<sandbox>-<reason>`, their identities rewritten; its
//! `pairs.json` becomes `pairs.json.retired` so no watcher syncs the old
//! vault, which keeps its state and log. Each part is idempotent: a kill
//! anywhere is finished by the next run.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

use podstage_proto::session_files::paths::{
    SAVES_DIR, SHARED_VAULT, VAULT_PAIRS, VAULT_PAIRS_RETIRED, VAULT_SNAPSHOTS,
};
use podstage_proto::session_files::{SwitchFile, VaultStateFile, is_stamp};
use podstage_proto::{Code, GameId};

use super::folders::World;
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind};
use crate::run::Ctx;
use crate::saves::rebase::{rebase_snapshots, rebase_state};
use crate::saves::vault::Vault;

const FROM: &str = "from-";

fn saves(world: &World) -> io::Result<Folder> {
    Folder::own(&world.data.join(SAVES_DIR))
}

/// The state of the vault folder `vault` (at `path`) as the save engine
/// reads it: None for a vault without one, `StoreInvalid` naming the file
/// for one that does not read. Passed over, an unreadable state would let
/// a switch merge another sandbox's saves over it and retire its pairs,
/// silently.
pub(crate) fn state_of(vault: Folder, path: &Path) -> Result<Option<VaultStateFile>> {
    Vault::at(path.to_path_buf(), vault)
        .state_file()
        .map_err(|mut e| {
            if e.code != Code::StoreInvalid {
                e.code = Code::StoreInvalid;
                e = e.with("path", path.join("state.json").to_string_lossy().as_ref());
            }
            e
        })
}

/// The vault step of `j` for `game`. Returns the lines it logs. The
/// chosen vault's state is read before anything is written: one that
/// does not read refuses the step (`StoreInvalid`) with nothing changed.
/// SV's state and identity files are written by the save engine's own
/// writers ([`Vault`]) under SV's vault lock, so nothing writes a vault
/// in a second way or past a holder of its lock; a held lock refuses the
/// step after `VaultLockFile.wait` (`LockBusy`) and the next run finishes
/// it.
pub(crate) fn merge(
    ctx: &Ctx,
    world: &World,
    j: &SwitchFile,
    game: &GameId,
) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    let sv_path = world.sv(game);
    let io_err = |e: io::Error| Error::io("merge the save vaults into", &sv_path, &e);
    let saves = saves(world).map_err(io_err)?;
    let gid = OsStr::new(game.as_str());
    let vaults: Vec<(String, String)> = j.vaults.as_ref().map(|m| m.0.clone()).unwrap_or_default();
    let chosen = j
        .state_from
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| j.sandbox.clone())
        .unwrap_or_default();
    let open_vault = |name: &str| -> io::Result<Option<Folder>> {
        match saves.open_below(&[OsStr::new(name), gid], false) {
            Ok(f) => Ok(Some(f)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    };
    let state = if vaults.iter().any(|(n, _)| *n == chosen)
        && let Some(vault) = open_vault(&chosen).map_err(io_err)?
    {
        state_of(vault, &world.v(&chosen, game))?
    } else {
        None
    };
    let shared = saves
        .open_below(&[OsStr::new(SHARED_VAULT)], true)
        .map_err(io_err)?;
    if let Some(kept) = j.vault_replaced.as_deref().filter(|k| !k.is_empty()) {
        let kept_name = std::path::Path::new(kept).file_name().unwrap_or_default();
        if shared.lstat(kept_name).map_err(io_err)?.is_none()
            && shared.lstat(gid).map_err(io_err)?.is_some()
        {
            shared.rename(gid, &shared, kept_name).map_err(io_err)?;
            shared.sync().map_err(io_err)?;
            lines.push(format!("kept the existing {} as {kept}", sv_path.display()));
        }
    }
    let new = j.new_root.clone().unwrap_or_default();
    let roots = j.roots.as_ref().map(|m| m.0.clone()).unwrap_or_default();
    let root_of = |n: &str| {
        roots
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let sv_folder = shared.open_below(&[gid], true).map_err(io_err)?;
    fsx::failpoint::reached("vault merge", &sv_path);
    let sv = Vault::at(sv_path.clone(), sv_folder);
    let guard = sv.lock_creating(ctx)?;
    if let Some(mut state) = state {
        state.running = None;
        rebase_state(&mut state, &[(root_of(&chosen), new.clone())]);
        guard.write_state(&state)?;
        lines.push(format!(
            "save state of {chosen} merged into {}",
            sv_path.display()
        ));
    }
    let order: Vec<&(String, String)> = vaults
        .iter()
        .filter(|(n, _)| *n == chosen)
        .chain(vaults.iter().filter(|(n, _)| *n != chosen))
        .collect();
    for (name, _) in order {
        let Some(vault) = open_vault(name).map_err(io_err)? else {
            continue;
        };
        let moved = move_snapshots(&vault, sv.folder(), name).map_err(io_err)?;
        rebase_snapshots(
            &guard,
            |snap| from_sandbox(snap, name),
            &[(root_of(name), new.clone())],
        )?;
        if moved > 0 {
            lines.push(format!(
                "moved {moved} save snapshots of {name} into {}",
                sv_path.display()
            ));
        }
        if vault
            .lstat(OsStr::new(VAULT_PAIRS))
            .map_err(io_err)?
            .is_some()
        {
            vault
                .replace(OsStr::new(VAULT_PAIRS), OsStr::new(VAULT_PAIRS_RETIRED))
                .map_err(io_err)?;
            lines.push(format!(
                "the vault of {name} retired ({VAULT_PAIRS} renamed)"
            ));
        }
    }
    Ok(lines)
}

/// `<ts>-<side>-<reason>` with a stamp `ts`: a snapshot's name.
fn snapshot_parts(name: &str) -> Option<(&str, &str, &str)> {
    let mut it = name.splitn(3, '-');
    let (ts, side, reason) = (it.next()?, it.next()?, it.next()?);
    is_stamp(ts).then_some((ts, side, reason))
}

fn move_snapshots(vault: &Folder, sv: &Folder, sandbox: &str) -> io::Result<usize> {
    let snaps = match vault.open_dir(OsStr::new(VAULT_SNAPSHOTS)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let dest = sv.open_below(&[OsStr::new(VAULT_SNAPSHOTS)], true)?;
    let mut names: Vec<String> = snaps
        .entries()?
        .filter_map(|e| e.ok())
        .filter(|(_, k)| *k == Kind::Dir)
        .filter_map(|(n, _)| n.into_string().ok())
        .collect();
    names.sort();
    let mut moved = 0;
    for name in names {
        let Some((ts, side, reason)) = snapshot_parts(&name) else {
            continue;
        };
        let to = format!("{ts}-{side}-{FROM}{sandbox}-{reason}");
        if dest.lstat(OsStr::new(&to))?.is_some() {
            continue;
        }
        match snaps.rename(OsStr::new(&name), &dest, OsStr::new(&to)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                let tmp = format!(".{to}.partial");
                super::copy::remove_copy(&dest, OsStr::new(&tmp))?;
                let src = snaps.open_dir(OsStr::new(&name))?;
                super::copy::copy_new(&src, &dest, OsStr::new(&tmp), |_| Ok(()))?;
                dest.rename(OsStr::new(&tmp), &dest, OsStr::new(&to))?;
            }
            Err(e) => return Err(e),
        }
        moved += 1;
    }
    dest.sync()?;
    Ok(moved)
}

/// `rest` (after `<ts>-<side>-`) is `from-<sandbox>-<reason>` of exactly
/// `sandbox`: reasons hold no `-`.
fn from_sandbox(name: &str, sandbox: &str) -> bool {
    let Some((_, _, rest)) = snapshot_parts(name) else {
        return false;
    };
    rest.strip_prefix(FROM)
        .and_then(|r| r.strip_prefix(sandbox))
        .and_then(|r| r.strip_prefix('-'))
        .is_some_and(|reason| !reason.contains('-'))
}

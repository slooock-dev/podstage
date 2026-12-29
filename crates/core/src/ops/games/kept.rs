//! What a game keeps outside the config: the folders under `games/` and
//! `saves/`, the own copies, the backups; the probes the list leaves out.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io;
use std::path::Path;

use podstage_proto::api::{
    GameStatus, LeftoverGame, LockHolder, ProtonChange, SaveScope, VaultState, VaultStatus,
};
use podstage_proto::session_files::paths::SHARED_VAULT;
use podstage_proto::{Code, GameId, Sid};

use crate::config::{Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::games::model::{Game, Roots};
use crate::games::places::{KeptLibraries, Reach};
use crate::ops::saves as save_ops;
use crate::prefix::PREFIX;
use crate::prefix::{self, backups, lock, pin};
use crate::run::Ctx;
use crate::saves::vault::Vault;
use crate::saves::{pairs, plan};

/// Every id with a folder under `games/` (`prefix::stored_ids`)
/// or a vault under `saves/`, listed or not. A name that is no game id is
/// no game's.
pub(super) fn ids(ctx: &Ctx) -> Result<BTreeSet<GameId>> {
    let mut out: BTreeSet<GameId> = prefix::stored_ids(ctx)?.into_iter().collect();
    let saves = ctx.paths.saves_dir();
    for owner in dirs(&saves)? {
        out.extend(
            dirs(&saves.join(&owner))?
                .iter()
                .filter_map(|n| GameId::parse(n).ok()),
        );
    }
    Ok(out)
}

/// The ids of [`ids`] no game of `cfg` has, with what each keeps.
pub(super) fn leftover(ctx: &Ctx, cfg: &Config) -> Result<Vec<LeftoverGame>> {
    let games = ctx.paths.games_dir();
    let saves = ctx.paths.saves_dir();
    let owners = dirs(&saves)?;
    let own_dir = ctx.paths.own_dir();
    let copiers = dirs(&own_dir)?;
    let mut out = Vec::new();
    for id in ids(ctx)? {
        if cfg.games.iter().any(|g| g.id == id) {
            continue;
        }
        let name = OsStr::new(id.as_str());
        let prefix_bytes = Folder::open_beneath(&games, &[name], false)
            .ok()
            .filter(|f| matches!(f.lstat(OsStr::new(PREFIX)), Ok(Some(_))))
            .map(|f| prefix::entry_size(&f, OsStr::new(PREFIX)));
        let (mut vaults, mut snapshots) = (0u32, 0u32);
        for owner in &owners {
            let dir = saves.join(owner).join(id.as_str());
            match Vault::open(&dir) {
                Ok(v) => {
                    vaults += 1;
                    snapshots += count(v.snapshot_names().len());
                }
                Err(e) if e.code == Code::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        let mut own_files = 0u32;
        for sid in &copiers {
            own_files += count(entries(&own_dir.join(sid).join(id.as_str()))?);
        }
        out.push(LeftoverGame {
            prefix_bytes,
            snapshots,
            vaults,
            own_files,
            backups: count(backups::list(ctx, &id)?.len()),
            id,
        });
    }
    Ok(out)
}

/// The probes of `ops::games::status` for game `id` of `cfg`, the host
/// libraries read through `libs` (one scan for every sandbox's vault).
pub(super) fn status(
    ctx: &Ctx,
    cfg: &Config,
    id: &GameId,
    libs: &KeptLibraries,
) -> Result<GameStatus> {
    let roots = Roots::resolve(&ctx.paths);
    let raw = cfg
        .games
        .iter()
        .find(|g| &g.id == id)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no game {id}")))?;
    let game = Game::parse(raw, &roots)?;
    let lock = game.prefix().host_folder().and_then(|host| {
        if !lock::probe(ctx, host.path()).held() {
            return None;
        }
        Some(match lock::holder(ctx, host.path()) {
            Some((sid, file)) => LockHolder {
                sandbox: Some(sid),
                since: Some(file.since),
            },
            None => LockHolder {
                sandbox: None,
                since: None,
            },
        })
    });
    let proton_change = pin::change(ctx, &game)?.map(|m| ProtonChange {
        from: m.from,
        to: m.to,
        sandbox: Sid::parse(&m.sandbox).ok(),
        older: m.older,
        at: prefix::epoch_of(&m.at).unwrap_or(0),
    });
    let saves = ctx.paths.saves_dir();
    let mut saves_status = Vec::new();
    // A pair a session of `sandbox` cannot sync: the vault is no "synced"
    // there, whatever it last agreed. What the session mounts is
    // read only for a session side outside the sandbox HOME.
    let problem = |sandbox: Option<&SandboxConfig>| {
        let make = || save_ops::reach_of(ctx, cfg, sandbox.map(|s| &s.name), &game, libs);
        let reach = Reach::new(&make);
        !pairs::pair_problems(&ctx.paths, &roots, &reach, sandbox, &game).is_empty()
    };
    if !game.saves.is_empty() {
        if plan::scope(&game) == SaveScope::Shared {
            // One vault, judged through the sandbox the saves status
            // reads it through: the first that shows it, else the first.
            let through = cfg
                .sandboxes
                .iter()
                .find(|s| !s.hidden_games.contains(id))
                .or_else(|| cfg.sandboxes.first());
            let dir = saves.join(SHARED_VAULT).join(id.as_str());
            saves_status.push(VaultState {
                sandbox: None,
                status: vault_status(&dir, problem(through))?,
            });
        } else {
            for sc in cfg
                .sandboxes
                .iter()
                .filter(|s| !s.hidden_games.contains(id))
            {
                let dir = saves.join(sc.name.as_str()).join(id.as_str());
                saves_status.push(VaultState {
                    sandbox: Some(sc.name.clone()),
                    status: vault_status(&dir, problem(Some(sc)))?,
                });
            }
        }
    }
    Ok(GameStatus {
        game: id.clone(),
        lock,
        proton_change,
        backups: count(backups::list(ctx, id)?.len()),
        saves_status,
    })
}

/// A vault's status: `conflict` with a pair in conflict, else `problem`
/// with a pair that cannot sync (`problem`), `synced` once a pair has a
/// manifest, `new` before the first sync and without a vault.
fn vault_status(dir: &Path, problem: bool) -> Result<VaultStatus> {
    let vault = match Vault::open(dir) {
        Ok(v) => v,
        Err(e) if e.code == Code::NotFound && problem => return Ok(VaultStatus::Problem),
        Err(e) if e.code == Code::NotFound => return Ok(VaultStatus::New),
        Err(e) => return Err(e),
    };
    let state = vault.state()?;
    let pairs = state.pairs.values();
    if pairs
        .clone()
        .any(|p| p.conflict.is_some() || p.status.as_deref() == Some("conflict"))
    {
        return Ok(VaultStatus::Conflict);
    }
    Ok(if problem {
        VaultStatus::Problem
    } else if pairs.clone().any(|p| p.manifest.is_some()) {
        VaultStatus::Synced
    } else {
        VaultStatus::New
    })
}

/// The names of the folders in `dir`, links not followed; none for a
/// missing `dir`.
fn dirs(dir: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in read(dir)? {
        let entry = entry.map_err(|e| Error::io("list", dir, &e))?;
        let is_dir = entry
            .file_type()
            .map_err(|e| Error::io("stat", &entry.path(), &e))?
            .is_dir();
        if is_dir && let Some(name) = entry.file_name().to_str() {
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

/// The number of entries in `dir`; 0 for a missing `dir`.
fn entries(dir: &Path) -> Result<usize> {
    let mut n = 0;
    for entry in read(dir)? {
        entry.map_err(|e| Error::io("list", dir, &e))?;
        n += 1;
    }
    Ok(n)
}

fn read(dir: &Path) -> Result<Vec<io::Result<std::fs::DirEntry>>> {
    match std::fs::read_dir(dir) {
        Ok(rd) => Ok(rd.collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(Error::io("list", dir, &e)),
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

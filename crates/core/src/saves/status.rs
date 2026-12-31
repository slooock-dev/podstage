//! The save sync of a game as the service shows it (F-SAV-04): the vault's
//! agreed state read on the host, each pair's folders and verdict, the
//! problems that leave the game out of a start, and who holds its save
//! lock. Reads only: nothing here writes a vault.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use podstage_proto::api::{
    SaveConflict, SaveLock, SavePairStatus, SaveRun, SaveScope, SaveStatus, Side, Snapshot,
    VaultStatus,
};
use podstage_proto::session_files::paths::VAULT_PAIRS;
use podstage_proto::session_files::{Loose, PairState, VaultStateFile, limits};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{Config, SavePair, trim_space};
use crate::games::model::{Game, Roots};
use crate::games::places::Reach;
use crate::paths::Paths;
use crate::prefix::lock;
use crate::run::Ctx;

use super::plan::{self, Missing};
use super::vault::{Vault, empty_state, snapshot_seconds};

/// The vault of `game` seen from `sid`: None for a sandbox vault without a
/// sandbox.
pub fn vault_of(paths: &Paths, sid: Option<&Sid>, game: &Game) -> Option<PathBuf> {
    match (plan::scope(game), sid) {
        (SaveScope::Sandbox | SaveScope::Other(_), None) => None,
        (SaveScope::Shared, _) => Some(
            paths
                .saves_dir()
                .join(podstage_proto::session_files::paths::SHARED_VAULT)
                .join(game.id.as_str()),
        ),
        (SaveScope::Sandbox | SaveScope::Other(_), Some(sid)) => {
            Some(plan::vault_dir(paths, sid, game))
        }
    }
}

/// Who holds the save lock of `game`, None while it is free: the sandbox
/// whose share folder holds the runner's record, None in it when no record
/// reads (the record is a hint; only the probe says the lock is held).
pub fn save_lock(ctx: &Ctx, game: &GameId) -> Option<SaveLock> {
    let file = plan::save_lock_name(game);
    if !lock::probe_file(ctx, &file).held() {
        return None;
    }
    Some(SaveLock {
        sandbox: lock::holder_file(ctx, &file).map(|(sid, _)| sid),
    })
}

/// The state entries of the pairs `pairs.json` lists: entries at or past
/// its count belong to removed pairs and stay in `state.json` (adding the
/// pair again finds them), but must not hold the vault at "conflict" with
/// no pair to resolve. An unreadable `pairs.json`: every entry.
fn current<'a>(vault: Option<&Vault>, state: &'a VaultStateFile) -> Vec<(u32, &'a PairState)> {
    let count = vault.and_then(pair_count);
    state
        .pairs
        .iter()
        .filter_map(|(k, v)| k.parse::<u32>().ok().map(|i| (i, v)))
        .filter(|(i, _)| count.is_none_or(|c| (*i as usize) < c))
        .collect()
}

/// The number of pairs in `pairs.json` (read with no link followed: the
/// session can write the vault); None when it does not read.
fn pair_count(vault: &Vault) -> Option<usize> {
    let bytes = vault
        .folder()
        .read_regular(OsStr::new(VAULT_PAIRS), limits::VAULT_PAIRS_FILE_BYTES)
        .ok()??;
    serde_json::from_slice::<Vec<serde_json::Value>>(&bytes)
        .ok()
        .map(|v| v.len())
}

fn overall(entries: &[(u32, &PairState)]) -> VaultStatus {
    if entries
        .iter()
        .any(|(_, e)| e.status.as_deref() == Some("conflict"))
    {
        VaultStatus::Conflict
    } else if entries.iter().any(|(_, e)| e.manifest.is_some()) {
        VaultStatus::Synced
    } else {
        VaultStatus::New
    }
}

fn word(status: Option<&str>) -> Option<VaultStatus> {
    match status {
        Some("synced") => Some(VaultStatus::Synced),
        Some("conflict") => Some(VaultStatus::Conflict),
        Some("new") => Some(VaultStatus::New),
        _ => None,
    }
}

fn side(text: &str) -> Option<Side> {
    match text {
        "host" => Some(Side::Host),
        "sandbox" => Some(Side::Sandbox),
        _ => None,
    }
}

fn secs(t: f64) -> Option<u64> {
    (t.is_finite() && t >= 0.0).then_some(t as u64)
}

/// A snapshot named `<UTC stamp>-<side>-<reason>`; `when` and `side` None
/// and `reason` empty for a name of another form.
fn snapshot(name: String, held: &BTreeSet<String>) -> Snapshot {
    let parts: Vec<&str> = name.splitn(3, '-').collect();
    let when = snapshot_seconds(&name).and_then(|s| u64::try_from(s).ok());
    let side = match (when, parts.as_slice()) {
        (Some(_), [_, s, _]) => side(s),
        _ => None,
    };
    let reason = match (side, parts.as_slice()) {
        (Some(_), [_, _, r]) => (*r).to_owned(),
        _ => String::new(),
    };
    Snapshot {
        held: held.contains(&name),
        name,
        when,
        side,
        reason,
    }
}

/// The save sync of `game` read through sandbox `sid` (for a shared game
/// any sandbox showing it, None when none does): the vault's state, its
/// conflicts and snapshots (newest first), the problems of its pairs in
/// that sandbox, per pair the folders as configured with the default
/// session path, the verdict on a host folder that is no folder and the
/// pair's status (`new` while the recorded identity is another), and the
/// holder of the save lock. A vault state that does not read is a problem
/// line and `problem`, never an empty state read as "new". A pair with a
/// problem is `problem`, and so is the whole unless it is `conflict`: the
/// vault's last word would say "synced" for a pair that syncs nothing.
/// `reach` is what a session of `sid` has of the game; it is made only
/// for a session side outside the sandbox HOME.
pub fn of(
    ctx: &Ctx,
    cfg: &Config,
    game: &Game,
    sid: Option<&Sid>,
    reach: &Reach<'_>,
) -> SaveStatus {
    let roots = Roots::resolve(&ctx.paths);
    let sandbox = sid.and_then(|s| cfg.sandboxes.iter().find(|c| &c.name == s));
    let dir = vault_of(&ctx.paths, sid, game);
    let mut view = vault_view(dir.as_deref());
    let broken = plan::pair_problems(&ctx.paths, &roots, reach, sandbox, game);
    let mut pairs = pairs(ctx, &roots, cfg, game, dir.as_deref(), &view.state);
    for (i, _) in &broken {
        if let Some(pair) = pairs.get_mut(*i) {
            pair.status = VaultStatus::Problem;
        }
    }
    if !broken.is_empty() && view.status != VaultStatus::Conflict {
        view.status = VaultStatus::Problem;
    }
    view.problems
        .extend(broken.into_iter().map(|(_, line)| line));
    SaveStatus {
        pairs,
        status: view.status,
        last_sync: view.last_sync,
        pending_resolution: view.pending_resolution,
        running: view.running,
        conflicts: view.conflicts,
        snapshots: view.snapshots,
        problems: view.problems,
        scope: plan::scope(game),
        sandbox: sid.cloned(),
        save_sync: game.save_sync,
        save_lock: save_lock(ctx, &game.id),
    }
}

/// What a status reads from the vault folder alone.
#[derive(Debug, Clone, PartialEq)]
pub struct VaultView {
    pub status: VaultStatus,
    pub last_sync: Option<u64>,
    pub pending_resolution: Option<Side>,
    pub running: Option<SaveRun>,
    pub conflicts: Vec<SaveConflict>,
    /// Newest first.
    pub snapshots: Vec<Snapshot>,
    pub problems: Vec<String>,
    /// The state as read; empty when missing or unreadable.
    pub state: VaultStateFile,
}

/// The vault part of [`of`] for the vault folder `dir` (None: no vault):
/// the overall word over the entries of the pairs `pairs.json` lists, the
/// open conflicts, the snapshots with the ones a conflict holds, the
/// pending resolution and the running marker. A folder or state that does
/// not read is a problem line, and the word is `problem`.
pub fn vault_view(dir: Option<&Path>) -> VaultView {
    let mut problems = Vec::new();
    let vault = match dir.map(Vault::open) {
        Some(Ok(v)) => Some(v),
        Some(Err(e)) if e.code != Code::NotFound => {
            problems.push(e.detail);
            None
        }
        _ => None,
    };
    let state = match vault.as_ref().map(Vault::state) {
        Some(Ok(s)) => s,
        Some(Err(e)) => {
            problems.push(format!("{}; the vault is left as it is", e.detail));
            empty_state()
        }
        None => empty_state(),
    };
    let entries = current(vault.as_ref(), &state);
    let conflicts: Vec<SaveConflict> = entries
        .iter()
        .filter_map(|(i, e)| e.conflict.as_ref().map(|c| (i, c)))
        .map(|(i, c)| SaveConflict {
            pair: *i,
            host_snapshot: c.host_snapshot.clone().flatten(),
            sandbox_snapshot: c.sandbox_snapshot.clone().flatten(),
            host_mtime: c.host_mtime.flatten().and_then(secs),
            sandbox_mtime: c.sandbox_mtime.flatten().and_then(secs),
        })
        .collect();
    let held: BTreeSet<String> = conflicts
        .iter()
        .flat_map(|c| [c.host_snapshot.clone(), c.sandbox_snapshot.clone()])
        .flatten()
        .collect();
    let mut names = vault
        .as_ref()
        .map(Vault::snapshot_names)
        .unwrap_or_default();
    names.sort();
    names.reverse();
    VaultView {
        status: if problems.is_empty() {
            overall(&entries)
        } else {
            VaultStatus::Problem
        },
        last_sync: state.last_sync.and_then(secs),
        pending_resolution: state.pending_resolution.as_deref().and_then(side),
        running: state.running.as_ref().and_then(|m| {
            Some(SaveRun {
                game: GameId::parse(&m.game).ok()?,
                since: secs(m.since)?,
            })
        }),
        conflicts,
        snapshots: names.into_iter().map(|n| snapshot(n, &held)).collect(),
        problems,
        state,
    }
}

/// The pairs as the config spells them; the game's own, resolved, when
/// the config holds no such entry.
fn written(cfg: &Config, game: &Game) -> Vec<SavePair> {
    cfg.games
        .iter()
        .find(|g| g.id == game.id)
        .map(|g| g.saves.clone())
        .filter(|s| s.len() == game.saves.len())
        .unwrap_or_else(|| game.saves.clone())
}

fn pairs(
    ctx: &Ctx,
    roots: &Roots,
    cfg: &Config,
    game: &Game,
    vault: Option<&Path>,
    state: &VaultStateFile,
) -> Vec<SavePairStatus> {
    let shown = written(cfg, game);
    game.saves
        .iter()
        .zip(shown)
        .enumerate()
        .map(|(i, (pair, as_written))| {
            let host = plan::host_path(&pair.host);
            let identity = plan::sandbox_path(&ctx.paths, roots, game, &pair.host, &pair.sandbox)
                .ok()
                .map(|s| [host.to_string_lossy().into_owned(), s]);
            let missing = (!trim_space(&pair.host).is_empty()
                && host.is_absolute()
                && !host.is_dir())
            .then(|| {
                let synced = match (&identity, vault) {
                    (Some(id), Some(v)) => plan::pair_synced(v, i, id),
                    (None, Some(_)) => true,
                    (_, None) => false,
                };
                plan::missing_host(&host, synced)
            });
            let entry = state.pairs.get(&i.to_string());
            let current = entry.and_then(|e| e.identity.as_ref()).is_none_or(|rec| {
                identity
                    .as_ref()
                    .is_some_and(|id| *rec == Loose::Typed(id.clone()))
            });
            let status = entry
                .filter(|_| current)
                .and_then(|e| word(e.status.as_deref()))
                .unwrap_or(VaultStatus::New);
            SavePairStatus {
                host: as_written.host.clone(),
                sandbox: as_written.sandbox.clone(),
                default: if trim_space(&pair.host).is_empty() {
                    String::new()
                } else {
                    plan::default_sandbox_path(&ctx.paths, roots, game, &pair.host)
                },
                missing: missing.as_ref().map(Missing::word).unwrap_or("").to_owned(),
                reason: missing
                    .as_ref()
                    .map(|m| m.reason().to_owned())
                    .unwrap_or_default(),
                status,
            }
        })
        .collect()
}

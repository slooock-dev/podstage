//! What a sandbox's session start binds and writes for save sync
//! (F-SAV-01 to F-SAV-03, R-SAV-21 to R-SAV-23, R-SAV-26): each pair's
//! host folder at its staging path, the vault folders with their lock and
//! `pairs.json`, the save lock of each game that syncs.
//!
//! Paths are the ones 0.10 computed, by text: a pair's identity is
//! `[host_real, session path]` (R-SAV-08), and another spelling of either
//! side makes every pair a new one, a conflict wherever both sides hold
//! saves. The side roots go into `pairs.json` with every placeholder
//! resolved and `..` folded; the engine opens each root following links in
//! it as given.
//!
//! A missing host folder is made only while its pair never synced
//! (R-SAV-21): an empty folder in place of an unmounted drive reads as
//! "host changed" and is mirrored over the sandbox's saves, silently.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use podstage_proto::api::SaveScope;
use podstage_proto::session_files::paths::{SHARED_VAULT, VAULT_LOCK, VAULT_PAIRS};
use podstage_proto::session_files::{VaultPair, limits};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{Config, PrefixMode};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Place, Stop, Walked};
use crate::games::model::{Game, Roots};
use crate::games::places::{self, Reach, SessionReach};
use crate::paths::Paths;
use crate::prefix::{desktop, lock, outside_pair};
use crate::pyjson;
use crate::run::Ctx;

use super::text::py_repr;

pub use super::pairs::{
    Missing, default_sandbox_path, host_path, missing_host, pair_problems, pair_synced, problems,
    sandbox_path,
};

/// Where pair `<i>` of game `<id>` is bound in the session:
/// `<STAGING_ROOT>/<id>/<i>`, never at the host folder's own path, so only
/// the engine writes into it.
pub const STAGING_ROOT: &str = "/run/podstage-saves";

/// The game has pairs and syncs them. With `save_sync` off the pairs and
/// the vault stay, but nothing is bound, planned or synced.
pub fn syncs(game: &Game) -> bool {
    !game.saves.is_empty() && game.save_sync
}

/// Mode `shared` with every pair's session side below the shared prefix
/// root: one vault for every sandbox; else one per sandbox (F-SAV-02). A
/// session side outside the prefix ([`outside_pair`]) is a folder
/// of each sandbox: one agreed state would stand for folders that differ,
/// a sandbox with an older copy would push it over the host as "sandbox
/// changed", and a delete with data would remove unsynced saves no
/// sandbox vault names.
pub fn scope(game: &Game) -> SaveScope {
    if game.prefix().mode() == PrefixMode::Shared && outside_pair(game).is_none() {
        SaveScope::Shared
    } else {
        SaveScope::Sandbox
    }
}

/// The folder a vault of `game` lies in, the root the session binds:
/// `saves/<sandbox>` for a sandbox vault, `saves/_shared/<id>` for a
/// shared one.
pub fn vault_root(paths: &Paths, sid: &Sid, game: &Game) -> PathBuf {
    match scope(game) {
        SaveScope::Shared => paths.saves_dir().join(SHARED_VAULT).join(game.id.as_str()),
        SaveScope::Sandbox | SaveScope::Other(_) => paths.saves_dir().join(sid.as_str()),
    }
}

/// The vault of `game` seen from sandbox `sid`, keyed by the game id
/// (R-SAV-26): `saves/_shared/<id>` in mode shared, else
/// `saves/<sandbox>/<id>`. Another key starts an empty vault beside the
/// state and snapshots, and the next sync compares against nothing.
pub fn vault_dir(paths: &Paths, sid: &Sid, game: &Game) -> PathBuf {
    match scope(game) {
        SaveScope::Shared => vault_root(paths, sid, game),
        SaveScope::Sandbox | SaveScope::Other(_) => {
            vault_root(paths, sid, game).join(game.id.as_str())
        }
    }
}

/// The vault roots a session of `sid` binds for `games` (those that sync):
/// the sandbox's vault root while one of them keeps a sandbox vault, then
/// each shared vault.
pub fn session_roots(paths: &Paths, sid: &Sid, games: &[&Game]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if games.iter().any(|g| scope(g) == SaveScope::Sandbox) {
        out.push(paths.saves_dir().join(sid.as_str()));
    }
    out.extend(
        games
            .iter()
            .filter(|g| scope(g) == SaveScope::Shared)
            .map(|g| vault_dir(paths, sid, g)),
    );
    out
}

/// The name of a game's save lock in the locks folder:
/// `save-<id>.lock`, held by the runner from pre to post.
pub fn save_lock_name(game: &GameId) -> String {
    format!("save-{game}.lock")
}

/// Where pair `index` of `game` is bound in the session.
pub fn staging(game: &GameId, index: usize) -> String {
    format!("{STAGING_ROOT}/{game}/{index}")
}

/// A host save folder bound at its staging path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingBind {
    pub host: PathBuf,
    pub dest: PathBuf,
}

/// The save part of a sandbox session start ([`for_session`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavePlan {
    /// Each pair that syncs in this session: its host folder at its
    /// staging path.
    pub binds: Vec<StagingBind>,
    /// Games whose vault is the sandbox's own, `saves/<sandbox>/<id>`.
    pub sandbox_vaults: Vec<GameId>,
    /// Games whose vault is shared, `saves/_shared/<id>`.
    pub shared_vaults: Vec<GameId>,
    /// The vault of each game that syncs, for its manifest record.
    pub vaults: BTreeMap<GameId, PathBuf>,
    /// The bound vault folders the watcher and the final reconcile walk:
    /// the sandbox's vault root while one of its vaults syncs, then each
    /// shared vault. `PS_SAVES_VAULT` joins them with `:` ([`SavePlan::env`]).
    pub roots: Vec<PathBuf>,
    /// The save lock file of each game that syncs, made before the start.
    pub save_locks: Vec<PathBuf>,
    /// One line per game or pair that does not sync in this session, and
    /// per vault whose `pairs.json` was left as it was.
    pub pending: Vec<String>,
}

impl SavePlan {
    /// `PS_SAVES_VAULT`: [`SavePlan::roots`] joined with `:`, empty when no
    /// kept game syncs. No root holds `:` (sandbox names and game ids
    /// cannot).
    pub fn env(&self) -> String {
        self.roots
            .iter()
            .map(|p| p.to_string_lossy())
            .collect::<Vec<_>>()
            .join(":")
    }
}

/// The save plan of sandbox `sid` for its `kept` games: per game that
/// syncs, its vault folder, the vault's `lock` and the game's save lock
/// made when missing, `pairs.json` written when its bytes change, and a
/// staging bind per pair whose host folder is there or may be made. A
/// lock in place that is no regular file refuses the start.
///
/// Before any write to a vault: a game a desktop process uses (its
/// `host_lock` or its prefix, R-SAV-17, R-SAV-23) contributes nothing,
/// so nothing in the session reaches its host folders; a vault whose
/// prefix lock is held (the game runs in another session) keeps its
/// `pairs.json`. A pair [`problems`] refuses is not bound; the start
/// leaves such a game out before it asks for the plan. `reach` is what a
/// session of `sid` has of a game (`podman::argv::reach`), asked only for
/// a session side outside the sandbox HOME.
pub fn for_session(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    kept: &[&Game],
    reach: &dyn Fn(&Game) -> SessionReach,
) -> Result<SavePlan> {
    let roots = Roots::resolve(&ctx.paths);
    let sandbox = cfg.sandboxes.iter().find(|s| &s.name == sid);
    let syncing: Vec<&Game> = kept.iter().copied().filter(|g| syncs(g)).collect();
    let hits = desktop::hits(ctx, &syncing);
    let writes = OnceCell::new();
    let mut plan = SavePlan::default();
    for game in syncing {
        let id = py_repr(game.id.as_str());
        if let Some(hit) = hits.iter().find(|h| h.game == game.id) {
            plan.pending.push(format!(
                "game {id} runs on the desktop (pid {}): save folders not synced in \
                 this session, the sandbox keeps its saves",
                hit.pid
            ));
            continue;
        }
        let make = || reach(game);
        let broken = problems(&ctx.paths, &roots, &Reach::new(&make), sandbox, game);
        if let Some(first) = broken.first() {
            plan.pending
                .push(format!("{first}; not synced, the sandbox keeps its saves"));
            continue;
        }
        let dir = vault_dir(&ctx.paths, sid, game);
        let (pairs, binds) = pairs_of(ctx, cfg, &roots, &dir, game, &writes, &mut plan.pending)?;
        let vault = open_vault(ctx, sid, game)?;
        make_lock(&vault, &dir.join(VAULT_LOCK), OsStr::new(VAULT_LOCK))?;
        let held = game
            .prefix()
            .host_folder()
            .map(|h| lock::probe(ctx, h.path()))
            .filter(lock::Probe::held);
        match held {
            Some(_) => plan.pending.push(format!(
                "game {id}: its prefix is in use; {} left as it is",
                dir.join(VAULT_PAIRS).display()
            )),
            None => write_pairs(&vault, &dir, &pairs)?,
        }
        plan.save_locks.push(save_lock(ctx, &game.id)?);
        match scope(game) {
            SaveScope::Shared => {
                plan.shared_vaults.push(game.id.clone());
                plan.roots.push(dir.clone());
            }
            SaveScope::Sandbox | SaveScope::Other(_) => plan.sandbox_vaults.push(game.id.clone()),
        }
        plan.vaults.insert(game.id.clone(), dir);
        plan.binds.extend(binds);
    }
    if !plan.sandbox_vaults.is_empty() {
        plan.roots
            .insert(0, ctx.paths.saves_dir().join(sid.as_str()));
    }
    Ok(plan)
}

/// The `pairs.json` entries of `game` and the binds of the pairs whose host
/// folder is there or was made now; one pending line per pair left out.
fn pairs_of(
    ctx: &Ctx,
    cfg: &Config,
    roots: &Roots,
    vault: &Path,
    game: &Game,
    writes: &OnceCell<Option<places::Writable>>,
    pending: &mut Vec<String>,
) -> Result<(Vec<VaultPair>, Vec<StagingBind>)> {
    // By the prefix, not the vault: a shared prefix is locked also when a
    // side leaves it and the vault is per sandbox.
    let lock = match (game.prefix().mode(), game.prefix().host_folder()) {
        (PrefixMode::Shared, Some(h)) => Some(lock::path(ctx, h.path())),
        _ => None,
    };
    let mut pairs = Vec::new();
    let mut binds = Vec::new();
    for (i, pair) in game.saves.iter().enumerate() {
        let host = host_path(&pair.host);
        let sandbox = sandbox_path(&ctx.paths, roots, game, &pair.host, &pair.sandbox)?;
        let host_real = host.to_string_lossy().into_owned();
        let stage = staging(&game.id, i);
        pairs.push(VaultPair {
            host: stage.clone(),
            sandbox: sandbox.clone(),
            host_real: Some(host_real.clone()),
            lock: lock.as_ref().map(|l| l.to_string_lossy().into_owned()),
        });
        let writes = || {
            writes
                .get_or_init(|| places::writable_here(ctx, cfg).ok())
                .as_ref()
        };
        let why = if host.is_dir() {
            reach_host(&host, writes(), false).err()
        } else {
            match missing_host(&host, pair_synced(vault, i, &[host_real, sandbox])) {
                Missing::Create => reach_host(&host, writes(), true).err(),
                other => Some(other.reason().to_owned()),
            }
        };
        if let Some(why) = why {
            pending.push(format!(
                "game {}: save folder {} {why}; not synced, the sandbox keeps its saves",
                py_repr(game.id.as_str()),
                host.display()
            ));
            continue;
        }
        binds.push(StagingBind {
            host,
            dest: PathBuf::from(stage),
        });
    }
    Ok((pairs, binds))
}

/// Reaches `host`, the host folder of a save pair the start binds, and
/// with `make` makes it when missing; the reason it cannot as the pending
/// line words it. Links on its way are followed (a games folder the user
/// keeps on another disk) except below a folder a session writes
/// (`writes`, [`places::writable_here`]; None when it cannot be read): a
/// session may have planted one there, and the folder would be bound or
/// made where it points, silently; the save engine writes there. A path
/// below an unjudged root (a host library under `library_rw` that cannot
/// be read) is refused before anything below the root is touched, as
/// written and as walked. A missing rest is made from `/` with no link
/// followed, so a link put there after the walk is an error too.
fn reach_host(
    host: &Path,
    writes: Option<&places::Writable>,
    make: bool,
) -> std::result::Result<(), String> {
    let verb = if make { "created" } else { "bound" };
    let cannot = |why: &str| format!("cannot be {verb} ({why})");
    let below = "a link below a folder a session writes";
    let writes = writes.ok_or_else(|| cannot(places::WRITES_UNREAD))?;
    let judge = |p: &Path, _: Place| writes.unjudged_at(p).map(places::Unjudged::reason);
    let real = match fsx::walk(host, &judge, &writes.folders) {
        Ok(Walked::Found(found)) => {
            return match found.kind {
                Kind::Dir => Ok(()),
                Kind::Link => Err(cannot(below)),
                _ => Err(cannot("ENOTDIR")),
            };
        }
        Ok(Walked::Missing(_)) if !make => return Err(cannot("ENOENT")),
        Ok(Walked::Missing(real)) => real,
        Ok(Walked::Refused(Stop::Link)) => return Err(cannot(below)),
        Ok(Walked::Refused(Stop::Judged(why))) => return Err(cannot(&why)),
        Ok(Walked::Refused(Stop::Bound)) => {
            return Err(cannot("more links than a walk follows"));
        }
        Err(e) => return Err(cannot(&fsx::errno_name(&e))),
    };
    let rel = real.strip_prefix("/").map_err(|_| cannot("EINVAL"))?;
    fsx::beneath::open_dir(Path::new("/"), rel, true)
        .map(drop)
        .map_err(|e| cannot(&fsx::errno_name(&e)))
}

/// The vault folder of `game` for `sid`, made when missing: the saves
/// folder opened following links (the path this program computes), every
/// folder below it opened with no link followed.
fn open_vault(ctx: &Ctx, sid: &Sid, game: &Game) -> Result<Folder> {
    let saves = ctx.paths.saves_dir();
    let dir = vault_dir(&ctx.paths, sid, game);
    let parts: [&OsStr; 2] = match scope(game) {
        SaveScope::Shared => [OsStr::new(SHARED_VAULT), OsStr::new(game.id.as_str())],
        SaveScope::Sandbox | SaveScope::Other(_) => {
            [OsStr::new(sid.as_str()), OsStr::new(game.id.as_str())]
        }
    };
    Folder::own(&saves)
        .and_then(|f| f.open_below(&parts, true))
        .map_err(|e| Error::io("create", &dir, &e))
}

/// Makes lock file `name` in `folder` (at `path`) when missing, with no
/// link followed; one that is no regular file (a folder, a link, a fifo:
/// each fails the open differently) refuses the start.
pub(crate) fn make_lock(folder: &Folder, path: &Path, name: &OsStr) -> Result<()> {
    let e = match folder.open_lock(name, true) {
        Ok(Some(_)) => return Ok(()),
        Ok(None) => {
            return Err(Error::new(
                Code::Internal,
                format!("{} was not made", path.display()),
            ));
        }
        Err(e) => e,
    };
    let other = e.kind() == io::ErrorKind::InvalidData
        || matches!(folder.lstat(name), Ok(Some(meta)) if meta.kind != Kind::Regular);
    if other {
        return Err(Error::new(
            Code::Invalid,
            format!("{} is not a regular file; nothing starts", path.display()),
        ));
    }
    Err(Error::io("create", path, &e))
}

/// The save lock of `game`, made when missing.
fn save_lock(ctx: &Ctx, game: &GameId) -> Result<PathBuf> {
    let dir = ctx.paths.locks_dir();
    let name = save_lock_name(game);
    let path = dir.join(&name);
    let folder = Folder::own(&dir).map_err(|e| Error::io("open", &dir, &e))?;
    make_lock(&folder, &path, OsStr::new(&name))?;
    Ok(path)
}

/// Writes `pairs` as `pairs.json` of the vault folder (at `dir`) when its
/// bytes differ: `json.dumps` indent 1 in the field order of 0.10, one LF.
fn write_pairs(vault: &Folder, dir: &Path, pairs: &[VaultPair]) -> Result<()> {
    let path = dir.join(VAULT_PAIRS);
    let mut bytes = pyjson::json_indent1_ordered(&pairs).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("cannot encode {}: {e}", path.display()),
        )
    })?;
    bytes.push(b'\n');
    let name = OsStr::new(VAULT_PAIRS);
    if let Ok(Some(old)) = vault.read_regular(name, limits::VAULT_PAIRS_FILE_BYTES)
        && old == bytes
    {
        return Ok(());
    }
    vault
        .write_atomic_sibling(name, 0o644, |f| f.write_all(&bytes))
        .map_err(|e| Error::io("write", &path, &e))
}

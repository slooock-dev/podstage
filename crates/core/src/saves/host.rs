//! What the service does to save vaults on the host (F-SAV-06, F-SAV-07,
//! R-SAV-17, R-SAV-19): the guards before any vault write, a pending
//! resolution recorded while the session is stopped, and the engine runs
//! it starts in a running session through `podman exec`.
//!
//! The host runs no engine step itself: the host folders are bound only
//! in the session, and a path read from `pairs.json` (which a game can
//! write) is never followed here.

use std::path::{Path, PathBuf};

use podstage_proto::api::{SaveScope, Side};
use podstage_proto::{Code, GameId, Sid};

use crate::error::{Error, Result};
use crate::games::model::Game;
use crate::locks;
use crate::prefix::{desktop, lock};
use crate::run::Ctx;
use crate::sandbox;

use super::engine;
use super::plan;
use super::reconcile::{self, SESSION_BIN, VaultResult};
use super::status::save_lock;
use super::vault::Vault;

/// Refuses a vault write for `game` (R-SAV-17): a desktop process uses it
/// ([`refuse_desktop`]), or a lock says it runs ([`refuse_locked`]).
pub fn refuse_busy(ctx: &Ctx, game: &Game) -> Result<()> {
    refuse_locked(ctx, game)?;
    refuse_desktop(ctx, game)
}

/// `Code::LockBusy` while the game's prefix lock is held, or its save lock
/// (a session syncs it now), naming the holding sandbox when its record
/// reads.
pub fn refuse_locked(ctx: &Ctx, game: &Game) -> Result<()> {
    if let Some(h) = game.prefix().host_folder()
        && lock::probe(ctx, h.path()).held()
    {
        let holder = lock::holder(ctx, h.path()).map(|(sid, _)| sid);
        return Err(busy(game, holder));
    }
    if let Some(held) = save_lock(ctx, &game.id) {
        return Err(busy(game, held.sandbox));
    }
    Ok(())
}

/// `Code::SaveRefused` while a desktop process uses the game: its
/// `host_lock` matches, or it runs on the game's prefix. Code in a session
/// cannot see a desktop game; a write then lands in a host save folder
/// under the running game, silently.
pub fn refuse_desktop(ctx: &Ctx, game: &Game) -> Result<()> {
    match desktop::hits(ctx, &[game]).first() {
        Some(hit) => Err(Error::new(
            Code::SaveRefused,
            format!(
                "{} runs on the desktop (pid {}); quit it first",
                game.name, hit.pid
            ),
        )),
        None => Ok(()),
    }
}

fn busy(game: &Game, holder: Option<Sid>) -> Error {
    let who = holder.map_or_else(|| "another session".to_owned(), |s| s.to_string());
    Error::new(Code::LockBusy, format!("{} runs in {who}", game.name))
}

/// Records `keep` as the pending resolution of `game`'s vault seen from
/// `sid` (R-SAV-19): the next reconcile in a session applies it once the
/// game is gone. Only while `sid`'s session is stopped (its session lock
/// held through the write, so no start begins meanwhile) and after
/// [`refuse_busy`]. A vault whose state does not read is left as it is.
pub fn request(ctx: &Ctx, sid: &Sid, game: &Game, keep: Side) -> Result<()> {
    let _lock = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    sandbox::require_stopped(ctx, sid)?;
    refuse_busy(ctx, game)?;
    engine::request(
        ctx,
        &Vault::open(&plan::vault_dir(&ctx.paths, sid, game))?,
        keep,
    )
}

/// What the final reconcile at a stop did, per game that syncs and was
/// not skipped. A game in neither list had no vault and nothing to post.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtStop {
    /// The engine's log lines.
    pub lines: Vec<String>,
    /// The games whose vault the pass reported synced.
    pub synced: Vec<GameId>,
    /// The games whose saves did not reach the host, each with why: the
    /// pass reported its vault failed, did not report a vault that exists,
    /// or reported nothing that reads (then every game).
    pub failed: Vec<(GameId, String)>,
    /// The games whose shared vault was skipped as another sandbox's
    /// session holds the game: its marker and its post are that session's.
    pub held: Vec<(GameId, Sid)>,
}

/// What a final pass's `results` say of the vault at `dir`.
enum Verdict {
    Synced,
    Failed(String),
    /// No result and no vault there: nothing to post.
    NoVault,
}

/// A failed result for `dir` wins over a synced one; results that do not
/// read fail every vault.
fn verdict(results: Option<&[VaultResult]>, dir: &Path) -> Verdict {
    let Some(results) = results else {
        return Verdict::Failed("the final reconcile reported no result per vault".into());
    };
    let spelled = dir.to_string_lossy();
    let mine: Vec<&VaultResult> = results.iter().filter(|r| r.vault == spelled).collect();
    if let Some(failed) = mine.iter().find(|r| !r.synced) {
        let why = failed
            .why
            .clone()
            .unwrap_or_else(|| "its post failed".into());
        return Verdict::Failed(why);
    }
    if !mine.is_empty() {
        return Verdict::Synced;
    }
    if reconcile::vaults(&[dir.to_path_buf()])
        .iter()
        .any(|v| v == dir)
    {
        return Verdict::Failed("the final reconcile did not report its vault".into());
    }
    Verdict::NoVault
}

/// The final reconcile at the stop of `sid`'s session (R-SAV-16): through
/// `podman exec` in `container` (the id of this instance's own container,
/// never a bare name: one instance's name can be another's), over the
/// vault roots of `games` (the session's kept games) that sync, skipping
/// by path the vault of every game a desktop process uses (R-SAV-17) and
/// the shared vault of every game in `held` (another sandbox's live
/// session runs it: the pass would find its marker, signal nothing and
/// report a failure that is not this session's). Nothing runs when no
/// game syncs. Which games synced comes from the pass's results line
/// ([`reconcile::results`]), never from its exit status: a pass exits 0
/// past a failed vault.
pub fn at_stop(
    ctx: &Ctx,
    sid: &Sid,
    container: &str,
    games: &[&Game],
    held: &[(GameId, Sid)],
) -> Result<AtStop> {
    let syncing: Vec<&Game> = games.iter().copied().filter(|g| plan::syncs(g)).collect();
    let roots = plan::session_roots(&ctx.paths, sid, &syncing);
    if roots.is_empty() {
        return Ok(AtStop::default());
    }
    let held: Vec<(GameId, Sid)> = held
        .iter()
        .filter(|(id, _)| {
            syncing
                .iter()
                .any(|g| g.id == *id && plan::scope(g) == SaveScope::Shared)
        })
        .cloned()
        .collect();
    let mut skip: Vec<PathBuf> = desktop::hits(ctx, &syncing)
        .iter()
        .map(|h| h.game.clone())
        .chain(held.iter().map(|(id, _)| id.clone()))
        .filter_map(|id| syncing.iter().find(|g| g.id == id))
        .map(|g| plan::vault_dir(&ctx.paths, sid, g))
        .collect();
    skip.sort();
    skip.dedup();
    let out = reconcile::in_session(ctx, container, &roots, &skip, true)?;
    let (lines, results) = reconcile::results(out);
    let mut done = AtStop {
        lines,
        held,
        ..AtStop::default()
    };
    for game in syncing {
        let dir = plan::vault_dir(&ctx.paths, sid, game);
        if skip.contains(&dir) {
            continue;
        }
        match verdict(results.as_deref(), &dir) {
            Verdict::Synced => done.synced.push(game.id.clone()),
            Verdict::Failed(why) => done.failed.push((game.id.clone(), why)),
            Verdict::NoVault => {}
        }
    }
    Ok(done)
}

/// The sandbox a session of which holds `game`: the holder record of its
/// prefix lock while that is held, else of its save lock (a runner from
/// pre to post). None while both are free or no record names a holder.
/// The record is a hint: the newest one names the holder.
pub fn holder(ctx: &Ctx, game: &Game) -> Option<Sid> {
    if let Some(h) = game.prefix().host_folder()
        && lock::probe(ctx, h.path()).held()
    {
        return lock::holder(ctx, h.path()).map(|(sid, _)| sid);
    }
    save_lock(ctx, &game.id).and_then(|held| held.sandbox)
}

/// The games of `games` that sync whose vault seen from `sid` keeps a
/// running marker, each with why: the failed post's error, or that its
/// post did not run. A vault that cannot be opened or whose state does not
/// read counts, with that error. No vault: none. Read on the host after
/// the session ended, a marker means the game's post is owed.
pub fn unposted(ctx: &Ctx, sid: &Sid, games: &[&Game]) -> Vec<(GameId, String)> {
    let mut out = Vec::new();
    for game in games.iter().filter(|g| plan::syncs(g)) {
        let why = match Vault::open(&plan::vault_dir(&ctx.paths, sid, game)) {
            Err(e) if e.code == Code::NotFound => continue,
            Err(e) => e.detail,
            Ok(vault) => match vault.state() {
                Ok(state) => match state.running {
                    None => continue,
                    Some(m) => m.error.unwrap_or_else(|| "its post did not run".to_owned()),
                },
                Err(e) => e.detail,
            },
        };
        out.push((game.id.clone(), why));
    }
    out
}

/// The vault a save command acts on and the sandbox it acts through.
#[derive(Debug)]
pub struct Acting {
    pub sid: Sid,
    /// The vault folder ([`plan::vault_dir`]).
    pub dir: PathBuf,
    /// The vault; None while its folder does not exist.
    pub vault: Option<Vault>,
}

/// `Code::NotShown`: no sandbox shows `game`.
pub fn not_shown(game: &Game) -> Error {
    Error::new(
        Code::NotShown,
        format!("{} appears in no sandbox", game.name),
    )
}

/// The vault a save command on `game` acts on through sandbox `sid`, after
/// the refusals every save command has, in this order: no save folders
/// (`NoSaves`), sync off (`SaveSyncOff`), the prefix or save lock held
/// (`LockBusy`, [`refuse_locked`]), no sandbox to act through (`sid`
/// None: `NotShown`). `what` names the action in a refusal. A vault that
/// cannot be opened for another reason than "not there" is the error.
pub fn acting(ctx: &Ctx, game: &Game, sid: Option<&Sid>, what: &str) -> Result<Acting> {
    if game.saves.is_empty() {
        return Err(Error::new(
            Code::NoSaves,
            format!("{} has no save folders", game.name),
        ));
    }
    if !game.save_sync {
        return Err(Error::new(
            Code::SaveSyncOff,
            format!(
                "{}: save sync is off; turn it on to {what} its saves",
                game.name
            ),
        ));
    }
    refuse_locked(ctx, game)?;
    let sid = sid.ok_or_else(|| not_shown(game))?.clone();
    let dir = plan::vault_dir(&ctx.paths, &sid, game);
    let vault = match Vault::open(&dir) {
        Ok(v) => Some(v),
        Err(e) if e.code == Code::NotFound => None,
        Err(e) => return Err(e),
    };
    Ok(Acting { sid, dir, vault })
}

/// [`acting`] for a resolve, then no open conflict (`SaveRefused`). The
/// one check of a resolve: the save command (`ops::saves`) and a request
/// from inside a session (`session::requests`) both call it. A second copy
/// of the chain would let one caller resolve what the other refuses,
/// silently.
pub fn resolvable(ctx: &Ctx, game: &Game, sid: Option<&Sid>) -> Result<Acting> {
    let acting = acting(ctx, game, sid, "resolve")?;
    if !open_conflict(acting.vault.as_ref())? {
        return Err(Error::new(
            Code::SaveRefused,
            format!("{}: no open save conflict", game.name),
        ));
    }
    Ok(acting)
}

/// Whether a pair `pairs.json` lists has an open conflict; no vault has
/// none. A state that does not read refuses (`Code::StoreInvalid`), left
/// as it is.
pub fn open_conflict(vault: Option<&Vault>) -> Result<bool> {
    let Some(vault) = vault else {
        return Ok(false);
    };
    let state = vault.state()?;
    let count = vault.pairs().len();
    Ok(state.pairs.iter().any(|(k, e)| {
        k.parse::<usize>().is_ok_and(|i| i < count) && e.status.as_deref() == Some("conflict")
    }))
}

/// The step before a save command in the running session `container`: a
/// reconcile of the vault `dir` alone, which clears the marker of a game
/// that ended without its post, then the marker read again. Still there,
/// the command is refused (`Code::SaveRefused`): the game runs, or the sync
/// after it failed (the vault's log named). The reconcile's lines.
pub fn before_command(
    ctx: &Ctx,
    container: &str,
    game: &Game,
    dir: &Path,
    vault: Option<&Vault>,
) -> Result<Vec<String>> {
    let lines = reconcile::in_session(ctx, container, &[dir.to_path_buf()], &[], false)?;
    let marker = match vault {
        Some(v) => v.state()?.running,
        None => None,
    };
    let Some(m) = marker else {
        return Ok(lines);
    };
    // Without an error `failed_at` is an unfinished interim sync's, and the
    // reconcile left the marker because the game runs.
    let detail = match m.error {
        Some(error) => format!(
            "{}: the sync after the game ended failed ({error}); see {}",
            game.name,
            dir.join("log.txt").display()
        ),
        None => format!("{} runs in the session; quit it first", game.name),
    };
    Err(Error::new(Code::SaveRefused, detail))
}

/// Runs `saves <action> <vault> <arg>` of the session's binary in
/// `container`: `resolve` (arg `host` or `sandbox`) or `restore` (arg a
/// snapshot name).
pub fn engine(
    ctx: &Ctx,
    container: &str,
    action: &str,
    vault: &Path,
    arg: &str,
) -> Result<Vec<String>> {
    let args = vec![
        SESSION_BIN.to_owned(),
        "saves".to_owned(),
        action.to_owned(),
        vault.to_string_lossy().into_owned(),
        arg.to_owned(),
    ];
    reconcile::exec(ctx, container, args)
}

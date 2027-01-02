//! The reconcile of a running session's vaults (R-SAV-15, R-SAV-16,
//! R-SAV-19): per vault a pending resolution applied once the game is
//! gone, and the post of a game whose runner did not post. The watcher
//! ([`super::watch`]) runs it every 5 s; the service runs it through
//! `podman exec` for a save command and, `final`, at the session stop
//! ([`in_session`]).
//!
//! Runs inside the session only: the vault paths and the side roots are
//! the session's. Every write goes through the engine under the vault lock.

mod report;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use podstage_proto::Code;
use podstage_proto::session_files::VaultPair;
use podstage_proto::session_files::paths::VAULT_PAIRS;

use crate::error::{Error, Result};
use crate::fsx::{Folder, Opened};
use crate::run::Ctx;
use crate::sys::Signal;

use super::engine::{self, Ending};
use super::liveness;
use super::text::{log_stamp, py_repr, unix_f64, unix_secs_i64};
use super::tree;
use super::vault::Vault;

pub(super) use report::join;
pub use report::{
    EXEC_TIMEOUT, RESULTS_PREFIX, SESSION_BIN, VaultResult, argv, exec, in_session, results,
    results_line,
};

/// How long a final reconcile waits after SIGTERM before SIGKILL.
pub const GRACE: Duration = Duration::from_secs(10);
/// How long it waits after SIGKILL.
const KILL_WAIT: Duration = Duration::from_secs(2);
/// The poll step of those waits.
const POLL: Duration = Duration::from_millis(100);

/// What a pass does besides apply and post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// The watcher: a failed post is retried only once a side changed.
    Watch,
    /// An explicit reconcile: a failed post is retried.
    Explicit,
    /// The session stop: a marked game still running is ended first
    /// (SIGTERM, `grace`, SIGKILL), then posted.
    Final { grace: Duration },
}

/// What a pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Its log lines, as appended to each vault's `log.txt`.
    pub lines: Vec<String>,
    /// One per vault it went over, skipped ones left out.
    pub results: Vec<VaultResult>,
}

/// The last message logged per vault and source (`post`, `pending`,
/// `final`): a lasting condition is logged once, not once per watcher
/// tick. A source clears only its own entry, when its condition ends.
#[derive(Debug, Default)]
pub struct Said(BTreeMap<(PathBuf, &'static str), String>);

impl Said {
    /// Logs `msg` for `source` unless it repeats that source's last one.
    fn say(
        &mut self,
        ctx: &Ctx,
        dir: &Path,
        vault: Option<&Vault>,
        source: &'static str,
        msg: String,
        out: &mut Vec<String>,
    ) {
        let key = (dir.to_path_buf(), source);
        if self.0.get(&key) == Some(&msg) {
            return;
        }
        let line = format!(
            "{} reconcile {msg}",
            log_stamp(unix_secs_i64(ctx.clock.now()))
        );
        self.0.insert(key, msg);
        match vault {
            Some(v) => v.append_log(std::slice::from_ref(&line)),
            None => log::warn!("{}: {line}", dir.display()),
        }
        out.push(line);
    }

    fn clear(&mut self, dir: &Path, source: &'static str) {
        self.0.remove(&(dir.to_path_buf(), source));
    }
}

/// The vaults `roots` name, each once: a root holding `pairs.json` is a
/// vault, any other root names its sub-folders that hold one (name order).
/// A root that cannot be read names none. Each vault is spelled as its
/// root plus its name: a skip list matches that spelling.
pub fn vaults(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for root in roots.iter().filter(|r| !r.as_os_str().is_empty()) {
        let Ok(folder) = Folder::open_beneath(root, &[], false) else {
            continue;
        };
        let found = if holds_pairs(&folder) {
            vec![root.clone()]
        } else {
            let mut names = folder.names().unwrap_or_default();
            names.sort();
            names
                .into_iter()
                .filter(|n| folder.open_dir(n).is_ok_and(|d| holds_pairs(&d)))
                .map(|n| root.join(n))
                .collect()
        };
        for v in found {
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

fn holds_pairs(folder: &Folder) -> bool {
    matches!(
        folder.lstat(OsStr::new(VAULT_PAIRS)),
        Ok(Some(meta)) if meta.kind == crate::fsx::Kind::Regular
    )
}

/// One pass over the vaults of `roots`: per vault not in `skip` (by path
/// as [`vaults`] spells it, never by folder name, which does not tell a
/// shared vault from a sandbox's), end the game ([`Pass::Final`]), apply a
/// pending resolution, post a dead game. A vault that fails is logged,
/// reported in [`Report::results`], and the others go on.
pub fn pass(ctx: &Ctx, roots: &[PathBuf], skip: &[PathBuf], how: Pass, said: &mut Said) -> Report {
    let mut out = Vec::new();
    let mut results = Vec::new();
    for dir in vaults(roots) {
        if skip.contains(&dir) {
            continue;
        }
        let vault = match Vault::open(&dir) {
            Ok(v) => v,
            Err(e) => {
                said.say(
                    ctx,
                    &dir,
                    None,
                    "post",
                    format!("failed: {}", e.detail),
                    &mut out,
                );
                results.push(VaultResult::failed(&dir, e.detail));
                continue;
            }
        };
        let ran = one(ctx, &vault, how, said, &mut out);
        if let Err(e) = &ran {
            let msg = format!("failed: {}", e.detail);
            said.say(ctx, &dir, Some(&vault), "post", msg, &mut out);
        }
        results.push(report::result_of(&vault, &ran));
    }
    Report {
        lines: out,
        results,
    }
}

/// An explicit reconcile (`saves reconcile <roots>`): [`pass`] that
/// retries a failed post.
pub fn explicit(ctx: &Ctx, roots: &[PathBuf], skip: &[PathBuf]) -> Report {
    pass(ctx, roots, skip, Pass::Explicit, &mut Said::default())
}

/// The final reconcile at the session stop (R-SAV-16, `saves reconcile
/// <roots> --final`): per vault not in `skip`, the marked game's processes
/// get SIGTERM, then after `grace` SIGKILL, and the vault is posted once
/// none of the game is left that was not killed. Only
/// [`liveness::to_end`]'s processes are signalled: never the runner (the
/// recorded pid, while it still names the recorded process), an engine
/// run, pid 1 or this process. A post killed halfway leaves both sides
/// changed and the next post records a false conflict.
pub fn final_pass(ctx: &Ctx, roots: &[PathBuf], skip: &[PathBuf], grace: Duration) -> Report {
    pass(
        ctx,
        roots,
        skip,
        Pass::Final { grace },
        &mut Said::default(),
    )
}

/// `podstage saves reconcile` in the session: [`final_pass`] (`last`) or
/// [`explicit`] over `roots`, each a vault of `bound` ([`anchored`]).
/// `last`: the first line is [`results_line`], the only place the host
/// learns which vaults synced.
pub fn inside(
    ctx: &Ctx,
    bound: &[PathBuf],
    roots: &[PathBuf],
    skip: &[PathBuf],
    last: bool,
) -> Result<Vec<String>> {
    anchored(bound, roots)?;
    if !last {
        return Ok(explicit(ctx, roots, skip).lines);
    }
    let report = final_pass(ctx, roots, skip, GRACE);
    let mut lines = vec![results_line(&report.results)];
    lines.extend(report.lines);
    Ok(lines)
}

/// Refuses (`Code::Invalid`) a root that is not one of `bound`, the vaults
/// the host set at the container's start (`PS_SAVES_VAULT`), or right below
/// one: absolute, plain names only. Dropping the check lets a caller in the
/// session point the engine at any folder it can name.
pub(super) fn anchored(bound: &[PathBuf], roots: &[PathBuf]) -> Result<()> {
    let plain = |p: &Path| {
        p.is_absolute()
            && p.components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
    };
    let bound: Vec<&PathBuf> = bound.iter().filter(|b| plain(b)).collect();
    for root in roots {
        let is_bound = |p: &Path| bound.iter().any(|b| b.as_path() == p);
        if !plain(root) || !(is_bound(root) || root.parent().is_some_and(is_bound)) {
            return Err(Error::new(
                Code::Invalid,
                format!(
                    "{} is no vault this session was given; nothing reconciled",
                    root.display()
                ),
            ));
        }
    }
    Ok(())
}

fn one(ctx: &Ctx, vault: &Vault, how: Pass, said: &mut Said, out: &mut Vec<String>) -> Result<()> {
    let ended = match how {
        Pass::Final { grace } => terminate(ctx, vault, grace, said, out)?,
        Pass::Watch | Pass::Explicit => Ended::Untouched,
    };
    apply_pending(ctx, vault, said, out)?;
    post_if_dead(ctx, vault, how, &ended, said, out)
}

/// What [`terminate`] did to the game of a vault.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ended {
    /// Nothing was signalled: the post asks [`liveness::alive`].
    Untouched,
    /// Processes were signalled; `killed` got SIGKILL, and each of them
    /// writes nothing more, also while it is still listed (a zombie, a
    /// process stuck in the kernel).
    Signalled { killed: BTreeSet<u32> },
}

/// The processes of the marked game of `vault` a final reconcile ends
/// ([`liveness::to_end`]), from its state as it reads now: the runner may
/// have posted (none) or deferred and recorded its tree meanwhile.
fn left(ctx: &Ctx, vault: &Vault) -> Result<Option<(String, Vec<u32>)>> {
    let marker = vault.state()?.running.filter(|m| !m.game.is_empty());
    Ok(marker.map(|m| {
        let pids = liveness::to_end(ctx.procs.as_ref(), &m).pids;
        (m.game, pids)
    }))
}

/// Ends the marked game of `vault`: SIGTERM, up to `grace`, then SIGKILL,
/// up to 2 s, to [`liveness::to_end`]'s processes, read again each round.
/// Runs without the vault lock, so the runner's own post can take it; a
/// held prefix lock counts as the game still running, which gives the
/// runner time to post and exit. A process that cannot be signalled is
/// not in `killed`, and the post holds while it lives.
fn terminate(
    ctx: &Ctx,
    vault: &Vault,
    grace: Duration,
    said: &mut Said,
    out: &mut Vec<String>,
) -> Result<Ended> {
    let Some((game, first)) = left(ctx, vault)? else {
        return Ok(Ended::Untouched);
    };
    if first.is_empty() {
        return Ok(Ended::Untouched);
    }
    let procs = ctx.procs.as_ref();
    let pairs = vault.pairs();
    let pids = |v: &Vault| left(ctx, v).map(|l| l.map(|(_, p)| p).unwrap_or_default());
    let mut killed = BTreeSet::new();
    for (sig, wait) in [(Signal::Term, grace), (Signal::Kill, KILL_WAIT)] {
        for pid in pids(vault)? {
            match procs.signal(pid, sig) {
                Ok(()) if sig == Signal::Kill => {
                    killed.insert(pid);
                }
                Ok(()) => {}
                Err(e) => log::warn!("{} to pid {pid}: {e}", sig.name()),
            }
        }
        let msg = format!("session stop: {} to game {}", sig.name(), py_repr(&game));
        said.say(ctx, vault.path(), Some(vault), "final", msg, out);
        let deadline = ctx.clock.monotonic() + wait;
        while (!pids(vault)?.is_empty() || liveness::prefix_lock_held(&pairs))
            && ctx.clock.monotonic() < deadline
        {
            ctx.clock.sleep(POLL);
        }
        if pids(vault)?.is_empty() {
            break;
        }
    }
    Ok(Ended::Signalled { killed })
}

/// Applies a recorded resolution (R-SAV-19); while the game is alive or
/// its prefix lock is held it stays pending, a failure is logged once and
/// stays pending.
fn apply_pending(ctx: &Ctx, vault: &Vault, said: &mut Said, out: &mut Vec<String>) -> Result<()> {
    let dir = vault.path();
    let state = vault.state()?;
    let Some(keep) = state.pending_resolution else {
        said.clear(dir, "pending");
        return Ok(());
    };
    let alive = state
        .running
        .as_ref()
        .is_some_and(|m| liveness::alive(ctx.procs.as_ref(), m));
    if alive || liveness::prefix_lock_held(&vault.pairs()) {
        let msg = format!("pending resolution ({keep}) waits until the game ends");
        said.say(ctx, dir, Some(vault), "pending", msg, out);
        return Ok(());
    }
    match engine::parse_keep(&keep).and_then(|side| engine::resolve(ctx, vault, side)) {
        Ok(_) => said.clear(dir, "pending"),
        Err(e) => {
            let msg = format!("pending resolution ({keep}) not applied: {}", e.detail);
            said.say(ctx, dir, Some(vault), "pending", msg, out);
        }
    }
    Ok(())
}

/// Posts when the running marker is set and its game is gone (R-SAV-15).
/// Marker check and post share one vault-lock hold, so a concurrent
/// reconcile or the runner's own post finds the marker cleared. A failed
/// post is recorded on the marker with a fingerprint of both sides and,
/// without a retry (the watcher), not tried again until a side changes:
/// each try snapshots again. After [`terminate`] signalled the game, it is
/// gone once every process [`liveness::to_end`] still names got SIGKILL
/// and none is left that it may not signal; else the vault stays pending.
/// A held prefix lock counts as a live game either way: a post then
/// copies a save mid-write.
fn post_if_dead(
    ctx: &Ctx,
    vault: &Vault,
    how: Pass,
    ended: &Ended,
    said: &mut Said,
    out: &mut Vec<String>,
) -> Result<()> {
    let dir = vault.path();
    let guard = vault.lock(ctx)?;
    let state = vault.state()?;
    let Some(marker) = state.running else {
        said.clear(dir, "post");
        return Ok(());
    };
    let pairs = vault.pairs();
    let procs = ctx.procs.as_ref();
    let runs = match ended {
        Ended::Untouched => liveness::alive(procs, &marker),
        Ended::Signalled { killed } => {
            let left = liveness::to_end(procs, &marker);
            let runs = left.unsure || left.pids.iter().any(|p| !killed.contains(p));
            if runs {
                let msg = format!(
                    "session stop: a process of game {} was not ended; not posted",
                    py_repr(&marker.game)
                );
                said.say(ctx, dir, Some(vault), "final", msg, out);
            }
            runs
        }
    };
    if runs || lock_held(ctx, &pairs, how) {
        said.clear(dir, "post");
        return Ok(());
    }
    if marker.failed_at.is_some()
        && how == Pass::Watch
        && marker.fingerprint.as_deref() == Some(fingerprint(&pairs).as_str())
    {
        return Ok(());
    }
    let ending = match ended {
        Ended::Untouched => Ending::Gone,
        Ended::Signalled { .. } => Ending::Killed,
    };
    match engine::post_held(ctx, &guard, ending) {
        Ok(o) => {
            out.extend(o.lines);
            said.clear(dir, "post");
        }
        Err(e) => {
            // A state that no longer reads is left as it is (kept-file
            // rule); the failure is logged either way.
            if let Ok(mut state) = vault.state() {
                let mut m = state.running.take().unwrap_or(marker);
                m.failed_at = Some(unix_f64(ctx.clock.now()));
                m.error = Some(e.detail.clone());
                m.fingerprint = Some(fingerprint(&pairs));
                state.running = Some(m);
                guard.write_state(&state)?;
            }
            let msg = format!(
                "post failed, not retried until a side changes: {}",
                e.detail
            );
            said.say(ctx, dir, Some(vault), "post", msg, out);
        }
    }
    Ok(())
}

/// [`liveness::prefix_lock_held`]; a final pass probes a held lock once
/// more after [`POLL`]: a host probe holds it for an instant, and a stop
/// in that instant would leave the vault pending.
fn lock_held(ctx: &Ctx, pairs: &[VaultPair], how: Pass) -> bool {
    if !liveness::prefix_lock_held(pairs) {
        return false;
    }
    if !matches!(how, Pass::Final { .. }) {
        return true;
    }
    ctx.clock.sleep(POLL);
    liveness::prefix_lock_held(pairs)
}

/// A digest of both sides of every pair: per root its path, then per
/// regular file (name order, no link followed, temp files left out) its
/// relative path, size and mtime. No file is read.
pub fn fingerprint(pairs: &[VaultPair]) -> String {
    let mut h = Sha256::new();
    for pair in pairs {
        for root in [&pair.host, &pair.sandbox] {
            h.update(b"|");
            h.update(root.as_bytes());
            let Ok(Some(folder)) = tree::open_side(Path::new(root)) else {
                continue;
            };
            let mut files = tree::walk_as_far(&folder).0.files;
            files.sort_by(|a, b| a.rel.cmp(&b.rel));
            for f in files {
                let Ok(Some((dir, name))) = tree::parent_of(&folder, &f.parts) else {
                    continue;
                };
                if let Ok(Opened::Regular(_, meta)) = dir.open_regular(name) {
                    let mtime = tree::mtime_ns(&meta);
                    h.update(format!("{}:{}:{mtime};", f.rel, meta.len()).as_bytes());
                }
            }
        }
    }
    crate::fsx::hex(&h.finalize())
}

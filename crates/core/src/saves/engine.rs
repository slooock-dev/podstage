//! The engine's runs on one vault: pre at game start, post at game end,
//! resolve and restore. Each takes the vault lock for its whole run and
//! takes only what it is given: the vault, the game, the clock and the
//! process table of `ctx`. It neither reads the config nor knows sessions.
//!
//! A run that fails part way leaves every side it wrote snapshotted first
//! (R-SAV-05) and the state as it was; its log lines are not appended. The
//! caller logs the failure.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

use podstage_proto::Code;
use podstage_proto::api::Side;
use podstage_proto::session_files::{RunningMarker, VaultStateFile};

use crate::error::{Error, Result};
use crate::run::Ctx;
use crate::sys::ProcRead;

use super::decide;
use super::liveness::{self, Root, Seen};
use super::mirror;
use super::run::Run;
use super::text::{py_repr, py_repr_value};
use super::vault::{Vault, VaultGuard, refused, snapshot_seconds};

pub use super::rebase::{names_root_read, rebase};

/// What a run did, with its log lines (appended to `log.txt` as well).
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub step: Step,
    pub lines: Vec<String>,
    /// Pairs left out of the run: a side could not be read.
    pub left_out: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The pairs were walked and the state written.
    Ran,
    /// The game still runs: no side and no state was written, the running
    /// marker stays.
    Running,
    /// The prefix lock is held (R-SAV-14): nothing was written, the marker
    /// stays.
    PrefixHeld,
    /// No running marker: nothing to post.
    NoMarker,
}

/// How the game ended, which decides what a post checks first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The runner's post after its game returned (R-SAV-13): deferred
    /// while a process carries the game's marker. The prefix lock is not
    /// probed: the runner holds it.
    Returned,
    /// The watcher's post: only with a running marker whose game is gone
    /// ([`liveness::alive`]) and a free prefix lock.
    Gone,
    /// The final post after the game was ended (`dead`, R-SAV-16): only
    /// with a running marker and a free prefix lock; the marker's processes
    /// are not asked (a zombie or a process stuck in the kernel writes
    /// nothing more). The only post that takes a side while processes
    /// carry the marker: its caller (`reconcile`'s final pass) checked that
    /// it sent SIGKILL to every process [`liveness::to_end`] still names
    /// and that none of the game is left it could not signal.
    Killed,
}

/// Ends `run` and reports it.
fn ran(mut run: Run<'_>) -> Result<Outcome> {
    let left_out = std::mem::take(&mut run.left_out);
    Ok(Outcome {
        step: Step::Ran,
        lines: run.finish()?,
        left_out,
    })
}

impl Outcome {
    fn nothing(step: Step) -> Outcome {
        Outcome {
            step,
            lines: Vec::new(),
            left_out: Vec::new(),
        }
    }
}

/// `keep` as a side: `host` or `sandbox`, else `Code::Invalid`.
pub fn parse_keep(keep: &str) -> Result<Side> {
    match keep {
        "host" => Ok(Side::Host),
        "sandbox" => Ok(Side::Sandbox),
        other => Err(Error::new(
            Code::Invalid,
            format!("keep must be 'host' or 'sandbox', not {}", py_repr(other)),
        )),
    }
}

/// Game start (R-SAV-02): every pair by the pre table, then the running
/// marker `{pid, game, since, ns, start}` (R-SAV-11), set also when pairs
/// conflict. `pid` is the runner; `ns` the engine's own pid namespace,
/// `start` the runner's start time, each null when unreadable.
pub fn pre(ctx: &Ctx, vault: &Vault, game: &str, pid: u32) -> Result<Outcome> {
    let guard = vault.lock(ctx)?;
    let mut run = Run::new(ctx, &guard, "pre")?;
    for idx in 0..run.pairs.len() {
        decide::pair_pre(&mut run, idx)?;
    }
    let ns = match liveness::own_ns(ctx.procs.as_ref()) {
        ProcRead::Found(ns) => Some(ns),
        ProcRead::Gone | ProcRead::Unknown => None,
    };
    let start = match ctx.procs.stat(pid) {
        ProcRead::Found(stat) => Some(stat.start_time.to_string()),
        ProcRead::Gone | ProcRead::Unknown => None,
    };
    run.state.running = Some(RunningMarker {
        error: None,
        failed_at: None,
        fingerprint: None,
        game: game.to_owned(),
        ns,
        pid,
        since: run.now_f64(),
        start,
        tree: None,
        extra: Default::default(),
    });
    ran(run)
}

/// Game end (R-SAV-03): takes the vault lock and runs [`post_held`].
pub fn post(ctx: &Ctx, vault: &Vault, ending: Ending) -> Result<Outcome> {
    let guard = vault.lock(ctx)?;
    post_held(ctx, &guard, ending)
}

/// [`post`] under a vault lock the caller holds: the watcher checks the
/// marker and posts in one hold (R-SAV-15). Every pair by the post table,
/// then the running marker removed. A runner's post that waits for the
/// game records the game's tree in the marker first ([`liveness::tree`]):
/// once the runner is gone, the watcher sees it no other way.
/// A tree that cannot be read is recorded as null and holds the post.
pub fn post_held(ctx: &Ctx, guard: &VaultGuard<'_>, ending: Ending) -> Result<Outcome> {
    let procs = ctx.procs.as_ref();
    let state = guard.vault().state()?;
    match (ending, state.running.as_ref()) {
        (Ending::Returned, Some(m)) if !m.game.is_empty() => {
            let root = Root::of(procs, m);
            let marked = liveness::marked(procs, &m.game);
            if marked.seen_in(procs, root) != Seen::No {
                let tree = match root {
                    Root::Pid(runner) => liveness::tree(procs, runner),
                    Root::Gone | Root::Unknown => None,
                };
                // An empty tree is not written: the state stays as 0.10
                // left it, and without a record the watcher counts every
                // unreadable process.
                if tree.as_ref().is_none_or(|t| !t.is_empty()) {
                    let mut kept = state.clone();
                    if let Some(m) = kept.running.as_mut() {
                        m.tree = Some(tree);
                    }
                    guard.write_state(&kept)?;
                }
                let mut run = Run::new(ctx, guard, "post")?;
                run.log(waiting(
                    &m.game,
                    &marked,
                    &marked.unreadable_in(procs, root),
                ));
                let lines = std::mem::take(&mut run.lines);
                guard.vault().append_log(&lines);
                return Ok(Outcome {
                    step: Step::Running,
                    lines,
                    left_out: Vec::new(),
                });
            }
        }
        (Ending::Returned, _) => {}
        (Ending::Gone | Ending::Killed, None) => return Ok(Outcome::nothing(Step::NoMarker)),
        (Ending::Gone | Ending::Killed, Some(m)) => {
            if ending == Ending::Gone && liveness::alive(procs, m) {
                return Ok(Outcome::nothing(Step::Running));
            }
            if liveness::prefix_lock_held(&guard.vault().pairs()) {
                return Ok(Outcome::nothing(Step::PrefixHeld));
            }
        }
    }
    let mut run = Run::new(ctx, guard, "post")?;
    for idx in 0..run.pairs.len() {
        decide::pair_post(&mut run, idx)?;
    }
    run.state.running = None;
    ran(run)
}

/// Why the runner's post waits: a process carries the marker, or only
/// processes of the game's tree that could not be read (`unreadable`)
/// might (named by pid, so the wait can be told apart in `log.txt`).
fn waiting(game: &str, marked: &liveness::Marked, unreadable: &[u32]) -> String {
    if !marked.pids.is_empty() {
        return format!(
            "game {} still running (the launcher returned), synced when it ends",
            py_repr(game)
        );
    }
    let what = match unreadable {
        [] => "cannot read the process list".to_owned(),
        [pid] => format!("cannot read process {pid}"),
        pids => format!(
            "cannot read processes {}",
            pids.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    format!(
        "game {} may still run: {what}, synced when it ends",
        py_repr(game)
    )
}

/// Refuses while the marker's game is alive or the prefix lock is held:
/// checked under the vault lock by every writer besides pre and post.
fn refuse_if_running(ctx: &Ctx, guard: &VaultGuard<'_>, state: &VaultStateFile) -> Result<()> {
    if let Some(m) = &state.running
        && liveness::alive(ctx.procs.as_ref(), m)
    {
        return Err(refused(format!(
            "game {} is running; quit it first",
            py_repr(&m.game)
        )));
    }
    if liveness::prefix_lock_held(&guard.vault().pairs()) {
        return Err(refused(
            "the game's prefix is in use; quit the game first".to_owned(),
        ));
    }
    Ok(())
}

fn is_dir(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

/// Settles every open conflict: side `keep` is mirrored onto the other
/// one (snapshotted first) and agreed; a recorded pending resolution is
/// cleared. Refuses while the game runs, and before writing anything when
/// a kept side or a host side of a conflicting pair is missing: a missing
/// host folder is not mounted, and making it would write into the
/// container while the host keeps its saves.
pub fn resolve(ctx: &Ctx, vault: &Vault, keep: Side) -> Result<Outcome> {
    let guard = vault.lock(ctx)?;
    refuse_if_running(ctx, &guard, &vault.state()?)?;
    let mut run = Run::new(ctx, &guard, "resolve")?;
    let open: Vec<usize> = (0..run.pairs.len())
        .filter(|i| run.entry(*i).status.as_deref() == Some("conflict"))
        .collect();
    for &idx in &open {
        let (host, sandbox) = run.paths(idx);
        let kept = if keep == Side::Host { host } else { sandbox };
        if !is_dir(kept) {
            return Err(refused(format!(
                "cannot keep {}: {} does not exist",
                keep.as_str(),
                kept.display()
            )));
        }
        if !is_dir(host) {
            return Err(refused(format!(
                "host unavailable: {} does not exist",
                host.display()
            )));
        }
    }
    let to = match keep {
        Side::Host => Side::Sandbox,
        Side::Sandbox => Side::Host,
        Side::Other(_) => return Err(refused("an unknown side keeps nothing".to_owned())),
    };
    for idx in open {
        decide::settle(&mut run, idx, to)?;
        run.log(format!("pair {idx}: kept {}", keep.as_str()));
    }
    run.state.pending_resolution = None;
    ran(run)
}

/// Writes `keep` as `vault`'s pending resolution under its lock: the
/// engine call `request` of 0.10, applied by the next reconcile once the
/// game is gone. Like every engine command it has no guard of its own:
/// the service records only through `saves::host::request` (session
/// stopped, no lock held); a caller past it records while the game may
/// run. A state that does not read is left as it is
/// (`Code::StoreInvalid`).
pub fn request(ctx: &Ctx, vault: &Vault, keep: Side) -> Result<()> {
    let guard = vault.lock_creating(ctx)?;
    let mut state = vault.state()?;
    state.pending_resolution = Some(keep.as_str().to_owned());
    guard.write_state(&state)
}

/// Restores snapshot `snapshot` into the side it was taken from. Each of
/// its pair folders goes to the pair whose identity it recorded; one whose
/// folders are no longer a pair is skipped and logged (T-SAV-16). The
/// target is snapshotted first (`restore`); the agreed state is left as it
/// is, so the next pre or post syncs the restored side onward, apart from
/// its entries at or below a name outside the sync on either side, which
/// are dropped, and such names are left alone in the target. Refuses while
/// the game runs. The snapshot is opened under the vault lock: one that is
/// gone (pruned by another run) is `Code::NotFound`, one that cannot be
/// opened is that error.
pub fn restore(ctx: &Ctx, vault: &Vault, snapshot: &str) -> Result<Outcome> {
    let guard = vault.lock(ctx)?;
    refuse_if_running(ctx, &guard, &vault.state()?)?;
    // Opened under the lock: a prune between the open and the lock would
    // leave an empty folder that restores nothing.
    let snaps = vault
        .snapshots()
        .map_err(|e| Error::io("open", &vault.path().join("snapshots"), &e))?;
    let opened = match snaps.as_ref().map(|s| s.open_dir(OsStr::new(snapshot))) {
        None => None,
        Some(Ok(snap)) => Some(snap),
        // Absent, or no folder, or a name that cannot be one.
        Some(Err(e))
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::NotADirectory
                    | io::ErrorKind::InvalidInput
            ) =>
        {
            None
        }
        Some(Err(e)) => {
            let at = vault.path().join("snapshots").join(snapshot);
            return Err(Error::io("open", &at, &e));
        }
    };
    let snap = opened
        .ok_or_else(|| Error::new(Code::NotFound, format!("no such snapshot: {snapshot}")))?;
    if snapshot_seconds(snapshot).is_none() {
        return Err(Error::new(
            Code::Invalid,
            format!("unrecognised snapshot name: {snapshot}"),
        ));
    }
    let side = if snapshot.split('-').nth(1) == Some("host") {
        Side::Host
    } else {
        Side::Sandbox
    };
    let mut run = Run::new(ctx, &guard, "restore")?;
    let at = vault.path().join("snapshots").join(snapshot);
    let mut indices: Vec<usize> = snap
        .names()
        .map_err(|e| Error::io("read", &at, &e))?
        .into_iter()
        .filter_map(|n| n.into_string().ok())
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .filter(|n| snap.open_dir(OsStr::new(n)).is_ok())
        .filter_map(|n| n.parse().ok())
        .collect();
    indices.sort_unstable();
    for idx in indices {
        let Some(target) = restore_target(&mut run, &snap, idx) else {
            continue;
        };
        let (host, sandbox) = run.paths(target);
        let (host, sandbox) = (host.to_path_buf(), sandbox.to_path_buf());
        let outside = decide::read_sides(&mut run, target)?.outside;
        decide::forget(&mut run, target, &outside);
        let host_there = is_dir(&host);
        run.compared |= host_there;
        if side == Side::Host && !host_there {
            run.log(format!(
                "pair {target}: host unavailable, {snapshot} not restored"
            ));
            continue;
        }
        let dst = if side == Side::Host { host } else { sandbox };
        let to = mirror::open_target(&dst)?;
        run.snapshot(target, side, "restore", &to, &dst)?;
        let from = snap
            .open_dir(OsStr::new(&idx.to_string()))
            .map_err(|e| Error::io("open", &at, &e))?;
        let mirrored = mirror::mirror_into(&from, &to, &dst, &outside)?;
        decide::log_mirrored(&mut run, target, &mirrored);
        run.log(format!(
            "pair {target}: restored {snapshot} into {}",
            side.as_str()
        ));
    }
    ran(run)
}

/// The current pair that snapshot folder `idx` restores into: by its
/// recorded identity, the same index when it still names those folders,
/// else the pair that does now, else none. Without a recorded identity by
/// index, and only while no pair was removed (no state entry beyond the
/// pair list).
fn restore_target(run: &mut Run<'_>, snap: &crate::fsx::Folder, idx: usize) -> Option<usize> {
    let pairs = run.pairs.len();
    let Some(recorded) = run.guard.vault().snapshot_identity(snap, idx) else {
        let removed = run.state.pairs.keys().any(|k| {
            !k.is_empty()
                && k.bytes().all(|b| b.is_ascii_digit())
                && k.parse::<usize>().map_or(true, |n| n >= pairs)
        });
        if removed {
            run.log(format!(
                "pair {idx}: snapshot has no recorded folders and the pair list changed, skipped"
            ));
            return None;
        }
        if idx >= pairs {
            return None;
        }
        run.log(format!(
            "pair {idx}: snapshot has no recorded folders, restored by index"
        ));
        return Some(idx);
    };
    let ident: Option<[String; 2]> = serde_json::from_value(recorded.clone()).ok();
    if let Some(ident) = ident {
        if run.idents.get(idx) == Some(&ident) {
            return Some(idx);
        }
        if let Some(pos) = run.idents.iter().position(|i| *i == ident) {
            return Some(pos);
        }
    }
    run.log(format!(
        "pair {idx}: snapshot folders {} are no longer a pair, skipped",
        py_repr_value(&recorded)
    ));
    None
}

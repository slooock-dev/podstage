//! The switch of a game between one prefix for every sandbox and one per
//! sandbox (F-GAC-11, F-GAC-17) and the detach from the desktop's prefix
//! (F-GAC-12): the refusals a route answers before its job, then the
//! engine of `prefix::switch` with the appid carry under its guard.

use podstage_proto::api::{
    Backup, MoveHow, PrefixChange, PrefixLine, PrefixMode, PrefixMove, PrefixReport,
};
use podstage_proto::session_files::{BackupEntry, JournalOp, MoveMethod};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{self, Config, trim_space};
use crate::error::{Error, Result};
use crate::games::carry;
use crate::games::model::{Game, Roots};
use crate::prefix::switch::{self, Switched, ToParallel, ToShared};
use crate::prefix::{self, backups};
use crate::run::{Caller, Ctx, Progress};
use crate::sources;

use super::global;

/// The answer of a switch to per sandbox for a game with save pairs that
/// does not say whether they stay synced.
pub const KEEP_SYNC_QUESTION: &str = "keep_sync: each sandbox gets its own prefix; send \
     keep_sync true to keep the save folders synced between them, false to let them part";

/// What [`set_prefix`] refuses before its job: `Invalid` for a mode other
/// than shared or parallel and for `from_sandbox` with parallel,
/// `NotFound` for the game and for `from_sandbox`, `KeepSyncNeeded` for a
/// switch to parallel of a game with save pairs without `keep_sync`.
pub fn check_set_prefix(
    ctx: &Ctx,
    _caller: Caller,
    game: &GameId,
    req: &PrefixChange,
) -> Result<()> {
    if !matches!(req.mode, PrefixMode::Shared | PrefixMode::Parallel) {
        return Err(config::field("mode", "shared or parallel"));
    }
    if req.mode == PrefixMode::Parallel && req.from_sandbox.is_some() {
        return Err(config::field("from_sandbox", "goes with mode shared"));
    }
    let cfg = config::load(ctx)?;
    let raw = global(&cfg, game)?;
    if let Some(sid) = &req.from_sandbox
        && !cfg.sandboxes.iter().any(|s| &s.name == sid)
    {
        return Err(Error::new(Code::NotFound, format!("no sandbox {sid}")));
    }
    if req.mode == PrefixMode::Parallel && req.keep_sync.is_none() && !raw.saves.is_empty() {
        return Err(Error::new(Code::KeepSyncNeeded, KEEP_SYNC_QUESTION));
    }
    Ok(())
}

/// Switches game `game` to one prefix for every sandbox (`shared`: the
/// prefix of `from_sandbox`, default the newest, moves; the others stay as
/// backups; the Proton pin is set) or a prefix per sandbox (`parallel`,
/// the save pairs synced or not by `keep_sync`). Under the switch's guard
/// and before it looks at the sandboxes' folders, the appid carry of a
/// rename runs (`games::carry::before_switch`); a carry held in a sandbox
/// refuses the switch with its reason and nothing moves. Refusals as
/// [`check_set_prefix`] and `prefix::switch`. Moves whole prefixes: run it
/// as a job.
pub fn set_prefix(
    ctx: &Ctx,
    caller: Caller,
    game: &GameId,
    req: PrefixChange,
    progress: &dyn Progress,
) -> Result<PrefixReport> {
    check_set_prefix(ctx, caller.clone(), game, &req)?;
    let tool_before = global(&config::load(ctx)?, game)?.compat_tool.clone();
    let carry = |cfg: &Config, g: &Game| carry::before_switch(ctx, cfg, g);
    let switched = if req.mode == PrefixMode::Shared {
        let opts = ToShared {
            from: req.from_sandbox.clone(),
        };
        switch::to_shared_with(ctx, game, &opts, &carry, progress)?
    } else {
        let opts = ToParallel {
            keep_sync: req.keep_sync.unwrap_or(false),
        };
        switch::to_parallel_with(ctx, game, &opts, &carry, progress)?
    };
    let tool_after = global(&config::load(ctx)?, game)?.compat_tool.clone();
    let pinned = if trim_space(&tool_before).is_empty() {
        tool_after
    } else {
        String::new()
    };
    report(ctx, caller, switched, pinned)
}

/// What [`detach`] refuses before its job: `NotFound` for the game,
/// `NotInPlace` for one that does not run in the desktop's prefix. A
/// detach that stopped half way after its config write is not refused:
/// the engine finishes it, also one stopped before its last step whose
/// game starts already (a journal at commit with the change in the
/// config).
pub fn check_detach(ctx: &Ctx, _caller: Caller, game: &GameId) -> Result<()> {
    let cfg = config::load(ctx)?;
    let raw = global(&cfg, game)?;
    if raw.prefix_mode == config::PrefixMode::Desktop {
        return Ok(());
    }
    let stopped = Game::parse(raw, &Roots::resolve(&ctx.paths))
        .is_ok_and(|g| prefix::left_out(ctx, &g).is_some() || prefix::detach_open(ctx, &g));
    if stopped {
        return Ok(());
    }
    Err(Error::new(
        Code::NotInPlace,
        format!("{} does not run in the desktop's prefix", raw.name),
    ))
}

/// Gives game `game`, which runs in the desktop's prefix, a copy of it as
/// its shared prefix (F-GAC-12): the desktop's folder is only read,
/// `desktop_appid` and `source` stay, Proton is pinned. Under the engine's
/// guard and after its refusals the appid carry runs
/// (`games::carry::before_switch`). Refusals as [`check_detach`] and
/// `prefix::switch::detach_with`. Copies a whole prefix: run it as a job.
pub fn detach(
    ctx: &Ctx,
    caller: Caller,
    game: &GameId,
    progress: &dyn Progress,
) -> Result<PrefixReport> {
    check_detach(ctx, caller.clone(), game)?;
    let tool_before = global(&config::load(ctx)?, game)?.compat_tool.clone();
    let carry = |cfg: &Config, g: &Game| carry::before_switch(ctx, cfg, g);
    let switched = switch::detach_with(ctx, game, &carry, progress)?;
    let tool_after = global(&config::load(ctx)?, game)?.compat_tool.clone();
    let pinned = if trim_space(&tool_before).is_empty() {
        tool_after
    } else {
        String::new()
    };
    report(ctx, caller, switched, pinned)
}

/// The answer of a switch: what moved, the backups it left, its notes and
/// what waits, one English line each in `summary`.
fn report(ctx: &Ctx, caller: Caller, s: Switched, pinned: String) -> Result<PrefixReport> {
    let id = s.game.clone();
    let line = |text: &str| PrefixLine {
        game: id.clone(),
        text: text.to_owned(),
    };
    let moved: Vec<PrefixMove> = s
        .moved
        .iter()
        .map(|m| PrefixMove {
            game: id.clone(),
            sandbox: Sid::parse(&m.sandbox).ok(),
            how: match (m.method, s.op) {
                (MoveMethod::Rename, _) => MoveHow::Rename,
                (MoveMethod::Copy, JournalOp::Detach) => MoveHow::Detach,
                (MoveMethod::Copy, _) => MoveHow::Copy,
                (MoveMethod::Empty, _) => MoveHow::Empty,
            },
        })
        .collect();
    let listed = backups::list(ctx, &id)?;
    let roots = Roots::resolve(&ctx.paths);
    let backups: Vec<Backup> = s
        .backups
        .iter()
        .enumerate()
        .map(|(i, b)| backup(&id, &roots, &listed, i, b))
        .collect();
    let notes: Vec<PrefixLine> = s.notes.iter().map(|n| line(n)).collect();
    let waiting: Vec<PrefixLine> = s.waiting.iter().map(|w| line(w)).collect();
    let mut summary: Vec<String> = moved.iter().map(moved_text).collect();
    summary.extend(
        backups
            .iter()
            .map(|b| format!("{id}: backup {} ({}, {})", b.path, size_text(b.size), b.why)),
    );
    summary.extend(notes.iter().map(|n| format!("{id}: {}", n.text)));
    summary.extend(waiting.iter().map(|w| format!("{id}: waits, {}", w.text)));
    Ok(PrefixReport {
        moved,
        backups,
        waiting,
        failed: Vec::new(),
        notes,
        summary,
        pinned,
        game: super::get(ctx, caller, &id)?,
    })
}

/// Backup `b` of the change with its index in the game's backup list (the
/// one a backup action names), else its place in the change.
fn backup(
    id: &GameId,
    roots: &Roots,
    listed: &[backups::Listed],
    i: usize,
    b: &BackupEntry,
) -> Backup {
    let index = listed
        .iter()
        .find(|l| l.entry.path == b.path)
        .map_or(i, |l| l.index);
    backup_line(id, roots, index, b)
}

/// Entry `b` of game `id`'s backup list at `index`, as the API shows it.
pub(super) fn backup_line(id: &GameId, roots: &Roots, index: usize, b: &BackupEntry) -> Backup {
    Backup {
        index: u32::try_from(index).unwrap_or(u32::MAX),
        game: id.clone(),
        path: b.path.clone(),
        shown: sources::home_relative(roots, std::path::Path::new(&b.path)),
        sandbox: Sid::parse(&b.sandbox).ok(),
        why: b.why.clone(),
        size: b.size,
        measured: b.measured.is_some(),
    }
}

fn moved_text(m: &PrefixMove) -> String {
    let from = m.sandbox.as_ref().map(Sid::as_str).unwrap_or_default();
    let text = match m.how {
        MoveHow::Rename => format!("prefix of {from} moved"),
        MoveHow::Copy => format!("prefix of {from} copied, the source stays as a backup"),
        MoveHow::Detach => {
            "prefix copied from the desktop, the desktop's folder stays as it is".to_owned()
        }
        MoveHow::Empty => "no prefix to move, starts empty".to_owned(),
        MoveHow::Other(_) => format!("prefix of {from} changed"),
    };
    format!("{}: {text}", m.game)
}

/// `1.5 GB`, `600 MB`; `size unknown` before a size is measured.
fn size_text(bytes: Option<u64>) -> String {
    match bytes {
        None => "size unknown".to_owned(),
        Some(b) if b >= 1_000_000_000 => format!("{:.1} GB", b as f64 / 1e9),
        Some(b) => format!("{:.0} MB", b as f64 / 1e6),
    }
}

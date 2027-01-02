//! The save engine in a session: the `saves` roles of the staged binary
//! (`podstage saves pre|post|resolve|restore|interim`), and the runner's
//! calls of them around its game.
//!
//! The runner starts every engine run as its own process of the staged
//! binary, `podstage saves ...`: liveness checks tell an engine run by that
//! command line (R-SAV-12), and the run sits in a process group of its
//! own, out of the signal path of the runner and its game. A SIGINT or a
//! kill of the runner during `pre` lets the engine finish: an engine
//! stopped mid-mirror leaves the saves half mirrored, silently.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::session_files::paths::{LOCKS_DIR, SHARE_LOCKS};

use crate::error::{Error, Result};
use crate::run::{Cmd, Ctx, Outcome, Stream};
use crate::saves::engine::{self, Ending};
use crate::saves::interim;
use crate::saves::liveness::GAME_ENV;
use crate::saves::text::{log_stamp, unix_secs_i64};
use crate::saves::vault::Vault;

use super::{FAILED, Inside, LOCK_BUSY, STAGED};

/// What the runner keeps of an engine run's output; every line is passed
/// on as it comes.
const KEPT: usize = 64 * 1024;

/// One run of the save engine on one vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavesRun {
    /// Game start (R-SAV-02): `pid` is the runner's, `game` the marker's.
    Pre {
        vault: PathBuf,
        pid: u32,
        game: String,
    },
    /// The runner's game end (R-SAV-03): deferred while a process carries
    /// the game's marker.
    Post { vault: PathBuf },
    /// Settles the open conflicts: `keep` is `host` or `sandbox`.
    Resolve { vault: PathBuf, keep: String },
    /// Puts snapshot `snapshot` back.
    Restore { vault: PathBuf, snapshot: String },
}

impl SavesRun {
    fn name(&self) -> &'static str {
        match self {
            SavesRun::Pre { .. } => "pre",
            SavesRun::Post { .. } => "post",
            SavesRun::Resolve { .. } => "resolve",
            SavesRun::Restore { .. } => "restore",
        }
    }

    fn vault(&self) -> &Path {
        match self {
            SavesRun::Pre { vault, .. }
            | SavesRun::Post { vault }
            | SavesRun::Resolve { vault, .. }
            | SavesRun::Restore { vault, .. } => vault,
        }
    }
}

/// Runs `run` and returns the exit status (R-SAV-24): 0 when it ran, its
/// lines on stdout; [`LOCK_BUSY`] when the vault lock stayed held past
/// `VaultLockFile.wait` and nothing in the vault changed; [`FAILED`] for
/// every other failure. Each failure is printed as `podstage saves <run>:
/// <detail>` on stderr and logged in the vault's `log.txt` when the vault
/// opens.
pub fn saves(ctx: &Ctx, run: &SavesRun) -> i32 {
    let result = Vault::open(run.vault()).and_then(|vault| match engine_run(ctx, &vault, run) {
        Ok(lines) => Ok(lines),
        Err(e) => {
            let stamp = log_stamp(unix_secs_i64(ctx.clock.now()));
            vault.append_log(&[format!(
                "{stamp} reconcile {} failed: {}",
                run.name(),
                e.detail
            )]);
            Err(e)
        }
    });
    match result {
        Ok(lines) => {
            let mut out = std::io::stdout().lock();
            for line in lines {
                let _ = writeln!(out, "{line}");
            }
            0
        }
        Err(e) => {
            eprintln!("podstage saves {}: {}", run.name(), e.detail);
            if e.code == Code::LockBusy {
                LOCK_BUSY
            } else {
                FAILED
            }
        }
    }
}

fn engine_run(ctx: &Ctx, vault: &Vault, run: &SavesRun) -> Result<Vec<String>> {
    let outcome = match run {
        SavesRun::Pre { pid, game, .. } => engine::pre(ctx, vault, game, *pid)?,
        SavesRun::Post { .. } => engine::post(ctx, vault, Ending::Returned)?,
        SavesRun::Resolve { keep, .. } => engine::resolve(ctx, vault, engine::parse_keep(keep)?)?,
        SavesRun::Restore { snapshot, .. } => engine::restore(ctx, vault, snapshot)?,
    };
    Ok(outcome.lines)
}

/// `podstage saves interim <roots>`, which the host runs through `podman
/// exec`: [`interim::inside`] with the locks the host bound.
pub fn interim(ctx: &Ctx, inside: &Inside, roots: &[PathBuf]) -> Result<Vec<String>> {
    let data = inside.data.as_deref().filter(|d| d.is_absolute());
    let (Some(data), Some(session)) = (data, &inside.session) else {
        return Err(Error::new(
            Code::Invalid,
            "no data folder or no sandbox is set (PS_DATA_DIR, PS_SESSION)",
        ));
    };
    let (locks, records) = (data.join(LOCKS_DIR), inside.share.join(SHARE_LOCKS));
    interim::inside(ctx, &inside.vaults, roots, (&locks, &records), session)
}

/// Runs `podstage saves <args>` with the staged binary below `home` to its
/// end, however long it takes, and returns its exit status; None when it
/// could not be started (logged). Its lines go to the runner's stdout and
/// stderr as they come. It runs without the save marker: a process
/// carrying it counts as the game, and an engine run would keep an ended
/// game running.
pub(super) fn run(ctx: &Ctx, home: &Path, args: &[&str]) -> Option<i32> {
    let cmd = Cmd::new(home.join(STAGED))
        .arg("saves")
        .args(args)
        .env_remove(GAME_ENV)
        .timeout(Duration::MAX)
        .max_output(KEPT);
    let outcome = ctx.run.run_lines(&cmd, &mut |stream, line| {
        let _ = match stream {
            Stream::Out => write_line(&mut std::io::stdout().lock(), line),
            Stream::Err => write_line(&mut std::io::stderr().lock(), line),
        };
    });
    match outcome {
        Outcome::Ran { status, .. } => Some(status),
        Outcome::NotFound => {
            super::say(&format!(
                "the save engine {} is missing; saves are not synced",
                home.join(STAGED).display()
            ));
            None
        }
        Outcome::NoAnswer => {
            super::say(&format!("the save engine did not start: {}", cmd.display()));
            None
        }
    }
}

fn write_line(out: &mut dyn Write, line: &[u8]) -> std::io::Result<()> {
    out.write_all(line)?;
    out.write_all(b"\n")?;
    out.flush()
}

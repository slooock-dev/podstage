//! The roles of the binary inside a session: `game-run` (the stubs call
//! it), `saves` (the runner, and the host through `podman exec`),
//! `healthcheck` (the image's healthcheck mode), `perf-probe` (the image's
//! `mangoapp`) and `launch-when-ready` (started by the session's app
//! command). Each hands what `main` read of the
//! environment to its core call and exits with its status.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use podstage_core::error::Result;
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::runner::launch::{self, Queued};
use podstage_core::runner::{self, Inside, SavesRun, perf};
use podstage_core::saves::{reconcile, watch};
use podstage_proto::GameId;

/// The name of the game runner's role. Its arguments are taken as given,
/// before clap parses: clap drops a leading `--`, and the runner tells
/// Steam's launch chain by it.
pub const GAME_RUN: &str = "game-run";

/// The save engine's runs on one vault.
#[derive(Subcommand)]
pub enum Saves {
    /// Game start: syncs every pair, then sets the running marker.
    Pre {
        vault: PathBuf,
        /// The runner's pid.
        #[arg(long)]
        pid: u32,
        /// The game the marker names.
        #[arg(long)]
        game: String,
    },
    /// Game end: syncs every pair and removes the running marker.
    Post { vault: PathBuf },
    /// Settles the open conflicts, keeping one side.
    Resolve {
        vault: PathBuf,
        #[arg(value_parser = ["host", "sandbox"])]
        keep: String,
    },
    /// Puts a snapshot back.
    Restore { vault: PathBuf, snapshot: String },
    /// The game-end watcher over the vaults the host bound
    /// (`PS_SAVES_VAULT`), every 5 s; never returns.
    Watch,
    /// One reconcile pass over `roots` (`:`-joined), each a bound vault or
    /// a vault below one.
    Reconcile {
        roots: String,
        /// The pass at the session stop: ends the running games first.
        #[arg(long = "final")]
        last: bool,
        /// Vaults (`,`-joined) to leave out.
        #[arg(long)]
        skip: Option<String>,
    },
    /// The sync ahead of the game end for the vaults `roots` (`:`-joined)
    /// of games that left a process behind.
    Interim { roots: String },
}

/// `podstage game-run <id> [-- <chain>... | <argument>...]`: `args` are the
/// arguments after `game-run`.
pub fn game_run(paths: Result<Paths>, inside: &Inside, args: &[OsString]) -> ExitCode {
    let mut text = Vec::with_capacity(args.len());
    for arg in args {
        match arg.to_str() {
            Some(a) => text.push(a.to_owned()),
            None => {
                eprintln!(
                    "podstage: an argument is no UTF-8 text: {}",
                    arg.to_string_lossy()
                );
                return status(runner::NOT_STARTABLE);
            }
        }
    }
    let Some((id, tail)) = text.split_first() else {
        eprintln!(
            "podstage: usage: podstage game-run <game id> [-- <launch chain>... | <argument>...]"
        );
        return status(runner::NOT_STARTABLE);
    };
    let Ok(id) = GameId::parse(id) else {
        eprintln!("podstage: no such game: {id}");
        return status(runner::NOT_STARTABLE);
    };
    // The game's orphans stay below the runner, reaped once they end: a
    // process whose save marker cannot be read counts for the game only
    // in its tree (`saves::liveness::Root`).
    if let Err(e) = podstage_core::sys::adopt_orphans() {
        eprintln!("podstage: not a child subreaper, the game's orphans go to init: {e}");
    }
    match paths {
        Ok(paths) => status(runner::run(&Ctx::system(paths), inside, &id, tail)),
        Err(e) => {
            eprintln!("podstage: {}", e.detail);
            status(runner::NOT_STARTABLE)
        }
    }
}

/// `podstage saves <pre|post|resolve|restore|watch|reconcile|interim> ...`. The
/// watcher's vaults and the anchor of the other two are `inside.vaults`, which
/// the host set; never a file the session can write.
pub fn saves(paths: Result<Paths>, inside: &Inside, cmd: Saves) -> ExitCode {
    let paths = match paths {
        Ok(paths) => paths,
        Err(e) => {
            eprintln!("podstage: {}", e.detail);
            return status(runner::FAILED);
        }
    };
    let ctx = Ctx::system(paths);
    let run = match cmd {
        Saves::Watch => watch::run(&ctx, &inside.vaults),
        Saves::Reconcile { roots, last, skip } => {
            let skip: Vec<PathBuf> = skip
                .unwrap_or_default()
                .split(',')
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .collect();
            let roots = watch::roots(&roots);
            return said(
                "reconcile",
                reconcile::inside(&ctx, &inside.vaults, &roots, &skip, last),
            );
        }
        Saves::Interim { roots } => {
            return said(
                "interim",
                runner::interim(&ctx, inside, &watch::roots(&roots)),
            );
        }
        Saves::Pre { vault, pid, game } => SavesRun::Pre { vault, pid, game },
        Saves::Post { vault } => SavesRun::Post { vault },
        Saves::Resolve { vault, keep } => SavesRun::Resolve { vault, keep },
        Saves::Restore { vault, snapshot } => SavesRun::Restore { vault, snapshot },
    };
    status(runner::saves(&ctx, &run))
}

/// Prints the lines of a `saves <role>` the host runs. The log lines are in
/// the vault's `log.txt` too; a final pass's first line is its vault results.
fn said(role: &str, ran: Result<Vec<String>>) -> ExitCode {
    match ran {
        Ok(lines) => {
            let mut out = std::io::stdout().lock();
            for line in lines {
                let _ = writeln!(out, "{line}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("podstage saves {role}: {}", e.detail);
            status(runner::FAILED)
        }
    }
}

/// `podstage healthcheck`.
pub fn healthcheck(paths: Result<Paths>, inside: &Inside) -> ExitCode {
    match paths {
        Ok(paths) => status(runner::healthcheck(&Ctx::system(paths), inside)),
        Err(e) => {
            eprintln!("podstage: {}", e.detail);
            status(runner::FAILED)
        }
    }
}

/// `podstage perf-probe`.
pub fn perf_probe(paths: Result<Paths>, share: &Path) -> ExitCode {
    match paths {
        Ok(paths) => status(perf::run(&Ctx::system(paths), share)),
        Err(e) => {
            eprintln!("podstage: {}", e.detail);
            status(runner::FAILED)
        }
    }
}

/// `podstage launch-when-ready <id>`.
pub fn launch_when_ready(
    paths: Result<Paths>,
    at: &Queued,
    id: &str,
    report_end: bool,
) -> ExitCode {
    match paths {
        Ok(paths) => status(launch::run(&Ctx::system(paths), at, id, report_end)),
        Err(e) => {
            eprintln!("podstage: {}", e.detail);
            status(runner::FAILED)
        }
    }
}

/// A role's exit status; one outside 0 to 255 cannot come from a process
/// and exits 1.
fn status(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

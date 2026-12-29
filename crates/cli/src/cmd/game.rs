//! `podstage game`: the global list of non-Steam games, where each one
//! appears, adding by hand or from a source, edits, prefix switches, their
//! backups, own copies and the scan folders.

mod add;
mod edit;
mod files;
mod list;
mod source;
mod stop;

use std::process::ExitCode;

use clap::{ArgAction, Subcommand};
use podstage_core::config::{self, Config};
use podstage_core::error::Error;
use podstage_core::games::model::Roots;
use podstage_core::ops::games;
use podstage_core::run::{Caller, Ctx};
use podstage_core::sources;
use podstage_proto::api::Game;
use podstage_proto::{Code, GameId, Sid};

use super::Env;
use super::saves::SavesArgs;
pub use stop::{Done, Stop, size, when};

/// The line every write ends with.
const APPLIED: &str = "Applied at the next session start.";

/// The arguments of `game`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// The games, where they appear and their state.
    List {
        /// Only the games this sandbox shows.
        sandbox: Option<String>,
        /// Every field as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Data of removed games that a new game can take over.
    Leftover,
    /// Add a game by hand, or from a source (--from).
    Add(Box<add::AddArgs>),
    /// Change a game; the sandbox before it names where the per-sandbox
    /// flags act.
    Edit(Box<edit::EditArgs>),
    /// Hide a game in a sandbox.
    Hide { sandbox: String, game: String },
    /// Show a hidden game in a sandbox again.
    Show { sandbox: String, game: String },
    /// Remove a game from every sandbox.
    Remove {
        #[arg(required = true, num_args = 1..=2, value_name = "[S] GAME")]
        words: Vec<String>,
        /// Also delete its shared prefix and save vault.
        #[arg(long)]
        delete_prefix: bool,
        /// Remove a game that appears in two or more sandboxes.
        #[arg(long)]
        yes: bool,
    },
    /// Copy the desktop's prefix as the game's shared one, for a game that
    /// runs in the desktop's prefix.
    Detach { game: String },
    /// Read the game's source record again; print what differs.
    UpdateFromSource {
        game: String,
        /// Write the changes.
        #[arg(long)]
        apply: bool,
        /// Switch the overlay sandboxes showing it to library_rw when the
        /// update needs it.
        #[arg(long)]
        library_rw: bool,
    },
    /// The folders prefix switches left: list with sizes, or delete N.
    Backups {
        game: String,
        #[arg(value_name = "[delete N]")]
        words: Vec<String>,
        /// Delete N without asking.
        #[arg(long)]
        yes: bool,
    },
    /// A game's own copies in a sandbox: list, path N (the copy's path,
    /// made if missing), reset N (copy the desktop file over it).
    Own {
        #[arg(required = true, value_name = "[S] GAME [list|path N|reset N]")]
        words: Vec<String>,
    },
    /// Save sync of a game: status, resolve, restore, sync, scan.
    Saves(SavesArgs),
    /// The folders the scan looks through.
    #[command(subcommand)]
    Dirs(Dirs),
}

#[derive(Subcommand)]
pub enum Dirs {
    List,
    Add { dir: String },
    Remove { dir: String },
}

/// The flags of an entry, on add and edit.
#[derive(clap::Args, Default)]
pub struct Entry {
    /// Tile name in Big Picture.
    #[arg(long)]
    pub name: Option<String>,
    /// The exe (proton, umu) or program (native).
    #[arg(long)]
    pub target: Option<String>,
    #[arg(long, value_parser = ["proton", "native", "umu"])]
    pub kind: Option<String>,
    /// Arguments, one shell-quoted string.
    #[arg(long, allow_hyphen_values = true)]
    pub args: Option<String>,
    #[arg(long)]
    pub workdir: Option<String>,
    #[arg(long, value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    #[arg(long, value_name = "KEY")]
    pub unset_env: Vec<String>,
    /// proton, umu: the Proton to run with.
    #[arg(long)]
    pub compat_tool: Option<String>,
    /// Shared prefix: run without a pinned Proton.
    #[arg(long, overrides_with = "no_proton_drift_ok", action = ArgAction::SetTrue)]
    pub proton_drift_ok: bool,
    #[arg(long, overrides_with = "proton_drift_ok", action = ArgAction::SetTrue)]
    pub no_proton_drift_ok: bool,
    /// umu: the WINEPREFIX on the host, used in place.
    #[arg(long, value_name = "PATH")]
    pub umu_prefix: Option<String>,
    /// Extra folder in the session.
    #[arg(long, value_name = "PATH[:rw]")]
    pub mount: Vec<String>,
    #[arg(long, value_name = "PATH[:rw]")]
    pub unmount: Vec<String>,
    /// Save folder synced with the host.
    #[arg(long, value_name = "HOST[=SANDBOX]")]
    pub save: Vec<String>,
    /// Sync the save folders.
    #[arg(long, overrides_with = "no_save_sync", action = ArgAction::SetTrue)]
    pub save_sync: bool,
    #[arg(long, overrides_with = "save_sync", action = ArgAction::SetTrue)]
    pub no_save_sync: bool,
    /// Picture for SLOT: grid, wide, hero, logo or icon; an empty PATH
    /// removes it.
    #[arg(long, value_name = "SLOT=PATH")]
    pub art: Vec<String>,
    /// Refuse the session start while a desktop process command line
    /// matches.
    #[arg(long, value_name = "REGEX", allow_hyphen_values = true)]
    pub host_lock: Option<String>,
    /// Start this game with the sandbox's session.
    #[arg(long, overrides_with = "no_autostart", action = ArgAction::SetTrue)]
    pub autostart: bool,
    #[arg(long, overrides_with = "autostart", action = ArgAction::SetTrue)]
    pub no_autostart: bool,
    /// Switch the overlay sandboxes showing it to library_rw when the game
    /// shares the desktop's official Proton prefix.
    #[arg(long)]
    pub library_rw: bool,
}

impl Entry {
    pub fn autostart(&self) -> Option<bool> {
        tri(self.autostart, self.no_autostart)
    }

    pub fn save_sync(&self) -> Option<bool> {
        tri(self.save_sync, self.no_save_sync)
    }

    pub fn proton_drift_ok(&self) -> Option<bool> {
        tri(self.proton_drift_ok, self.no_proton_drift_ok)
    }
}

pub fn tri(yes: bool, no: bool) -> Option<bool> {
    yes.then_some(true).or(no.then_some(false))
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    stop::exit(command(&env.ctx, args.cmd))
}

fn command(ctx: &Ctx, cmd: Cmd) -> Done {
    match cmd {
        Cmd::List { sandbox, json } => list::list(ctx, sandbox.as_deref(), json),
        Cmd::Leftover => list::leftover(ctx),
        Cmd::Add(args) => add::add(ctx, &args),
        Cmd::Edit(args) => edit::edit(ctx, &args),
        Cmd::Hide { sandbox, game } => edit::membership(ctx, &sandbox, &game, false),
        Cmd::Show { sandbox, game } => edit::membership(ctx, &sandbox, &game, true),
        Cmd::Remove {
            words,
            delete_prefix,
            yes,
        } => edit::remove(ctx, &words, delete_prefix, yes),
        Cmd::Detach { game } => edit::detach(ctx, &game),
        Cmd::UpdateFromSource {
            game,
            apply,
            library_rw,
        } => edit::update_from_source(ctx, &game, apply, library_rw),
        Cmd::Backups { game, words, yes } => files::backups(ctx, &game, &words, yes),
        Cmd::Own { words } => files::own(ctx, &words),
        Cmd::Saves(args) => super::saves::run(ctx, &args),
        Cmd::Dirs(cmd) => files::dirs(ctx, &cmd),
    }
}

/// `text` as a sandbox name; `not_found` for one that cannot be.
pub fn sandbox_id(text: &str) -> Result<Sid, Stop> {
    Sid::parse(text).map_err(|_| no_sandbox(text))
}

fn no_sandbox(name: &str) -> Stop {
    Stop::Core(Error::new(Code::NotFound, format!("no sandbox {name}")))
}

/// The sandbox `name` of the config.
pub fn sandbox_of(cfg: &Config, name: &str) -> Result<Sid, Stop> {
    let sid = sandbox_id(name)?;
    if cfg.sandboxes.iter().any(|s| s.name == sid) {
        Ok(sid)
    } else {
        Err(no_sandbox(name))
    }
}

pub fn game_id(text: &str) -> Result<GameId, Stop> {
    GameId::parse(text)
        .map_err(|_| Stop::Core(Error::new(Code::NotFound, format!("no game {text}"))))
}

/// The game `[S] GAME` names, the sandbox (if named) existing.
pub fn address(ctx: &Ctx, cfg: &Config, sandbox: Option<&str>, game: &str) -> Result<Game, Stop> {
    if let Some(name) = sandbox {
        sandbox_of(cfg, name)?;
    }
    Ok(games::get(ctx, Caller::Local, &game_id(game)?)?)
}

/// The words `[S] GAME`.
pub fn split(words: &[String]) -> (Option<&str>, &str) {
    match words {
        [sandbox, game] => (Some(sandbox), game),
        [game] => (None, game),
        _ => (None, ""),
    }
}

/// True when `[S] GAME word` was meant as `GAME word` with a word that is
/// no action: the first word names a game and no sandbox.
pub fn mistyped_action(cfg: &Config, sandbox: Option<&str>) -> bool {
    sandbox.is_some_and(|s| {
        !cfg.sandboxes.iter().any(|c| c.name.as_str() == s)
            && cfg.games.iter().any(|g| g.id.as_str() == s)
    })
}

pub fn roots(ctx: &Ctx) -> Roots {
    Roots::resolve(&ctx.paths)
}

pub fn load(ctx: &Ctx) -> Result<Config, Stop> {
    Ok(config::load(ctx)?)
}

/// The names of the registered sources, for `--from`.
pub fn source_names() -> Vec<&'static str> {
    sources::registry().iter().map(|s| s.name).collect()
}

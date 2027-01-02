//! `podstage game saves [[S] <game> [status|resolve|restore|sync|scan]]`;
//! without a game the list of every game that syncs saves.
//! The in-session `podstage saves` is another command (`insession`).

use clap::Args;
use podstage_core::config::Config;
use podstage_core::games::model::add_pair;
use podstage_core::ops::saves::Through;
use podstage_core::ops::{games, saves};
use podstage_core::run::{Caller, Ctx};
use podstage_proto::Sid;
use podstage_proto::api::{
    Confirm, Game, GamePatch, SaveAction, SaveCandidatesRequest, SaveCommand, SavePair, SaveScope,
    SaveState, SaveStatus, VaultStatus,
};

use super::game::{self, Done, Stop, size, when};

#[derive(Args)]
pub struct SavesArgs {
    /// Without a game: every game that syncs saves.
    #[arg(value_name = "[S] GAME [ACTION [SNAPSHOT]]")]
    words: Vec<String>,
    /// resolve: the side that wins (sandbox: podstage's prefix for a shared
    /// game).
    #[arg(long, value_parser = ["host", "sandbox"])]
    keep: Option<String>,
    /// scan: a host Wine prefix instead of the game's own.
    #[arg(long, value_name = "PFX")]
    prefix: Option<String>,
    /// scan: add folder N as a save pair.
    #[arg(long, value_name = "N")]
    pick: Option<usize>,
    /// scan --pick: the folder on the desktop.
    #[arg(long, value_name = "DIR")]
    host: Option<String>,
}

const USAGE: &str = "usage: podstage game saves [[S] <game> \
                     [status|resolve --keep host|sandbox|restore SNAPSHOT|sync|scan]]";

const ACTIONS: [&str; 4] = ["status", "resolve", "sync", "scan"];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Action<'a> {
    Status,
    Resolve,
    Restore(&'a str),
    Sync,
    Scan,
}

impl Action<'_> {
    fn word(self) -> &'static str {
        match self {
            Action::Status => "status",
            Action::Resolve => "resolve",
            Action::Restore(_) => "restore",
            Action::Sync => "sync",
            Action::Scan => "scan",
        }
    }
}

/// `[S] <game> [status|resolve|sync|scan|restore SNAPSHOT]`; an action word
/// is read as the action, never as a game id.
fn words(words: &[String]) -> Result<(Option<&str>, &str, Action<'_>), Stop> {
    let usage = || Stop::Usage(USAGE.to_owned());
    let mut rest: Vec<&str> = words.iter().map(String::as_str).collect();
    let mut action = Action::Status;
    if rest.len() >= 3 && rest[rest.len() - 2] == "restore" {
        action = Action::Restore(rest[rest.len() - 1]);
        rest.truncate(rest.len() - 2);
    } else if rest.len() >= 2 && ACTIONS.contains(&rest[rest.len() - 1]) {
        action = match rest.pop() {
            Some("resolve") => Action::Resolve,
            Some("sync") => Action::Sync,
            Some("scan") => Action::Scan,
            _ => Action::Status,
        };
    }
    if rest
        .last()
        .is_none_or(|w| ACTIONS.contains(w) || *w == "restore")
    {
        return Err(usage());
    }
    match rest.as_slice() {
        [game] => Ok((None, game, action)),
        [sandbox, game] => Ok((Some(sandbox), game, action)),
        _ => Err(usage()),
    }
}

pub fn run(ctx: &Ctx, args: &SavesArgs) -> Done {
    let asked = match args.words.is_empty() {
        true => None,
        false => Some(words(&args.words)?),
    };
    let word = asked.map_or("the list of all games", |(_, _, action)| action.word());
    let stray: Vec<&str> = [
        ("--keep", args.keep.is_some(), "resolve"),
        ("--prefix", args.prefix.is_some(), "scan"),
        ("--pick", args.pick.is_some(), "scan"),
        ("--host", args.host.is_some(), "scan"),
    ]
    .into_iter()
    .filter(|(_, given, owner)| *given && word != *owner)
    .map(|(flag, _, _)| flag)
    .collect();
    if !stray.is_empty() {
        return Err(Stop::Usage(format!(
            "{} does not apply to {}",
            stray.join(", "),
            word
        )));
    }
    let Some((sandbox, game, action)) = asked else {
        return list(ctx);
    };
    if action == Action::Resolve && args.keep.is_none() {
        return Err(Stop::Usage("resolve needs --keep host|sandbox".to_owned()));
    }
    let cfg = game::load(ctx)?;
    if game::mistyped_action(&cfg, sandbox) {
        return Err(Stop::Usage(format!("'{game}' is no action: {USAGE}")));
    }
    let found = game::address(ctx, &cfg, sandbox, game)?;
    let sid = through(ctx, &cfg, sandbox, &found, action)?;
    match action {
        Action::Status => status(ctx, &sid, &found),
        Action::Scan => scan(ctx, &sid, &found, args),
        Action::Resolve => command(ctx, &sid, &found, SaveAction::Resolve, args.keep.clone()),
        Action::Restore(name) => command(
            ctx,
            &sid,
            &found,
            SaveAction::Restore,
            Some(name.to_owned()),
        ),
        Action::Sync => command(ctx, &sid, &found, SaveAction::Sync, None),
    }
}

fn list(ctx: &Ctx) -> Done {
    let saves = saves::list(ctx, Caller::Local)?.saves;
    if saves.is_empty() {
        println!("No game syncs saves.");
    }
    for s in saves {
        let place = match &s.sandbox {
            Some(sid) => format!("in '{sid}'"),
            None => "shared by every sandbox".to_owned(),
        };
        println!(
            "{} ({}) {place}: {}, last sync {}, snapshots: {}",
            s.name,
            s.game,
            match s.state {
                SaveState::Locked => "locked by the desktop's game",
                state => state.as_str(),
            },
            when(s.last_sync),
            s.snapshots
        );
    }
    Ok(())
}

/// The sandbox the call goes through: the named one, else
/// [`saves::through`].
fn through(
    ctx: &Ctx,
    cfg: &Config,
    sandbox: Option<&str>,
    game: &Game,
    action: Action<'_>,
) -> Result<Sid, Stop> {
    if let Some(name) = sandbox {
        return game::sandbox_of(cfg, name);
    }
    match saves::through(ctx, Caller::Local, &game.id)? {
        Through::Sandbox(sid) => Ok(sid),
        Through::PerSandbox => Err(Stop::Usage(format!(
            "{} keeps its saves per sandbox: podstage game saves <sandbox> {} {}",
            game.id,
            game.id,
            action.word()
        ))),
    }
}

fn command(ctx: &Ctx, sid: &Sid, game: &Game, action: SaveAction, arg: Option<String>) -> Done {
    let req = SaveCommand { action, arg };
    let out = saves::command(ctx, Caller::Local, sid, &game.id, req)?;
    if !out.message.is_empty() {
        println!("{}", out.message);
    }
    Ok(())
}

fn status(ctx: &Ctx, sid: &Sid, game: &Game) -> Done {
    let out: SaveStatus = saves::status(ctx, Caller::Local, sid, &game.id)?;
    let shared = out.scope == SaveScope::Shared;
    let head = if shared {
        format!("{} ({}), shared by every sandbox", game.name, game.id)
    } else {
        format!("{} ({}) in '{sid}'", game.name, game.id)
    };
    println!(
        "{head}: {}, last sync {}",
        out.status.as_str(),
        when(out.last_sync)
    );
    let side = if shared { "podstage" } else { "sandbox" };
    if let Some(keep) = out.pending_resolution {
        println!(
            "  pending: keep {}, applies at the next session start",
            keep.as_str()
        );
    }
    if let Some(run) = &out.running {
        println!("  running in the session since {}", when(Some(run.since)));
    }
    if out.pairs.is_empty() {
        println!("  no save folders configured");
    } else if !out.save_sync {
        println!("  save sync is off: the pairs are kept, nothing syncs");
    }
    for (i, pair) in out.pairs.iter().enumerate() {
        let folder = if pair.sandbox.is_empty() {
            &pair.default
        } else {
            &pair.sandbox
        };
        println!(
            "  {}: {} -> {folder}  [{}]",
            i + 1,
            pair.host,
            pair.status.as_str()
        );
        if !pair.reason.is_empty() {
            println!("     {}", pair.reason);
        }
        let conflict = out
            .conflicts
            .iter()
            .find(|c| usize::try_from(c.pair).is_ok_and(|n| n == i));
        if let Some(c) = conflict {
            println!(
                "     host {}, {side} {}",
                when(c.host_mtime),
                when(c.sandbox_mtime)
            );
        }
    }
    for problem in &out.problems {
        println!("  problem: {problem}");
    }
    if !out.snapshots.is_empty() {
        println!("  snapshots (newest last):");
        for snapshot in out.snapshots.iter().rev() {
            println!("    {}", snapshot.name);
        }
    }
    if out.status == VaultStatus::Conflict && out.pending_resolution.is_none() {
        let address = if shared {
            game.id.to_string()
        } else {
            format!("{sid} {}", game.id)
        };
        let note = if shared {
            "  (sandbox: podstage's prefix)"
        } else {
            ""
        };
        println!("Resolve: podstage game saves {address} resolve --keep host|sandbox{note}");
    }
    Ok(())
}

fn scan(ctx: &Ctx, sid: &Sid, game: &Game, args: &SavesArgs) -> Done {
    let req = SaveCandidatesRequest {
        prefix: args.prefix.clone(),
    };
    let found = saves::candidates(ctx, &Caller::Local, sid, &game.id, &req)?.candidates;
    let Some(pick) = args.pick else {
        if found.is_empty() {
            let none = if args.prefix.is_some() {
                ""
            } else {
                " (no prefix yet: the first start makes it)"
            };
            println!("No folder with files in the prefix's user folders{none}.");
        }
        for (i, c) in found.iter().enumerate() {
            println!(
                "  {}: {}  {} files, {}, newest {}  [{}]",
                i + 1,
                c.rel,
                c.files,
                size(c.size),
                when(c.newest),
                c.shown
            );
        }
        return Ok(());
    };
    let chosen = pick
        .checked_sub(1)
        .and_then(|i| found.get(i))
        .ok_or_else(|| Stop::No(format!("no save folder {pick} in the scan")))?;
    let Some(host) = args.host.clone().or_else(|| chosen.host.clone()) else {
        return Err(Stop::Usage(format!(
            "{} lies in the game's own prefix: name its folder on the desktop with --host DIR",
            chosen.rel
        )));
    };
    let mut pairs = game.saves.clone();
    add_pair(
        &game::roots(ctx),
        &mut pairs,
        SavePair {
            host: host.clone(),
            sandbox: chosen.sandbox.clone(),
        },
    );
    let patch = GamePatch {
        saves: Some(pairs),
        confirm: Some(vec![Confirm::NewShortcutId.as_str().to_owned()]),
        ..GamePatch::default()
    };
    games::save(ctx, Caller::Local, &game.id, patch)?;
    println!(
        "Added {host} -> {}; applied at the next session start.",
        chosen.sandbox
    );
    Ok(())
}

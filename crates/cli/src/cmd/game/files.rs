//! `game backups`, `own` and `dirs`.

use std::io::IsTerminal;
use std::path::Path;

use podstage_core::ops::settings;
use podstage_core::ops::{game_files, games};
use podstage_core::run::{Caller, Ctx};
use podstage_core::saves::candidates::home_relative;
use podstage_proto::Sid;
use podstage_proto::api::{BackupDelete, BackupQuery, OwnPath};

use crate::cmd::ask;

use super::{Dirs, address, game_id, load, mistyped_action, roots, sandbox_of};
use super::{Done, Stop, size};

const BACKUPS_USAGE: &str = "usage: podstage game backups GAME [delete N [--yes]]";

pub fn backups(ctx: &Ctx, game: &str, words: &[String], yes: bool) -> Done {
    let index = match words {
        [] => None,
        [word, n] if word == "delete" => Some(
            n.parse::<u32>()
                .map_err(|_| Stop::Usage(BACKUPS_USAGE.to_owned()))?,
        ),
        _ => return Err(Stop::Usage(BACKUPS_USAGE.to_owned())),
    };
    if yes && index.is_none() {
        return Err(Stop::Usage("--yes goes with delete N".to_owned()));
    }
    let id = game_id(game)?;
    let query = BackupQuery {
        measure: index.is_none(),
    };
    let list = games::backups(ctx, Caller::Local, &id, query)?;
    let Some(index) = index else {
        if list.backups.is_empty() {
            println!("No backups of '{id}'.");
        }
        for b in &list.backups {
            let size = b.size.map_or_else(|| "?".to_owned(), size);
            let place = b
                .sandbox
                .as_ref()
                .map_or_else(String::new, |s| format!("  [{s}]"));
            println!("  {}: {}  {size}  {}{place}", b.index, b.path, b.why);
        }
        return Ok(());
    };
    let found = list
        .backups
        .iter()
        .find(|b| b.index == index)
        .ok_or_else(|| Stop::No(format!("no backup {index} of '{id}'")))?;
    if !yes {
        confirm_delete(&found.path)?;
    }
    // The path listed travels with the delete: a list that shifted in
    // between deletes nothing.
    let req = BackupDelete {
        path: found.path.clone(),
    };
    let gone = games::delete_backup(ctx, Caller::Local, &id, index, req)?;
    println!("Deleted {}.", gone.path);
    Ok(())
}

/// Asks for the folder's name on a terminal; a pipe needs `--yes`.
fn confirm_delete(path: &str) -> Done {
    if !std::io::stdin().is_terminal() {
        return Err(Stop::Usage(
            "deleting a backup needs --yes (no terminal to ask on)".to_owned(),
        ));
    }
    let name = Path::new(path)
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned());
    let answer = ask(&format!(
        "Delete {path}? Type the folder name ({name}) to confirm: "
    ));
    if answer != name {
        return Err(Stop::No("aborted".to_owned()));
    }
    Ok(())
}

const OWN_USAGE: &str = "usage: podstage game own [S] <game> [list|path N|reset N]";

#[derive(Debug, Clone, Copy, PartialEq)]
enum OwnAction {
    List,
    Path,
    Reset,
}

/// `[S] <game> [list|path N|reset N]`.
fn own_words(words: &[String]) -> Result<(Option<&str>, &str, OwnAction, usize), Stop> {
    let usage = || Stop::Usage(OWN_USAGE.to_owned());
    let mut rest: Vec<&str> = words.iter().map(String::as_str).collect();
    let (mut action, mut nr) = (OwnAction::List, 0);
    if rest.len() >= 3 && ["path", "reset"].contains(&rest[rest.len() - 2]) {
        action = if rest[rest.len() - 2] == "path" {
            OwnAction::Path
        } else {
            OwnAction::Reset
        };
        nr = rest[rest.len() - 1].parse().map_err(|_| {
            Stop::Usage(format!(
                "{} needs a number: {OWN_USAGE}",
                rest[rest.len() - 2]
            ))
        })?;
        rest.truncate(rest.len() - 2);
    } else if rest.len() >= 2 && rest[rest.len() - 1] == "list" {
        rest.pop();
    }
    if rest
        .last()
        .is_none_or(|w| ["list", "path", "reset"].contains(w))
    {
        return Err(usage());
    }
    match rest.as_slice() {
        [game] => Ok((None, game, action, nr)),
        [sandbox, game] => Ok((Some(sandbox), game, action, nr)),
        _ => Err(usage()),
    }
}

pub fn own(ctx: &Ctx, words: &[String]) -> Done {
    let (sandbox, game, action, nr) = own_words(words)?;
    let cfg = load(ctx)?;
    if mistyped_action(&cfg, sandbox) {
        return Err(Stop::Usage(format!("'{game}' is no action: {OWN_USAGE}")));
    }
    // Own copies are per sandbox: with two, the one meant is not known.
    let sid: Sid = match (sandbox, cfg.sandboxes.as_slice()) {
        (Some(name), _) => sandbox_of(&cfg, name)?,
        (None, [only]) => only.name.clone(),
        _ => {
            return Err(Stop::Usage(format!(
                "own copies are per sandbox: podstage game own <sandbox> {game}"
            )));
        }
    };
    let found = address(ctx, &cfg, Some(sid.as_str()), game)?;
    let files = game_files::own_list(ctx, Caller::Local, &sid, &found.id)?;
    if action == OwnAction::List {
        let roots = roots(ctx);
        if files.is_empty() {
            println!("No own files in '{}'.", found.id);
        }
        for (i, f) in files.iter().enumerate() {
            let mut state = if f.copied {
                "copied".to_owned()
            } else {
                "not copied yet".to_owned()
            };
            if f.not_regular {
                state.push_str(", a link or a folder on the desktop");
            } else if f.desktop_missing {
                state.push_str(", desktop file missing");
            }
            if let Some(problem) = &f.problem {
                state = format!("{state}: {problem}");
            }
            println!("  {}: {}  [{state}]", i + 1, home_relative(&roots, &f.host));
        }
        return Ok(());
    }
    let file = nr
        .checked_sub(1)
        .and_then(|i| files.get(i))
        .ok_or_else(|| Stop::No(format!("no own file {nr} in '{}'", found.id)))?;
    let req = OwnPath {
        path: file.host.to_string_lossy().into_owned(),
    };
    if action == OwnAction::Path {
        let out = game_files::own_path(ctx, Caller::Local, &sid, &found.id, req)?;
        println!("{}", out.copy);
    } else {
        let out = game_files::own_reset(ctx, Caller::Local, &sid, &found.id, req)?;
        println!(
            "Copied {} over {}; applies at the next session start.",
            out.host, out.copy
        );
    }
    Ok(())
}

pub fn dirs(ctx: &Ctx, cmd: &Dirs) -> Done {
    // A relative path is the caller's: made absolute against its folder.
    let absolute = |dir: &str| -> Result<String, Stop> {
        let path = roots(ctx).expand(dir)?;
        let path = std::path::absolute(&path).map_err(|e| Stop::No(format!("{dir}: {e}")))?;
        Ok(path.to_string_lossy().into_owned())
    };
    match cmd {
        Dirs::List => {
            for d in settings::get(ctx, Caller::Local)?.app.game_dirs {
                println!("  {d}");
            }
        }
        Dirs::Add { dir } => {
            settings::add_game_dir(ctx, Caller::Local, &absolute(dir)?)?;
            println!("Added {dir} to the scanned folders.");
        }
        Dirs::Remove { dir } => {
            settings::remove_game_dir(ctx, Caller::Local, &absolute(dir)?)?;
            println!("Removed {dir} from the scanned folders.");
        }
    }
    Ok(())
}

//! `game list` and `game leftover`.

use podstage_core::games::places::KeptLibraries;
use podstage_core::ops::games;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::{EntryStatus, Game, GameList, GameStatus, PrefixMode};

use super::{Done, Stop, size};
use super::{load, sandbox_of};

pub fn list(ctx: &Ctx, sandbox: Option<&str>, json: bool) -> Done {
    let cfg = load(ctx)?;
    let only = sandbox.map(|s| sandbox_of(&cfg, s)).transpose()?;
    let mut list = games::list(ctx, Caller::Local)?;
    if let Some(sid) = &only {
        list.games
            .retain(|g| g.appears_in.iter().any(|a| &a.sandbox == sid));
    }
    if json {
        print_json(&list)?;
        return Ok(());
    }
    if list.games.is_empty() {
        match only {
            Some(sid) => println!("No non-Steam games in '{sid}'."),
            None => println!("No non-Steam games."),
        }
        return Ok(());
    }
    // The sandbox column says something only with two or more; with one,
    // STATE carries its marks.
    let many = cfg.sandboxes.len() > 1;
    let mut rows = vec![header(many)];
    // One host library scan for every game's status.
    let scan = KeptLibraries::for_call();
    for game in &list.games {
        let status = games::status_with(ctx, Caller::Local, &game.id, &scan);
        let status = status.inspect_err(|e| eprintln!("{}: {}", game.id, e.detail));
        let mut row = vec![
            game.id.to_string(),
            game.name.clone(),
            game.kind.as_str().to_owned(),
            match game.prefix_mode {
                PrefixMode::None => "-".to_owned(),
                mode => mode.as_str().to_owned(),
            },
        ];
        if many {
            row.push(appears(game));
        }
        row.push(state(game, status.as_ref().ok(), !many));
        rows.push(row);
    }
    print_table(&rows);
    Ok(())
}

fn print_json(list: &GameList) -> Done {
    let text = serde_json::to_string_pretty(list)
        .map_err(|e| Stop::No(format!("cannot write the list as JSON: {e}")))?;
    println!("{text}");
    Ok(())
}

fn header(many: bool) -> Vec<String> {
    let mut head = vec!["ID", "NAME", "KIND", "PREFIX"];
    if many {
        head.push("APPEARS IN");
    }
    head.push("STATE");
    head.into_iter().map(str::to_owned).collect()
}

fn print_table(rows: &[Vec<String>]) {
    let columns = rows.first().map_or(0, Vec::len);
    let widths: Vec<usize> = (0..columns)
        .map(|k| rows.iter().map(|r| r[k].chars().count()).max().unwrap_or(0))
        .collect();
    for row in rows {
        let line: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, w)| format!("{cell:w$}"))
            .collect();
        println!("{}", line.join("  ").trim_end());
    }
}

/// The sandboxes showing `game`, each with its marks.
fn appears(game: &Game) -> String {
    let parts: Vec<String> = game
        .appears_in
        .iter()
        .map(|a| {
            let mut text = a.sandbox.to_string();
            if a.status == EntryStatus::PathMissing {
                text.push_str(" (path missing)");
            } else if !a.left_out.is_empty() {
                text.push_str(" (left out)");
            }
            if a.autostart {
                text.push_str(" (autostart)");
            }
            text
        })
        .collect();
    if parts.is_empty() {
        "-".to_owned()
    } else {
        parts.join(", ")
    }
}

/// With one sandbox (`single`) what APPEARS IN would say; always who holds
/// the prefix and a marked Proton change. A status that could not be read
/// is `unknown`, never "not running".
fn state(game: &Game, status: Option<&GameStatus>, single: bool) -> String {
    let mut out = Vec::new();
    if single {
        match game.appears_in.first() {
            None => out.push("hidden".to_owned()),
            Some(a) => {
                if a.autostart {
                    out.push("autostart".to_owned());
                }
                // A missing start file is the first reason of the leave-out:
                // the status says it.
                let gone = a.status == EntryStatus::PathMissing;
                if !a.left_out.is_empty() && !gone {
                    out.push(format!("left out: {}", a.left_out));
                }
                match a.status {
                    EntryStatus::PathMissing => out.push("path missing".to_owned()),
                    EntryStatus::NeedsLogin => out.push("needs login".to_owned()),
                    _ => {}
                }
            }
        }
    }
    let Some(status) = status else {
        out.push("unknown".to_owned());
        return out.join(", ");
    };
    if let Some(lock) = &status.lock {
        match &lock.sandbox {
            Some(sid) => out.push(format!("running in {sid}")),
            None => out.push("running".to_owned()),
        }
    }
    if status.proton_change.is_some() {
        out.push("Proton changed".to_owned());
    }
    out.join(", ")
}

pub fn leftover(ctx: &Ctx) -> Done {
    let list = games::leftover(ctx, Caller::Local)?;
    if list.games.is_empty() {
        println!("No leftover data.");
        return Ok(());
    }
    for game in &list.games {
        let prefix = game.prefix_bytes.map_or_else(|| "-".to_owned(), size);
        println!(
            "  {}  prefix {prefix}, {} vaults, {} snapshots, {} own copies, {} backups",
            game.id, game.vaults, game.snapshots, game.own_files, game.backups
        );
    }
    println!("\nTake one over with: podstage game add --id ID --adopt-data ...");
    Ok(())
}

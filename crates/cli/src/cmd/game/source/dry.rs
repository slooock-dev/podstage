//! The save folders of a Wine-runner row and the dry run of `game add
//! --from`.

use std::path::Path;

use podstage_core::fsx;
use podstage_core::ops::games;
use podstage_core::run::Ctx;
use podstage_proto::api::{GameNew, PrefixMode, SourceRow};
use serde::Serialize;

use super::super::add::AddArgs;
use super::super::{Done, Stop, load};
use super::{mode_of, names};

/// The host folders `--save-pair` names among the row's save folders, each
/// by the path below the Wine user or by the host path, in its `~/`
/// spelling or absolute.
pub(super) fn save_pairs(
    ctx: &Ctx,
    words: &[String],
    row: &SourceRow,
) -> Result<Vec<String>, Stop> {
    let absolute = |host: &str| ctx.paths.expand_home(host).ok();
    words
        .iter()
        .map(|word| {
            let named = |host: &str| {
                host == word
                    || (word.starts_with('/')
                        && absolute(host).is_some_and(|h| h == fsx::fold(Path::new(word))))
            };
            let hits: Vec<&String> = row
                .save_candidates
                .iter()
                .filter(|c| c.rel == *word || c.host.as_deref().is_some_and(named))
                .filter_map(|c| c.host.as_ref())
                .collect();
            match hits.as_slice() {
                [one] => Ok((*one).clone()),
                [] => Err(Stop::No(format!(
                    "no save folder {word:?} for {}; it has: {}",
                    row.name,
                    if row.save_candidates.is_empty() {
                        "none".to_owned()
                    } else {
                        folders(row)
                    }
                ))),
                _ => Err(Stop::No(format!(
                    "several users have {word:?}: name it by its path: {}",
                    hits.iter()
                        .map(|h| h.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))),
            }
        })
        .collect()
}

pub(super) fn folders(row: &SourceRow) -> String {
    row.save_candidates
        .iter()
        .map(|c| c.rel.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Serialize)]
struct Shown<'a> {
    game: [&'a GameNew; 1],
}

/// The entry each picked row would add; nothing is written.
pub(super) fn dry_runs(
    ctx: &Ctx,
    args: &AddArgs,
    picked: &[(usize, &SourceRow)],
    save_pairs: &[String],
) -> Done {
    for (_, row) in picked {
        if !row.blocked.is_empty() {
            if !row.note.is_empty() {
                eprintln!("Note: {}", row.note);
            }
            return Err(Stop::No(format!(
                "Not possible: {}: {}",
                row.name, row.blocked
            )));
        }
        let asked = args.prefix.as_deref().map(mode_of);
        if let Some(mode) = asked
            && !row.prefix_choices.contains(&mode)
        {
            let offered: Vec<&str> = row.prefix_choices.iter().map(|c| c.as_str()).collect();
            return Err(Stop::No(format!(
                "--prefix {} is not offered for {}: {}",
                mode.as_str(),
                row.name,
                offered.join(", ")
            )));
        }
        dry_run(ctx, row, asked.or(row.prefix), args.entry.name.as_deref())?;
        for host in save_pairs {
            println!("Then syncs the save folder {host}.");
        }
    }
    Ok(())
}

fn dry_run(ctx: &Ctx, row: &SourceRow, mode: Option<PrefixMode>, name: Option<&str>) -> Done {
    let mut entry = row.entry.clone();
    if let Some(name) = name {
        name.clone_into(&mut entry.name);
    }
    entry.prefix_mode = mode;
    if mode != Some(PrefixMode::Desktop) {
        entry.prefix_path = None;
    }
    entry.id = Some(games::free_id(ctx, &load(ctx)?, &entry.name)?.to_string());
    let text = toml::to_string(&Shown { game: [&entry] })
        .map_err(|e| Stop::No(format!("cannot print the entry: {e}")))?;
    print!("{text}");
    if !row.note.is_empty() {
        println!("Note: {}", row.note);
    }
    match mode {
        Some(PrefixMode::Desktop) => {
            println!("Adds it in place, on the desktop's prefix.");
            if !row.sandboxes_note.is_empty() {
                println!(
                    "Switches {} to library_rw (--library-rw).",
                    names(&row.sandboxes_note)
                );
            }
        }
        _ if row.prefix_choices.contains(&PrefixMode::Desktop)
            || row
                .notes
                .iter()
                .any(|n| n.key == podstage_core::sources::COPIED) =>
        {
            println!(
                "Adds it, then copies the desktop's prefix to the shared place; the desktop's \
                 folder stays as it is."
            );
            if !row.save_candidates.is_empty() {
                println!(
                    "Save folders found in the desktop's prefix (--save-pair FOLDER syncs one):"
                );
                for c in &row.save_candidates {
                    println!("  {}", c.rel);
                }
            } else if let Some(hint) = &row.save_hint {
                println!(
                    "Save folder found in the desktop's prefix: {hint} (--save-found syncs it)."
                );
            }
        }
        Some(_) => println!("Adds it with an empty shared prefix: it never ran on the desktop."),
        None => println!("Adds it without a prefix."),
    }
    Ok(())
}

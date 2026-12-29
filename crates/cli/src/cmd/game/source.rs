//! `game add --from`: the candidates of a source, the entry one would add,
//! and the batch add.

use std::path::Path;

use podstage_core::ops::{games, settings};
use podstage_core::run::{Caller, Ctx, Progress};
use podstage_proto::Sid;
use podstage_proto::api::{
    BatchAdd, BatchItem, Confirm, NoteCode, PrefixMode, SourceRow, SourceRows, SourceScan,
};

use super::add::AddArgs;
use super::{APPLIED, roots};
use super::{Done, Stop};

mod dry;

use dry::{dry_runs, folders, save_pairs};

/// The entry flags, which a source fills itself.
fn given_entry_flags(args: &AddArgs) -> Vec<&'static str> {
    let e = &args.entry;
    [
        ("--target", e.target.is_some()),
        ("--id", args.id.is_some()),
        ("--adopt-data", args.adopt_data),
        ("--kind", e.kind.is_some()),
        ("--args", e.args.is_some()),
        ("--workdir", e.workdir.is_some()),
        ("--env", !e.env.is_empty()),
        ("--unset-env", !e.unset_env.is_empty()),
        ("--compat-tool", e.compat_tool.is_some()),
        ("--proton-drift-ok", e.proton_drift_ok().is_some()),
        ("--umu-prefix", e.umu_prefix.is_some()),
        ("--appears-in", !args.appears_in.is_empty()),
        ("--mount", !e.mount.is_empty()),
        ("--unmount", !e.unmount.is_empty()),
        ("--save", !e.save.is_empty()),
        ("--save-sync", e.save_sync().is_some()),
        ("--art", !e.art.is_empty()),
        ("--host-lock", e.host_lock.is_some()),
        ("--autostart", e.autostart().is_some()),
    ]
    .into_iter()
    .filter_map(|(flag, given)| given.then_some(flag))
    .collect()
}

pub fn add(ctx: &Ctx, args: &AddArgs, source: &str) -> Done {
    let given = given_entry_flags(args);
    if !given.is_empty() {
        return Err(Stop::Usage(format!(
            "--from adds what the source holds; change {} with podstage game edit afterwards",
            given.join(", ")
        )));
    }
    if !args.save_pair.is_empty() {
        if !matches!(source, "heroic" | "lutris") {
            return Err(Stop::Usage(
                "--save-pair goes with --from heroic or lutris".to_owned(),
            ));
        }
        if args.save_found {
            return Err(Stop::Usage(
                "pass --save-pair or --save-found, not both".to_owned(),
            ));
        }
        if args.prefix.as_deref() == Some("desktop") {
            return Err(Stop::Usage(
                "--save-pair goes with --prefix shared".to_owned(),
            ));
        }
        if args.pick.len() + args.words.len() != 1 {
            return Err(Stop::Usage(
                "--save-pair goes with one candidate (NR or NAME)".to_owned(),
            ));
        }
    }
    if source == "scan" {
        return from_scan(ctx, args);
    }
    if args.words.len() > 1 {
        return Err(Stop::Usage(format!(
            "--from {source} takes one candidate (NR or NAME); several: --pick NR..."
        )));
    }
    if args.save_found && args.prefix.as_deref() == Some("desktop") {
        return Err(save_found_in_place());
    }
    if args.entry.name.is_some() && args.pick.len() + args.words.len() > 1 {
        return Err(Stop::Usage("--name goes with one candidate".to_owned()));
    }
    let rows = games::source_rows(ctx, Caller::Local, source, SourceScan::default())?;
    if args.words.is_empty() && args.pick.is_empty() {
        print_rows(&rows, source);
        return Ok(());
    }
    let picked = picked(args, &rows.rows, source)?;
    let asked = args.prefix.as_deref().map(mode_of);
    if args.save_found
        && picked
            .iter()
            .any(|(_, row)| asked.or(row.prefix) != Some(PrefixMode::Shared))
    {
        return Err(save_found_in_place());
    }
    let save_pairs = match picked.first() {
        Some((_, row)) => save_pairs(ctx, &args.save_pair, row)?,
        None => Vec::new(),
    };
    if args.dry_run {
        return dry_runs(ctx, args, &picked, &save_pairs);
    }
    let items = picked
        .iter()
        .map(|(_, row)| BatchItem {
            source: row.source,
            r#ref: row.r#ref.clone(),
            prefix: asked,
            name: args.entry.name.clone(),
            save: args.save_found,
            save_pairs: save_pairs.clone(),
            id: None,
            adopt_data: false,
        })
        .collect();
    let labels = picked
        .iter()
        .map(|(nr, row)| {
            let name = args.entry.name.clone().unwrap_or_else(|| row.name.clone());
            (*nr, name)
        })
        .collect::<Vec<_>>();
    let single = !args.words.is_empty() && args.pick.is_empty();
    batch(ctx, args, items, &labels, single)
}

fn save_found_in_place() -> Stop {
    Stop::Usage(
        "--save-found goes with --prefix shared: in place the desktop's prefix keeps its saves"
            .to_owned(),
    )
}

fn mode_of(text: &str) -> PrefixMode {
    if text == "desktop" {
        PrefixMode::Desktop
    } else {
        PrefixMode::Shared
    }
}

fn prefix_word(mode: Option<PrefixMode>) -> &'static str {
    match mode {
        Some(PrefixMode::Desktop) => "from the desktop",
        Some(PrefixMode::Shared) => "shared",
        _ => "-",
    }
}

fn print_rows(rows: &SourceRows, source: &str) {
    let list = &rows.rows;
    if list.is_empty() {
        if source == "desktop-steam" {
            println!("No desktop shortcut starts a Windows game.");
        } else {
            println!("No games found in {source}.");
        }
        return;
    }
    let runs = |r: &SourceRow| {
        if r.runs_with.is_empty() {
            "(none)".to_owned()
        } else {
            r.runs_with.clone()
        }
    };
    let target = |r: &SourceRow| r.entry.target.clone();
    let width = |f: &dyn Fn(&SourceRow) -> String| {
        list.iter().map(|r| f(r).chars().count()).max().unwrap_or(0)
    };
    let (a, b, c) = (width(&|r| r.name.clone()), width(&target), width(&runs));
    for (i, row) in list.iter().enumerate() {
        let mut notes = Vec::new();
        if !row.duplicate.is_empty() {
            notes.push("already added".to_owned());
        } else if !row.blocked.is_empty() {
            notes.push(row.blocked.clone());
        } else {
            if row.prefix_choices.is_empty() && !row.note.is_empty() {
                notes.push(row.note.clone());
            }
            for choice in &row.prefix_choices {
                if Some(*choice) != row.prefix {
                    notes.push(format!("(or {})", prefix_word(Some(*choice))));
                }
            }
            if !row.sandboxes_note.is_empty() {
                notes.push(format!(
                    "in place: library_rw in {}",
                    names(&row.sandboxes_note)
                ));
            }
            if !row.save_candidates.is_empty() {
                notes.push(format!("save folders: {}", folders(row)));
            } else if let Some(hint) = &row.save_hint {
                notes.push(format!("save folder found: {hint}"));
            }
        }
        let line = format!(
            "  {:3}  {:a$}  {:b$}  {:c$}  {}  {}",
            i + 1,
            row.name,
            target(row),
            runs(row),
            prefix_word(row.prefix),
            notes.join("  ")
        );
        println!("{}", line.trim_end());
    }
    let pick = if source == "desktop-steam" {
        "<nr>"
    } else {
        "--pick <nr>..."
    };
    println!("\nAdd with: podstage game add --from {source} {pick} [--prefix desktop|shared]");
}

fn names(list: &[Sid]) -> String {
    list.iter().map(Sid::as_str).collect::<Vec<_>>().join(", ")
}

/// The rows `--pick` and the positional word name, with their numbers.
fn picked<'a>(
    args: &AddArgs,
    rows: &'a [SourceRow],
    source: &str,
) -> Result<Vec<(usize, &'a SourceRow)>, Stop> {
    let mut out = numbered(&args.pick, rows)?;
    for word in &args.words {
        let row = pick_row(rows, word, source)?;
        out.push(row);
    }
    Ok(out)
}

fn numbered<'a>(
    numbers: &[usize],
    rows: &'a [SourceRow],
) -> Result<Vec<(usize, &'a SourceRow)>, Stop> {
    numbers
        .iter()
        .map(|&nr| {
            nr.checked_sub(1)
                .and_then(|i| rows.get(i))
                .map(|row| (nr, row))
                .ok_or_else(|| Stop::No(format!("no candidate {nr}")))
        })
        .collect()
}

/// `word` as list number, app id, ref key or name (case ignored).
fn pick_row<'a>(
    rows: &'a [SourceRow],
    word: &str,
    source: &str,
) -> Result<(usize, &'a SourceRow), Stop> {
    let what = if source == "desktop-steam" {
        "desktop shortcut".to_owned()
    } else {
        format!("{source} game")
    };
    let number = word.parse::<usize>().ok();
    if let Some(row) = number
        .and_then(|n| n.checked_sub(1))
        .and_then(|i| rows.get(i))
    {
        return Ok((number.unwrap_or_default(), row));
    }
    let key = word.trim().to_lowercase();
    let hits: Vec<(usize, &SourceRow)> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r.r#ref.key.as_deref() == Some(word)
                || (number.is_none() && r.name.trim().to_lowercase() == key)
        })
        .map(|(i, r)| (i + 1, r))
        .collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => Err(Stop::No(format!(
            "no {what} {word:?}; list them with: podstage game add --from {source}"
        ))),
        many => Err(Stop::No(format!(
            "{} {what}s are named {word:?}: pick one by number",
            many.len()
        ))),
    }
}

fn from_scan(ctx: &Ctx, args: &AddArgs) -> Done {
    for (flag, on) in [
        ("--prefix", args.prefix.is_some()),
        ("--dry-run", args.dry_run),
        ("--name", args.entry.name.is_some()),
        ("--save-found", args.save_found),
    ] {
        if on {
            return Err(Stop::Usage(format!("{flag} does not go with --from scan")));
        }
    }
    if args.words.is_empty() && settings::get(ctx, Caller::Local)?.app.game_dirs.is_empty() {
        return Err(Stop::No(
            "No folders to scan: pass some, or add them with 'podstage game dirs add <dir>'."
                .to_owned(),
        ));
    }
    let dirs = (!args.words.is_empty())
        .then(|| absolute(ctx, &args.words))
        .transpose()?;
    let rows = games::source_rows(ctx, Caller::Local, "scan", SourceScan { dirs })?;
    if args.pick.is_empty() {
        print_scan(&rows.rows, &args.words);
        return Ok(());
    }
    let picked = numbered(&args.pick, &rows.rows)?;
    let items = picked
        .iter()
        .map(|(_, row)| BatchItem {
            source: row.source,
            r#ref: row.r#ref.clone(),
            prefix: row.prefix,
            name: None,
            save: false,
            save_pairs: Vec::new(),
            id: None,
            adopt_data: false,
        })
        .collect();
    let labels: Vec<(usize, String)> = picked
        .iter()
        .map(|(nr, row)| (*nr, row.name.clone()))
        .collect();
    batch(ctx, args, items, &labels, false)
}

fn absolute(ctx: &Ctx, words: &[String]) -> Result<Vec<String>, Stop> {
    let roots = roots(ctx);
    words
        .iter()
        .map(|w| {
            let expanded = roots.expand(w)?;
            let path = std::path::absolute(Path::new(&expanded))
                .map_err(|e| Stop::No(format!("{w}: {e}")))?;
            Ok(path.to_string_lossy().into_owned())
        })
        .collect()
}

fn print_scan(rows: &[SourceRow], words: &[String]) {
    if rows.is_empty() {
        println!("Nothing to start in these folders.");
        return;
    }
    for (i, row) in rows.iter().enumerate() {
        let mut notes = Vec::new();
        if row.source == podstage_proto::api::GameSource::DesktopSteam {
            notes.push(format!("desktop shortcut, {}", prefix_word(row.prefix)));
        } else if !row.note.is_empty() {
            notes.push(row.note.clone());
        }
        let mark = if row.duplicate.is_empty() {
            ""
        } else {
            " (already added)"
        };
        let hints = if notes.is_empty() {
            String::new()
        } else {
            format!("  [{}]", notes.join("; "))
        };
        println!(
            "  {:3}  {}{mark}\n       {:7} {}{hints}",
            i + 1,
            row.name,
            row.kind.as_str(),
            row.entry.target
        );
    }
    let words: String = words.iter().map(|w| format!(" {w}")).collect();
    println!("\nAdd with: podstage game add --from scan{words} --pick <nr>...");
}

/// Prints the batch's lines but the one that only says which row starts.
struct Lines;

impl Progress for Lines {
    fn step(&self, line: &str) {
        if !line.ends_with(&format!(": {}", games::ADDING)) {
            println!("{line}");
        }
    }
}

/// Adds `items` with one line per item (`labels`: number and name); 1 when
/// one was not added.
fn batch(
    ctx: &Ctx,
    args: &AddArgs,
    items: Vec<BatchItem>,
    labels: &[(usize, String)],
    single: bool,
) -> Done {
    let confirm = args
        .entry
        .library_rw
        .then(|| vec![Confirm::LibraryRw.as_str().to_owned()]);
    let out = games::batch_add(ctx, Caller::Local, BatchAdd { items, confirm }, &Lines)?;
    for (i, (nr, name)) in labels.iter().enumerate() {
        let index = u32::try_from(i).unwrap_or(u32::MAX);
        if let Some(skip) = out.skipped.iter().find(|s| s.index == index) {
            if single {
                eprintln!("not added: {}", skip.detail);
            } else {
                eprintln!("skipped {nr} ({name}): {}", skip.detail);
            }
            continue;
        }
        let Some(added) = out.added_items.iter().find(|a| a.index == index) else {
            continue;
        };
        let id = &added.id;
        let uncopied = out
            .notes
            .iter()
            .find(|n| &n.id == id && n.code == NoteCode::PrefixNotCopied);
        if let Some(note) = uncopied {
            let rest = format!(
                "in place as '{id}'; prefix not copied: {}; run Detach again",
                note.detail
            );
            if single {
                println!("Added '{name}' {rest}.");
            } else {
                println!("added {nr}: {name} {rest}");
            }
            continue;
        }
        let pin = out.pinned.get(id.as_str());
        match (single, pin) {
            (true, Some(pin)) => println!("Added '{name}' as '{id}'. Proton pinned to {pin}."),
            (true, None) => println!("Added '{name}' as '{id}'."),
            (false, Some(pin)) => println!("added {nr}: {name} as '{id}', Proton pinned to {pin}"),
            (false, None) => println!("added {nr}: {name} as '{id}'"),
        }
    }
    for name in &out.library_rw {
        println!("Switched '{name}' to library_rw.");
    }
    for note in &out.notes {
        if note.code != NoteCode::PrefixNotCopied {
            eprintln!("{}", note.detail);
        }
    }
    if !out.added_items.is_empty() {
        println!("{APPLIED}");
    }
    if out.skipped.is_empty() {
        Ok(())
    } else {
        Err(Stop::Failed)
    }
}

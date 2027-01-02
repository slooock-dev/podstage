//! `game add`: by hand, or from a source (`--from`).

use std::collections::BTreeMap;

use clap::Args;
use podstage_core::ops::games;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::Sid;
use podstage_proto::api::{
    Confirm, GameKind, GameMembership, GameNew, GameSaved, PrefixMode, SavePair,
};

use super::{APPLIED, Entry, load, sandbox_id, source, source_names};
use super::{Done, Stop};

#[derive(Args, Default)]
pub struct AddArgs {
    /// By hand: show it in this sandbox. --from desktop-steam: the
    /// shortcut (NR, APPID or NAME). --from scan: the folders.
    #[arg(value_name = "S|NR|DIR")]
    pub(super) words: Vec<String>,
    /// Add from a source.
    #[arg(long = "from", value_name = "SOURCE", value_parser = clap::builder::PossibleValuesParser::new(source_names()))]
    pub(super) source: Option<String>,
    /// --from: add these candidates (numbers of the list).
    #[arg(long, num_args = 1.., value_name = "NR")]
    pub(super) pick: Vec<usize>,
    /// --from: print the entry, change nothing (not scan).
    #[arg(long)]
    pub(super) dry_run: bool,
    /// --from with a shared prefix: sync the save folder found in the
    /// desktop's prefix (not scan).
    #[arg(long)]
    pub(super) save_found: bool,
    /// --from heroic|lutris on a Wine build: sync this save folder of the
    /// desktop's prefix, as the list names it (repeatable).
    #[arg(long, value_name = "FOLDER")]
    pub(super) save_pair: Vec<String>,
    /// Entry id (default: from the name).
    #[arg(long)]
    pub(super) id: Option<String>,
    /// Take over the data a removed game of this id left.
    #[arg(long)]
    pub(super) adopt_data: bool,
    /// --from: the desktop's prefix in place, or a shared copy.
    #[arg(long = "prefix", value_name = "desktop|shared", value_parser = ["desktop", "shared"])]
    pub(super) prefix: Option<String>,
    /// Show it in these sandboxes only (default: all).
    #[arg(long, num_args = 1.., value_name = "SANDBOX")]
    pub(super) appears_in: Vec<String>,
    #[command(flatten)]
    pub(super) entry: Entry,
}

pub fn add(ctx: &Ctx, args: &AddArgs) -> Done {
    if let Some(source) = &args.source {
        return source::add(ctx, args, source);
    }
    for (flag, on) in [
        ("--pick", !args.pick.is_empty()),
        ("--dry-run", args.dry_run),
        ("--save-found", args.save_found),
        ("--save-pair", !args.save_pair.is_empty()),
        ("--prefix", args.prefix.is_some()),
    ] {
        if on {
            return Err(Stop::Usage(format!("{flag} goes with --from")));
        }
    }
    let (Some(name), Some(target), true) =
        (&args.entry.name, &args.entry.target, args.words.len() <= 1)
    else {
        return Err(Stop::Usage(
            "usage: podstage game add [S] --name NAME --target PATH ..., or podstage game add \
             --from desktop-steam|scan"
                .to_owned(),
        ));
    };
    by_hand(ctx, args, name, target)
}

fn by_hand(ctx: &Ctx, args: &AddArgs, name: &str, target: &str) -> Done {
    let cfg = load(ctx)?;
    let mut appears: Vec<Sid> = Vec::new();
    for text in args.words.iter().chain(&args.appears_in) {
        let sid = sandbox_id(text)?;
        if !appears.contains(&sid) {
            appears.push(sid);
        }
    }
    let autostart = args.entry.autostart();
    let at = match autostart {
        None => None,
        Some(on) => {
            let one = match (args.words.first(), appears.as_slice()) {
                (Some(word), _) => Some(sandbox_id(word)?),
                (None, [only]) => Some(only.clone()),
                _ => match cfg.sandboxes.as_slice() {
                    [only] => Some(only.name.clone()),
                    _ => None,
                },
            };
            let Some(sid) = one else {
                return Err(Stop::Usage(
                    "--autostart needs the sandbox: podstage game add <sandbox> ... --autostart"
                        .to_owned(),
                ));
            };
            // Checked before the write: the autostart is a second one.
            let shown = appears.is_empty() || appears.contains(&sid);
            if !cfg.sandboxes.iter().any(|s| s.name == sid) {
                return Err(Stop::No(format!("not saved: no sandbox '{sid}'")));
            }
            if on && !shown {
                return Err(Stop::No(format!(
                    "not saved: '{name}' is not shown in {sid}"
                )));
            }
            Some((sid, on))
        }
    };
    let new = entry_of(args, name, target, appears)?;
    let mounts = new.mounts.clone().unwrap_or_default();
    let saved = games::add(ctx, Caller::Local, new)?;
    print_saved(&saved);
    print_linked(&mounts, &saved);
    let shown: Vec<&str> = saved
        .game
        .appears_in
        .iter()
        .map(|a| a.sandbox.as_str())
        .collect();
    println!(
        "Added '{}' to {}.",
        saved.game.id,
        if shown.is_empty() {
            "no sandbox".to_owned()
        } else {
            shown.join(", ")
        }
    );
    if let Some((sid, on)) = at {
        set_autostart(ctx, &sid, &saved.game.id, on)?;
    }
    println!("{APPLIED}");
    Ok(())
}

fn entry_of(args: &AddArgs, name: &str, target: &str, appears: Vec<Sid>) -> Result<GameNew, Stop> {
    let e = &args.entry;
    let prefix = e.umu_prefix.clone().filter(|p| !p.is_empty());
    let mut confirm = vec![Confirm::NewShortcutId.as_str().to_owned()];
    if e.library_rw {
        confirm.push(Confirm::LibraryRw.as_str().to_owned());
    }
    let saves = e
        .save
        .iter()
        .map(|v| save_pair(v))
        .collect::<Result<Vec<_>, _>>()?;
    let mut env = BTreeMap::new();
    for (key, value) in pairs(&e.env, "--env")? {
        env.insert(key, value);
    }
    env.retain(|k, _| !e.unset_env.contains(k));
    let mounts: Vec<String> = e
        .mount
        .iter()
        .filter(|m| !e.unmount.contains(m))
        .cloned()
        .collect();
    let art: BTreeMap<String, String> = pairs(&e.art, "--art")?
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .collect();
    Ok(GameNew {
        id: args.id.clone(),
        name: name.to_owned(),
        target: target.to_owned(),
        kind: e.kind.as_deref().map(kind_of),
        args: e.args.clone(),
        workdir: e.workdir.clone(),
        env: some_map(env),
        compat_tool: e.compat_tool.clone(),
        prefix_mode: prefix.as_ref().map(|_| PrefixMode::Desktop),
        prefix_path: prefix,
        mounts: some_list(mounts),
        art: some_map(art),
        host_lock: e.host_lock.clone(),
        saves: some_list(saves),
        own_files: None,
        desktop_appid: None,
        source: None,
        source_ref: None,
        proton_drift_ok: e.proton_drift_ok(),
        save_sync: e.save_sync(),
        appears_in: some_list(appears),
        adopt_data: args.adopt_data,
        confirm: Some(confirm),
    })
}

fn some_list<T>(list: Vec<T>) -> Option<Vec<T>> {
    (!list.is_empty()).then_some(list)
}

fn some_map(map: BTreeMap<String, String>) -> Option<BTreeMap<String, String>> {
    (!map.is_empty()).then_some(map)
}

pub fn kind_of(text: &str) -> GameKind {
    match text {
        "native" => GameKind::Native,
        "umu" => GameKind::Umu,
        _ => GameKind::Proton,
    }
}

/// `KEY=VALUE` words; a usage error for one without `=` or key.
pub fn pairs(values: &[String], what: &str) -> Result<Vec<(String, String)>, Stop> {
    values
        .iter()
        .map(|v| match v.split_once('=') {
            Some((key, value)) if !key.is_empty() => Ok((key.to_owned(), value.to_owned())),
            _ => Err(Stop::Usage(format!("{what} must be KEY=VALUE (got {v:?})"))),
        })
        .collect()
}

/// `HOST[=SANDBOX]`; an empty SANDBOX is the derived one.
pub fn save_pair(value: &str) -> Result<SavePair, Stop> {
    let (host, sandbox) = value.split_once('=').unwrap_or((value, ""));
    if host.trim().is_empty() {
        return Err(Stop::Usage(format!(
            "--save must be HOST[=SANDBOX] (got {value:?})"
        )));
    }
    Ok(SavePair {
        host: host.trim().to_owned(),
        sandbox: sandbox.trim().to_owned(),
    })
}

/// What a write did beside the entry.
pub fn print_saved(saved: &GameSaved) {
    for name in &saved.library_rw {
        println!("Switched '{name}' to library_rw.");
    }
    if !saved.pinned.is_empty() {
        println!("Pinned Proton {}.", saved.pinned);
    }
    if !saved.unpinned.is_empty() {
        println!("Not pinned: {}.", saved.unpinned);
    }
}

/// The folders behind links the start needs, which joined `mounts`.
pub fn print_linked(mounts: &[String], saved: &GameSaved) {
    for folder in saved.game.mounts.iter().filter(|m| !mounts.contains(m)) {
        println!(
            "Sessions get {folder} as well, read-only: the start needs it through a link \
             (--unmount takes it away)."
        );
    }
}

/// Makes `game` the autostart game of `sid` (or not) and says which game
/// stopped starting with the session.
pub fn set_autostart(ctx: &Ctx, sid: &Sid, game: &podstage_proto::GameId, on: bool) -> Done {
    let out = games::set_membership(
        ctx,
        Caller::Local,
        sid,
        game,
        GameMembership {
            shown: None,
            autostart: Some(on),
            confirm: Some(vec![Confirm::AutostartMoves.as_str().to_owned()]),
        },
    )?;
    if !out.autostart_from.is_empty() {
        let list = games::list(ctx, Caller::Local)?;
        let name = list
            .games
            .iter()
            .find(|g| g.id.as_str() == out.autostart_from)
            .map_or(out.autostart_from.as_str(), |g| g.name.as_str());
        println!("'{name}' no longer starts with the session.");
    }
    Ok(())
}

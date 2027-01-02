//! `game edit`, `hide`, `show`, `remove`, `detach` and
//! `update-from-source`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use clap::{ArgAction, Args};
use podstage_core::config::Config;
use podstage_core::games::model::{self, Roots, add_pair, host_key};
use podstage_core::ops::{game_files, games};
use podstage_core::run::{Caller, Ctx, Progress};
use podstage_proto::Sid;
use podstage_proto::api::{
    Confirm, Game, GameDelete, GameMembership, GamePatch, OwnAdd, PrefixChange, PrefixMode,
    PrefixReport, SavePair, SourceApply,
};

use super::add::{kind_of, pairs, print_linked, print_saved, save_pair, set_autostart};
use super::{APPLIED, Entry, address, game_id, load, roots, sandbox_id, sandbox_of, split, tri};
use super::{Done, Stop};

#[derive(Args)]
pub struct EditArgs {
    /// The game, or the sandbox before it.
    #[arg(required = true, num_args = 1..=2, value_name = "[S] GAME")]
    words: Vec<String>,
    /// One prefix for every sandbox (shared) or one per sandbox
    /// (parallel); runs alone.
    #[arg(long, value_name = "shared|parallel", value_parser = ["shared", "parallel"])]
    prefix: Option<String>,
    /// --prefix shared: the sandbox whose prefix is kept.
    #[arg(long = "from", value_name = "SANDBOX")]
    from: Option<String>,
    /// --prefix parallel: keep the save folders synced.
    #[arg(long, overrides_with = "no_keep_sync", action = ArgAction::SetTrue)]
    keep_sync: bool,
    #[arg(long, overrides_with = "keep_sync", action = ArgAction::SetTrue)]
    no_keep_sync: bool,
    /// Stop syncing this save folder.
    #[arg(long, value_name = "HOST")]
    unsave: Vec<String>,
    /// proton: the desktop's compat data folder, used in place.
    #[arg(long, value_name = "PATH", conflicts_with = "no_shared_prefix")]
    shared_prefix: Option<String>,
    /// Leave the desktop's prefix.
    #[arg(long)]
    no_shared_prefix: bool,
    /// Keep this file per sandbox.
    #[arg(long, value_name = "PATH")]
    own: Vec<String>,
    /// Share this file again; its own copy is deleted.
    #[arg(long, value_name = "PATH")]
    unown: Vec<String>,
    /// Show it in these sandboxes only.
    #[arg(long, num_args = 1.., value_name = "SANDBOX")]
    appears_in: Vec<String>,
    /// Dismiss the marked Proton build change.
    #[arg(long)]
    clear_proton_change: bool,
    #[command(flatten)]
    entry: Entry,
}

impl EditArgs {
    /// Whether any change but a prefix switch is asked for.
    fn other_edits(&self) -> bool {
        let e = &self.entry;
        [
            &e.name,
            &e.target,
            &e.kind,
            &e.args,
            &e.workdir,
            &e.compat_tool,
            &e.umu_prefix,
            &e.host_lock,
            &self.shared_prefix,
        ]
        .iter()
        .any(|v| v.is_some())
            || [
                &e.env,
                &e.unset_env,
                &e.mount,
                &e.unmount,
                &e.save,
                &e.art,
                &self.unsave,
                &self.own,
                &self.unown,
                &self.appears_in,
            ]
            .iter()
            .any(|v| !v.is_empty())
            || e.proton_drift_ok().is_some()
            || e.save_sync().is_some()
            || e.autostart().is_some()
            || self.no_shared_prefix
            || self.clear_proton_change
    }
}

pub fn edit(ctx: &Ctx, args: &EditArgs) -> Done {
    for (flag, on, owner) in [
        ("--from", args.from.is_some(), "shared"),
        (
            "--keep-sync/--no-keep-sync",
            tri(args.keep_sync, args.no_keep_sync).is_some(),
            "parallel",
        ),
    ] {
        if on && args.prefix.as_deref() != Some(owner) {
            return Err(Stop::Usage(format!("{flag} goes with --prefix {owner}")));
        }
    }
    let (sandbox, id) = split(&args.words);
    let cfg = load(ctx)?;
    let old = address(ctx, &cfg, sandbox, id)?;
    if let Some(mode) = &args.prefix {
        if args.other_edits() {
            return Err(Stop::Usage(
                "--prefix runs alone: change the prefix kind, then edit the rest".to_owned(),
            ));
        }
        return switch_prefix(ctx, &old, mode, args);
    }
    let appears = args
        .appears_in
        .iter()
        .map(|s| sandbox_id(s))
        .collect::<Result<Vec<_>, _>>()?;
    let autostart = args
        .entry
        .autostart()
        .map(|on| autostart_at(&cfg, sandbox, &old, &appears, on))
        .transpose()?;
    let mut patch = patch_of(ctx, &cfg, sandbox, &old, args)?;
    patch.appears_in = (!appears.is_empty()).then_some(appears);
    let detaches = args.no_shared_prefix && old.prefix_mode == PrefixMode::Desktop;
    let changed = patch != GamePatch::default();
    if changed {
        let mut confirm = vec![Confirm::NewShortcutId.as_str().to_owned()];
        if args.entry.library_rw {
            confirm.push(Confirm::LibraryRw.as_str().to_owned());
        }
        patch.confirm = Some(confirm);
        let mounts = patch.mounts.as_ref().unwrap_or(&old.mounts).clone();
        let saved = games::save(ctx, Caller::Local, &old.id, patch)?;
        print_saved(&saved);
        print_linked(&mounts, &saved);
        if saved.new_shortcut_id {
            println!(
                "The shortcut id changes with this edit: play time and the Steam Input layout \
                 start over; the Proton prefix moves along at the next session start."
            );
        }
        if detaches {
            println!(
                "Left the desktop's prefix; the game uses the {} prefix now.",
                saved.game.prefix_mode.as_str()
            );
        }
        for file in &saved.dropped_own {
            println!("Removed the own copy of {file}.");
        }
        for line in &saved.own_errors {
            eprintln!("own copy not removed: {line}");
        }
        for a in &saved.game.appears_in {
            if !a.left_out.is_empty() {
                eprintln!("Left out in {}: {}", a.sandbox, a.left_out);
            }
        }
    }
    if let Some((sid, on)) = &autostart {
        set_autostart(ctx, sid, &old.id, *on)?;
    }
    if args.clear_proton_change {
        games::clear_proton_change(ctx, Caller::Local, &old.id)?;
        println!("Dismissed the Proton build change of '{}'.", old.id);
    }
    if changed || autostart.is_some() {
        println!("{APPLIED}");
    }
    Ok(())
}

/// The sandbox `--autostart` acts on, checked before the write: the
/// autostart is a second write, refused there after the first was saved.
fn autostart_at(
    cfg: &Config,
    sandbox: Option<&str>,
    old: &Game,
    appears: &[Sid],
    on: bool,
) -> Result<(Sid, bool), Stop> {
    let sid = match (sandbox, cfg.sandboxes.as_slice()) {
        (Some(name), _) => sandbox_of(cfg, name)?,
        (None, [only]) => only.name.clone(),
        _ => {
            return Err(Stop::Usage(
                "--autostart needs the sandbox: podstage game edit <sandbox> <game> --autostart"
                    .to_owned(),
            ));
        }
    };
    let shown = if appears.is_empty() {
        old.appears_in.iter().any(|a| a.sandbox == sid)
    } else {
        appears.contains(&sid)
    };
    if on && !shown {
        return Err(Stop::No(format!(
            "not saved: '{}' is not shown in {sid}",
            old.name
        )));
    }
    Ok((sid, on))
}

/// Only the fields that change; the core keeps the rest.
fn patch_of(
    ctx: &Ctx,
    cfg: &Config,
    sandbox: Option<&str>,
    old: &Game,
    args: &EditArgs,
) -> Result<GamePatch, Stop> {
    let e = &args.entry;
    let changed = |new: &Option<String>, was: &str| new.clone().filter(|n| n != was);
    let mut patch = GamePatch {
        name: changed(&e.name, &old.name),
        target: changed(&e.target, &old.target),
        args: changed(&e.args, &old.args),
        workdir: changed(&e.workdir, &old.workdir),
        compat_tool: changed(&e.compat_tool, &old.compat_tool),
        host_lock: changed(&e.host_lock, &old.host_lock),
        kind: e.kind.as_deref().map(kind_of).filter(|k| *k != old.kind),
        proton_drift_ok: e.proton_drift_ok().filter(|v| *v != old.proton_drift_ok),
        save_sync: e.save_sync().filter(|v| *v != old.save_sync),
        ..GamePatch::default()
    };

    let mut env = old.env.clone();
    env.extend(pairs(&e.env, "--env")?);
    if let Some(k) = e.unset_env.iter().find(|k| !env.contains_key(*k)) {
        return Err(Stop::No(format!("{k} is no variable of '{}'", old.id)));
    }
    env.retain(|k, _| !e.unset_env.contains(k));
    patch.env = (env != old.env).then_some(env);

    let mut mounts = old.mounts.clone();
    for m in &e.mount {
        if !mounts.contains(m) {
            mounts.push(m.clone());
        }
    }
    if let Some(m) = e.unmount.iter().find(|m| !mounts.contains(m)) {
        return Err(Stop::No(format!("{m} is not a mount of '{}'", old.id)));
    }
    mounts.retain(|m| !e.unmount.contains(m));
    patch.mounts = (mounts != old.mounts).then_some(mounts);

    let roots = roots(ctx);
    let saves = saves_of(&roots, old, &e.save, &args.unsave)?;
    patch.saves = (saves != old.saves).then_some(saves);

    let mut art: BTreeMap<String, String> = old.art.clone();
    for (slot, path) in pairs(&e.art, "--art")? {
        if path.is_empty() {
            art.remove(&slot);
        } else {
            art.insert(slot, path);
        }
    }
    patch.art = (art != old.art).then_some(art);

    prefix_of(old, args, &mut patch);
    let own = own_of(ctx, cfg, &roots, sandbox, old, &patch, args)?;
    patch.own_files = (own != old.own_files).then_some(own);
    Ok(patch)
}

/// `--shared-prefix`, `--umu-prefix` and their removal. A game leaves the
/// desktop's prefix only for the mode it had before.
fn prefix_of(old: &Game, args: &EditArgs, patch: &mut GamePatch) {
    let asked = args
        .shared_prefix
        .as_deref()
        .or(args.entry.umu_prefix.as_deref())
        .or(args.no_shared_prefix.then_some(""));
    match asked {
        Some("") if old.prefix_mode == PrefixMode::Desktop => {
            patch.prefix_mode = Some(old.prefix_base);
            patch.prefix_path = Some(String::new());
        }
        Some(path)
            if !path.is_empty()
                && (old.prefix_mode != PrefixMode::Desktop || old.prefix_path != path) =>
        {
            patch.prefix_mode = Some(PrefixMode::Desktop);
            patch.prefix_path = Some(path.to_owned());
        }
        _ => {}
    }
}

fn saves_of(
    roots: &Roots,
    old: &Game,
    add: &[String],
    remove: &[String],
) -> Result<Vec<SavePair>, Stop> {
    let mut saves = old.saves.clone();
    for value in add {
        add_pair(roots, &mut saves, save_pair(value)?);
    }
    let gone: BTreeSet<PathBuf> = remove.iter().map(|h| host_key(roots, h)).collect();
    saves.retain(|p| !gone.contains(&host_key(roots, &p.host)));
    Ok(saves)
}

/// `--own` and `--unown`. A new line is checked as the web's *Add file*
/// checks it, in the named sandbox or one that shows the game.
fn own_of(
    ctx: &Ctx,
    cfg: &Config,
    roots: &Roots,
    sandbox: Option<&str>,
    old: &Game,
    patch: &GamePatch,
    args: &EditArgs,
) -> Result<Vec<String>, Stop> {
    let mut own = old.own_files.clone();
    let key = |line: &str| model::own_path(line, roots).ok();
    let at = match sandbox {
        Some(name) => Some(sandbox_of(cfg, name)?),
        None => old.appears_in.first().map(|a| a.sandbox.clone()),
    };
    for path in &args.own {
        let line = match &at {
            Some(sid) => {
                let mut entry = patch.clone();
                entry.own_files = Some(own.clone());
                let req = OwnAdd {
                    original_id: Some(old.id.to_string()),
                    game: entry,
                    path: path.clone(),
                };
                game_files::own_add(ctx, Caller::Local, sid, req)?.line
            }
            None => path.clone(),
        };
        let new = key(&line);
        if !own.iter().any(|have| key(have) == new) {
            own.push(line);
        }
    }
    for path in &args.unown {
        let gone = key(path);
        let before = own.len();
        own.retain(|line| gone.is_none() || key(line) != gone);
        if own.len() == before {
            return Err(Stop::No(format!(
                "{path} is not an own file of '{}'",
                old.id
            )));
        }
    }
    Ok(own)
}

/// Prints the lines of a long call as they come and remembers them, so the
/// summary repeats none.
#[derive(Default)]
struct Shown(RefCell<BTreeSet<String>>);

impl Progress for Shown {
    fn step(&self, line: &str) {
        self.0.borrow_mut().insert(line.to_owned());
        println!("{line}");
    }
}

impl Shown {
    fn report(&self, report: &PrefixReport) {
        for line in &report.summary {
            if !self.0.borrow().contains(line) {
                println!("{line}");
            }
        }
        if !report.pinned.is_empty() {
            println!("Pinned Proton {}.", report.pinned);
        }
    }
}

fn switch_prefix(ctx: &Ctx, old: &Game, mode: &str, args: &EditArgs) -> Done {
    let change = PrefixChange {
        mode: if mode == "shared" {
            PrefixMode::Shared
        } else {
            PrefixMode::Parallel
        },
        from_sandbox: args.from.as_deref().map(sandbox_id).transpose()?,
        keep_sync: tri(args.keep_sync, args.no_keep_sync),
    };
    let shown = Shown::default();
    match games::set_prefix(ctx, Caller::Local, &old.id, change, &shown) {
        Ok(report) => {
            shown.report(&report);
            Ok(())
        }
        Err(e) if e.code == podstage_proto::Code::KeepSyncNeeded => Err(Stop::Usage(
            "not switched: each sandbox gets its own prefix; pass --keep-sync to keep the save \
             folders synced between them, --no-keep-sync to let them part"
                .to_owned(),
        )),
        Err(e) => Err(e.into()),
    }
}

pub fn membership(ctx: &Ctx, sandbox: &str, game: &str, shown: bool) -> Done {
    let sid = sandbox_id(sandbox)?;
    let id = game_id(game)?;
    let req = GameMembership {
        shown: Some(shown),
        autostart: None,
        confirm: None,
    };
    games::set_membership(ctx, Caller::Local, &sid, &id, req)?;
    let word = if shown { "Shown" } else { "Hidden" };
    println!("{word} in '{sid}'; applied at the next session start.");
    Ok(())
}

pub fn remove(ctx: &Ctx, words: &[String], delete_prefix: bool, yes: bool) -> Done {
    let (sandbox, id) = split(words);
    let cfg = load(ctx)?;
    let game = address(ctx, &cfg, sandbox, id)?;
    let count = game.appears_in.len();
    if count > 1 && !yes {
        return Err(Stop::Usage(format!(
            "{} appears in {count} sandboxes; add --yes",
            game.name
        )));
    }
    let out = games::delete(ctx, Caller::Local, &game.id, GameDelete { delete_prefix })?;
    println!("{APPLIED}");
    if out.prefix_deleted {
        println!("Deleted its shared prefix and save vault.");
    }
    for line in &out.own_errors {
        eprintln!("own copies not removed: {line}");
    }
    if !out.prefix_error.is_empty() {
        return Err(Stop::No(format!(
            "prefix not deleted: {}",
            out.prefix_error
        )));
    }
    Ok(())
}

pub fn detach(ctx: &Ctx, game: &str) -> Done {
    let shown = Shown::default();
    let report = games::detach(ctx, Caller::Local, &game_id(game)?, &shown)?;
    shown.report(&report);
    Ok(())
}

pub fn update_from_source(ctx: &Ctx, game: &str, apply: bool, library_rw: bool) -> Done {
    let id = game_id(game)?;
    let request = apply.then(|| {
        let mut confirm = vec![Confirm::NewShortcutId.as_str().to_owned()];
        if library_rw {
            confirm.push(Confirm::LibraryRw.as_str().to_owned());
        }
        SourceApply {
            confirm: Some(confirm),
        }
    });
    let out = games::update_from_source(ctx, Caller::Local, &id, request)?;
    let shown = |v: &str| {
        if v.is_empty() {
            "-".to_owned()
        } else {
            v.replace('\n', ", ")
        }
    };
    for change in &out.changes {
        println!(
            "{}: {} -> {}",
            change.field,
            shown(&change.old),
            shown(&change.new)
        );
    }
    if let Some(note) = &out.prefix_note {
        eprintln!("{}", note.detail);
    }
    if out.changes.is_empty() {
        println!("{id} is up to date with {}.", out.source.as_str());
    } else if out.applied {
        println!("Applied; takes effect at the next session start.");
        if out.new_shortcut_id {
            println!("The shortcut id changed: play time and the Steam Input layout start over.");
        }
    } else {
        println!("Not written; add --apply.");
    }
    Ok(())
}

//! A switch's journal from its start to its end: the base every
//! operation fills, the stopped change found again and run on, the
//! result a finished run answers.

use super::checks::{env_free, no_users, refused};
use super::folders::World;
use super::gamedir::GameDir;
use super::journal::{self, Loaded};
use super::steps::{self, Ended, Steps};
use super::switch::Switched;
use super::{backups, guard, rows};
use crate::config::Config;
use crate::error::Result;
use crate::games::model::{Game, PrefixMode};
use crate::locks::GlobalGuard;
use crate::run::{Ctx, Progress};
use podstage_proto::Code;
use podstage_proto::session_files::{JournalOp, JournalStep, MoveMethod, SwitchFile};
use std::path::PathBuf;

/// The appid carry a switch runs under its guard, after the refusals
/// before it and before it looks at the sandboxes' folders:
/// `games::carry::before_switch`, a layer above this module, so the
/// caller passes it. It gets the config the switch read under the global
/// lock and the game. Its lines become notes of the switch; its error
/// refuses the switch with nothing begun. A change that stopped half way
/// is finished without it: its folders are planned already. Skipped, a
/// rename saved while a sandbox was blocked leaves that sandbox's prefix
/// at the old appid, and a switch to shared misses it, silently.
pub type Carry<'a> = &'a dyn Fn(&Config, &Game) -> Result<Vec<String>>;

/// The [`Carry`] of a caller that has none to run.
pub fn no_carry(_: &Config, _: &Game) -> Result<Vec<String>> {
    Ok(Vec::new())
}

/// What a to_shared or a detach made the shared prefix from.
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    /// The sandbox whose prefix moved; empty for a detach and an empty
    /// start.
    pub sandbox: String,
    pub method: MoveMethod,
}

pub(super) fn base_journal(ctx: &Ctx, game: &Game, op: JournalOp, stamp: String) -> SwitchFile {
    SwitchFile {
        op,
        game: game.id.to_string(),
        sandbox: None,
        source: None,
        method: None,
        step: JournalStep::Move,
        stamp,
        replaced: None,
        vault_replaced: None,
        others: None,
        kept: None,
        kept_why: None,
        vaults: None,
        roots: None,
        new_root: None,
        pin: None,
        kind: super::kind_text(game.kind).to_owned(),
        count: None,
        at: Some(super::now_iso(ctx)),
        state_from: None,
        own: None,
        own_files: None,
        aside: None,
        save_sync: None,
        copier: None,
        error: None,
        busy: None,
        extra: Default::default(),
    }
}

/// The started change of `game` to go on with, or None to plan a new one.
/// A change killed after its config write is over: marked done. Another
/// change that did not finish, or a journal that cannot be used, refuses
/// (`MoveUnfinished`): a second change would take the first one's folders.
pub(super) fn started(
    ctx: &Ctx,
    dir: &GameDir,
    game: &Game,
    op: JournalOp,
) -> Result<Option<SwitchFile>> {
    let unfinished = || {
        let why =
            journal::left_out(ctx, game).unwrap_or_else(|| journal::CHANGE_STOPPED.to_owned());
        refused(Code::MoveUnfinished, format!("{}: {why}", game.name))
    };
    match journal::load(dir, &game.id) {
        Loaded::None => Ok(None),
        Loaded::Unusable(_) => Err(unfinished()),
        Loaded::Usable(mut j) => {
            if j.step == JournalStep::Done {
                return Ok(None);
            }
            if j.step == JournalStep::Commit && journal::committed(&j, game) {
                j.step = JournalStep::Done;
                journal::write(dir, &j)?;
                return Ok(if j.op == op { Some(*j) } else { None });
            }
            if j.op != op {
                return Err(unfinished());
            }
            Ok(Some(*j))
        }
    }
}

/// The started change still fits the config: the game has the prefix kind
/// it starts from (a detach: the same desktop folder).
pub(super) fn matches(j: &SwitchFile, world: &World, game: &Game) -> bool {
    match j.op {
        JournalOp::ToShared => game.prefix().mode() == PrefixMode::Parallel,
        JournalOp::ToParallel => game.prefix().mode() == PrefixMode::Shared,
        JournalOp::Detach => rows::desktop_folder(world, game)
            .ok()
            .flatten()
            .is_some_and(|d| Some(d.to_string_lossy().as_ref()) == j.source.as_deref()),
        JournalOp::Carry => false,
    }
}

pub(super) fn finish(
    run: &Steps,
    mut j: SwitchFile,
    resumed: bool,
    notes: Vec<String>,
) -> Result<Switched> {
    let (game, dir) = (run.game, run.dir);
    let moved = match j.op {
        JournalOp::ToShared | JournalOp::Detach => j.method.map(|method| Moved {
            sandbox: j.sandbox.clone().unwrap_or_default(),
            method,
        }),
        JournalOp::ToParallel | JournalOp::Carry => None,
    };
    let waiting = if j.step == JournalStep::Done {
        None
    } else {
        match run.run(&mut j)? {
            Ended::Done => None,
            Ended::Busy(path) => Some(path),
        }
    };
    let mine: Vec<String> = steps::planned(&j)
        .into_iter()
        .map(|(p, _, _)| p)
        .chain(
            j.aside
                .iter()
                .flat_map(|m| m.0.iter().map(|(_, v)| v.clone())),
        )
        .chain(j.replaced.clone())
        .chain(j.vault_replaced.clone())
        .filter(|p| !p.is_empty())
        .collect();
    let listed = backups::read(dir).unwrap_or_default();
    Ok(Switched {
        game: game.id.clone(),
        op: j.op,
        resumed,
        moved,
        backups: listed
            .into_iter()
            .filter(|e| mine.contains(&e.path))
            .collect(),
        notes,
        waiting,
    })
}

/// Goes on with the started change `j`, under its guard and the global
/// lock `global` its caller took before it read the journal.
pub(super) fn resume(
    ctx: &Ctx,
    global: &GlobalGuard,
    world: &World,
    game: &Game,
    dir: &GameDir,
    j: SwitchFile,
    progress: &dyn Progress,
) -> Result<Switched> {
    if j.step == JournalStep::Done {
        return finish(
            &Steps {
                ctx,
                world,
                game,
                dir,
                progress,
            },
            j,
            true,
            Vec::new(),
        );
    }
    if !matches(&j, world, game) {
        return Err(refused(
            Code::MoveUnfinished,
            format!(
                "{}: a started change from {} does not match the config; see {}",
                game.name,
                j.source
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("nothing"),
                dir.path()
                    .join(podstage_proto::session_files::paths::SWITCH)
                    .display()
            ),
        ));
    }
    // A prefix key added to env since the change stopped: the entry no
    // longer runs on the folders the journal moves, and the refusal names
    // the key before the rows that no longer match it.
    if let Err(e) = env_free(game) {
        return Err(refused(Code::MoveUnfinished, e.detail));
    }
    if let Err(fail) = rows::check(&j, world, game) {
        return Err(refused(
            Code::MoveUnfinished,
            format!(
                "{}: the prefix change journal {} {fail}; nothing moves until it is fixed",
                game.name,
                dir.path()
                    .join(podstage_proto::session_files::paths::SWITCH)
                    .display()
            ),
        ));
    }
    let s = world.s(&game.id);
    let mut locked = vec![s.clone()];
    if j.op == JournalOp::Detach {
        locked.extend(rows::desktop_folder(world, game).ok().flatten());
    }
    let _held = guard::for_switch(ctx, global, world, &locked)?;
    let mut users: Vec<PathBuf> = j
        .source
        .iter()
        .filter(|x| !x.is_empty())
        .map(PathBuf::from)
        .collect();
    users.push(s);
    no_users(ctx, &users)?;
    super::say(
        progress,
        &game.id,
        &format!("resuming at the {} step", step_name(j.step)),
    );
    finish(
        &Steps {
            ctx,
            world,
            game,
            dir,
            progress,
        },
        j,
        true,
        Vec::new(),
    )
}

pub(super) fn step_name(step: JournalStep) -> &'static str {
    match step {
        JournalStep::Move => "move",
        JournalStep::Vault => "vault",
        JournalStep::Pin => "pin",
        JournalStep::Backups => "backups",
        JournalStep::Own => "own",
        JournalStep::Commit => "commit",
        JournalStep::Done => "done",
    }
}

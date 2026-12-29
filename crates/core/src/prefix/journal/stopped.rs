//! A change that stopped half way, as others see it: the reason a start
//! leaves its game out, a detach that waits for its last step, a rename it
//! would strand.

use podstage_proto::session_files::paths::SWITCH;
use podstage_proto::session_files::{JournalOp, JournalStep, SwitchFile};

use super::{CHANGE_STOPPED, Loaded, finished, load};
use crate::games::model::Game;
use crate::prefix::folders::World;
use crate::prefix::gamedir::GameDir;
use crate::run::Ctx;

/// Why `game` is left out of every start because a change of its prefix
/// stopped half way; None when none did. Text without a code: a journal
/// that cannot be used names its path and the first field that failed;
/// one that fails its rows against the config as it is now (a sandbox
/// renamed or removed since, a value no folder of the config admits)
/// names the field; else [`CHANGE_STOPPED`] with the run's failure.
pub fn left_out(ctx: &Ctx, game: &Game) -> Option<String> {
    let dir = match GameDir::open(ctx, &game.id, false) {
        Ok(Some(dir)) => dir,
        Ok(None) => return None,
        Err(e) => return Some(format!("the game folder cannot be read ({})", e.detail)),
    };
    let path = dir.path().join(SWITCH);
    let j = match load(&dir, &game.id) {
        Loaded::None => return None,
        Loaded::Unusable(why) => {
            return Some(format!(
                "the prefix change journal {} {why}; nothing moves until it is fixed",
                path.display()
            ));
        }
        Loaded::Usable(j) => j,
    };
    if finished(&j, game) {
        return None;
    }
    if let Ok(world) = World::load(ctx)
        && let Err(fail) = crate::prefix::rows::check(&j, &world, game)
    {
        return Some(format!(
            "the prefix change journal {} {fail}; nothing moves until it is fixed",
            path.display()
        ));
    }
    let shown = j
        .error
        .clone()
        .filter(|e| !e.is_empty())
        .or_else(|| busy_text(&j, &dir));
    Some(match shown {
        Some(e) => format!("{CHANGE_STOPPED} ({e})"),
        None => CHANGE_STOPPED.to_owned(),
    })
}

/// The name of the first game whose prefix change stopped half way and
/// whose journal names sandbox `sid`: as the sandbox it moves from or its
/// state's, or as a key or value of a row. Its rows are checked against
/// the config by sandbox name: renamed, the sandbox is no sandbox of the
/// config and the change cannot be finished. None when there is none, or
/// when the config's games cannot be read (the rename then meets its own
/// refusals).
pub fn unfinished_naming(ctx: &Ctx, sid: &str) -> Option<String> {
    let world = World::load(ctx).ok()?;
    world.games.iter().find_map(|game| {
        let Ok(Some(dir)) = GameDir::open(ctx, &game.id, false) else {
            return None;
        };
        let Loaded::Usable(j) = load(&dir, &game.id) else {
            return None;
        };
        (!finished(&j, game) && names(&j, sid)).then(|| game.name.clone())
    })
}

fn names(j: &SwitchFile, sid: &str) -> bool {
    let rows = [
        &j.others,
        &j.kept,
        &j.kept_why,
        &j.vaults,
        &j.roots,
        &j.aside,
    ];
    j.sandbox.as_deref() == Some(sid)
        || j.state_from.as_deref() == Some(sid)
        || rows
            .iter()
            .filter_map(|r| r.as_ref())
            .flat_map(|r| r.0.iter())
            .any(|(k, v)| k == sid || v == sid)
}

/// Whether the journal of `game` holds a detach not marked done: one
/// stopped after its config write runs in its shared prefix already and
/// waits only for its last step, which the same detach run again writes.
pub fn detach_open(ctx: &Ctx, game: &Game) -> bool {
    let Ok(Some(dir)) = GameDir::open(ctx, &game.id, false) else {
        return false;
    };
    matches!(load(&dir, &game.id), Loaded::Usable(j)
        if j.op == JournalOp::Detach && j.step != JournalStep::Done)
}

/// The wait on a leftover copy (`busy`), shown only when it has the form
/// of a copy's folder in the game folder; never opened.
fn busy_text(j: &SwitchFile, dir: &GameDir) -> Option<String> {
    let busy = j.busy.as_deref()?;
    crate::prefix::rows::partial_name(busy, &dir.path())
        .then(|| format!("an earlier copy still writes to {busy}"))
}

//! Whether a prefix may change now (R-PFX-04), with the locks held while
//! it changes: the global lock exclusive (no session starts or stops), no
//! session of this or of 0.10 runs, no sandbox Steam is open on the
//! desktop, and the prefix lock of every folder outside the sandboxes the
//! change touches is held by this process (no game runs there). podman
//! that does not answer refuses: no answer is never "nothing runs".

use std::path::PathBuf;

use podstage_proto::Code;

use super::folders::World;
use super::lock::{self, PrefixGuard};
use crate::error::{Error, Result};
use crate::games::model::{self, Game, Roots};
use crate::locks::{self, GlobalGuard, Mode, SESSION_WAIT};
use crate::podman::calls;
use crate::run::Ctx;
use crate::sandbox;

/// The prefix locks of a change, held until dropped. The global lock is
/// the caller's ([`global`]), taken before it read the config and the
/// journal and dropped after these.
pub(crate) struct Held {
    _prefixes: Vec<PrefixGuard>,
}

/// The global lock, exclusive: no session starts or stops, no other
/// change or seed runs. A switch or a delete takes it before it reads the
/// config or a journal and decides only under it: decided before, a call
/// that waited here plans from a world another change has changed since,
/// and runs the game on the wrong prefix, silently.
pub(crate) fn global(ctx: &Ctx) -> Result<GlobalGuard> {
    let held = locks::global(ctx, Mode::Exclusive, SESSION_WAIT).map_err(|e| {
        if e.code == Code::Busy {
            Error::new(
                Code::SessionRunning,
                "a session start or stop, a prefix change or a seed runs; try again when it ends",
            )
        } else {
            e
        }
    })?;
    crate::fsx::failpoint::reached("prefix global", &ctx.paths.data_dir);
    Ok(held)
}

/// The guard of a switch, under the global lock `_global`: no session at
/// all, no sandbox Steam open in any HOME of the config (it writes its
/// compatdata outside any session), and the prefix lock of each of
/// `folders` taken.
pub(crate) fn for_switch(
    ctx: &Ctx,
    _global: &GlobalGuard,
    world: &World,
    folders: &[PathBuf],
) -> Result<Held> {
    sandbox::require_no_session(ctx)?;
    for place in &world.places {
        sandbox::steam_closed(ctx, &place.sid, &place.home)?;
    }
    let mut prefixes = Vec::new();
    for folder in folders {
        prefixes.push(lock::take(ctx, folder)?);
    }
    Ok(Held {
        _prefixes: prefixes,
    })
}

/// What [`for_switch`] would refuse, asked without a lock taken: no
/// session, no sandbox Steam open, no game on any of `folders`. A check
/// before a write; the switch after it takes the guard and asks again.
pub(crate) fn check_switch(ctx: &Ctx, world: &World, folders: &[PathBuf]) -> Result<()> {
    sandbox::require_no_session(ctx)?;
    for place in &world.places {
        sandbox::steam_closed(ctx, &place.sid, &place.home)?;
    }
    for folder in folders {
        lock::refuse_held(ctx, folder)?;
    }
    Ok(())
}

/// The guard of [`super::delete`], under the global lock `_global`: no
/// running session that shows the game and no session of 0.10, no sandbox
/// Steam open in a sandbox that shows it, the prefix lock of the shared
/// prefix taken.
pub(crate) fn for_delete(
    ctx: &Ctx,
    _global: &GlobalGuard,
    world: &World,
    game: &Game,
) -> Result<Held> {
    let now = calls::running(ctx)?;
    if now.foreign {
        return Err(Error::new(
            Code::OtherSession,
            "a session of 0.10 runs and may use the prefix; stop it first",
        ));
    }
    let roots = Roots::resolve(&ctx.paths);
    for place in &world.places {
        let shows = model::shown(&world.cfg, &roots, &place.sid)?
            .iter()
            .any(|g| g.id == game.id);
        if !shows {
            continue;
        }
        if now.sessions.iter().any(|r| r.sid == place.sid) {
            return Err(Error::new(
                Code::SessionRunning,
                format!(
                    "{} is in the running session of {}; its prefix stays until it ends",
                    game.name, place.sid
                ),
            )
            .with("sandboxes", vec![place.sid.as_str()]));
        }
        sandbox::steam_closed(ctx, &place.sid, &place.home)?;
    }
    let prefixes = vec![lock::take(ctx, &world.s(&game.id))?];
    Ok(Held {
        _prefixes: prefixes,
    })
}

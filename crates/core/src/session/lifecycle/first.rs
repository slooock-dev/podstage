//! The game a session starts with: the one its start names, else the
//! sandbox's own (`autostart_app`, `autostart_game`). On Big Picture it is
//! the queued app the session's first launch starts
//! ([`crate::session::files::Queued`]), a game outside Steam by its
//! shortcut's id; on podstage's surface the launcher's autostart, which
//! knows no Steam game.
//!
//! Judged after the provisioning and the leave-out of the same start: a
//! game that is not installed, not shown or left out costs the start
//! nothing but a line. Handed to Steam all the same, it would open an error
//! or an install dialog over Big Picture.

use podstage_proto::GameId;

use crate::config::{Config, SandboxConfig, Surface};
use crate::error::Result;
use crate::games::model::Game;
use crate::library::{self, Named};
use crate::run::{Ctx, Progress};

use super::state::Record;

/// The launcher's autostart of a start that named `asked` (a library id):
/// the kept own game. A Steam game named leaves the sandbox's own.
pub(super) fn launcher(
    entry: &SandboxConfig,
    asked: Option<&str>,
    kept: &[Game],
) -> Option<GameId> {
    asked
        .and_then(library::own_id)
        .or_else(|| entry.autostart_game.clone())
        .filter(|id| kept.iter().any(|g| &g.id == id))
}

/// Queues the game of a play start on Big Picture in `record`, unless the
/// start queued an app itself (`session start --app`). `for_device`: a
/// device starts the session, which then ends with the game it names.
pub(super) fn queue(
    ctx: &Ctx,
    cfg: &Config,
    entry: &SandboxConfig,
    (asked, for_device): (Option<&str>, bool),
    kept: &[Game],
    record: &mut Record,
    progress: &dyn Progress,
) -> Result<()> {
    if record.app.is_some() || record.surface != Surface::Bigpicture || !entry.steam {
        return Ok(());
    }
    let named = match asked {
        Some(id) => library::named(id),
        None => own(entry),
    };
    let Some(named) = named else {
        return Ok(());
    };
    record.app = match &named {
        Named::Steam(appid) => {
            library::holds(ctx, cfg, &entry.name, *appid).then_some(u64::from(*appid))
        }
        Named::Own(id) => kept.iter().find(|g| &g.id == id).map(Game::id64),
    };
    record.ends_with_app = for_device && asked.is_some() && record.app.is_some();
    if record.app.is_none() {
        let game = match &named {
            Named::Steam(appid) => format!("the Steam game {appid}"),
            Named::Own(id) => id.to_string(),
        };
        let line =
            format!("the session starts without {game}: not installed, not shown or left out");
        log::info!("{}: {line}", entry.name);
        progress.step(&line);
    }
    Ok(())
}

/// What the sandbox starts with by itself; the config refuses both set.
fn own(entry: &SandboxConfig) -> Option<Named> {
    let app = entry.autostart_app.map(Named::Steam);
    app.or_else(|| entry.autostart_game.clone().map(Named::Own))
}

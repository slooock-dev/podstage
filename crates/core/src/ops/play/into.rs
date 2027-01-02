//! The game a stream ticket asks for in a session that already runs on Big
//! Picture (`StreamRequest.game`): a launch that starts Steam carries it as
//! its queued app ([`super::queued`]); a Steam that runs gets it here.
//!
//! Steam takes an order from a second `steam` through the fifo
//! `~/.steam/steam.pipe`, one shell-quoted command line each, and the host
//! writes the same line: `podman exec steam` would run what the HOME holds,
//! which the session can replace, outside the app's sandbox. The line holds
//! digits alone of what was asked.
//!
//! Nothing is started beside a game that runs or may run, nor while Steam
//! still comes up: it takes the line then and drops it, silently. Neither
//! fails the ticket: the stream is what was asked for first.
//!
//! A session that ends with its game ends with it no more once another one
//! goes into it: the end of the first would stop it under the second.

use std::ffi::OsStr;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use podstage_proto::{Code, Sid};

use crate::config::{Config, Surface};
use crate::error::{Error, Result};
use crate::fsx::{Opened, beneath};
use crate::games::model::{self, Roots};
use crate::library::{self, Named};
use crate::locks;
use crate::monitor;
use crate::run::Ctx;
use crate::runner::launch::{CONSOLE_LOG, STARTED};
use crate::session::Kind;
use crate::session::files::Queued;
use crate::session::state::{self, Record};

/// Steam's folder of links and its pipe, in a HOME.
const DOT_STEAM: &str = ".steam";
const PIPE: &str = "steam.pipe";
/// Steam's logs, in a HOME.
const LOGS: &str = ".local/share/Steam/logs";
/// The console log's first line of a run of Steam.
const RUN: &str = "Client version:";
/// How much of the console log's end is looked at: far more than the start
/// of Steam writes.
const TAIL: u64 = 1 << 20;

/// What `game` is to the Steam of the running session `record` of `sid`:
/// the id it launches. None without one, for a login and podstage's
/// surface, for an own game this start left out and a Steam game that is
/// not installed yet. `Code::Invalid` with the field `game` for one the
/// sandbox does not hold.
pub(super) fn asked(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    record: &Record,
    game: Option<&str>,
) -> Result<Option<u64>> {
    library::require(ctx, cfg, sid, game)?;
    let steam = record.kind == Kind::Play && record.surface == Surface::Bigpicture;
    let Some(named) = game.filter(|_| steam).and_then(library::named) else {
        return Ok(None);
    };
    let app = match named {
        Named::Steam(appid) => library::holds(ctx, cfg, sid, appid).then_some(u64::from(appid)),
        Named::Own(id) if record.kept.iter().any(|k| k == id.as_str()) => {
            let shown = model::shown(cfg, &Roots::resolve(&ctx.paths), sid)?;
            shown.iter().find(|g| g.id == id).map(model::Game::id64)
        }
        Named::Own(_) => None,
    };
    if app.is_none() {
        log::info!("{sid}: the game the stream asks for is not installed, or not in this session");
    }
    Ok(app)
}

/// What the next launch carries: `asked` in place of the session's
/// `pending` app, unless they are one.
pub(super) fn carried(asked: Option<u64>, pending: Option<Queued>) -> Option<Queued> {
    match asked {
        Some(app) if pending.is_none_or(|p| p.app != app) => Some(Queued {
            app,
            reports_end: false,
        }),
        _ => pending,
    }
}

/// Hands `app` to the Steam that runs in the session `record` of `sid`,
/// unless a game runs there or nothing says that none does.
pub(super) fn running(ctx: &Ctx, cfg: &Config, sid: &Sid, record: &Record, app: u64) {
    match monitor::steam_game(ctx, cfg, sid, record) {
        Ok(None) => {}
        Ok(Some(game)) => {
            log::info!("{sid}: {} runs, game {app} is not started", game.name);
            return;
        }
        Err(why) => {
            log::warn!("{sid}: {why}, game {app} is not started beside one that may run");
            return;
        }
    }
    if !up(&record.home) {
        log::info!("{sid}: Steam still starts, game {app} is not started");
        return;
    }
    if record.ends_with_app
        && record.app != Some(app)
        && let Err(e) = outlives(ctx, sid, record)
    {
        log::warn!("{sid}: game {app} is not started, the session ends with its first: {e}");
        return;
    }
    let line = format!("'~/.steam/root/ubuntu12_32/steam' 'steam://rungameid/{app}'\n");
    let wrote = beneath::open_dir(&record.home, Path::new(DOT_STEAM), false)
        .and_then(|dir| dir.write_fifo(OsStr::new(PIPE), line.as_bytes()));
    match wrote {
        Ok(()) => log::info!("{sid}: game {app} goes to the running Steam"),
        Err(e) => log::warn!("{sid}: game {app} is not started, Steam takes no order: {e}"),
    }
}

/// Takes the end with its game from the session `record` of `sid`, under
/// its lock: a stop for that end holds it too and judges the state again
/// (`lifecycle::stop_with_game`).
fn outlives(ctx: &Ctx, sid: &Sid, record: &Record) -> Result<()> {
    let _lock = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    let now = state::load_session(ctx, sid)?.filter(|r| r.owner == record.owner);
    let Some(mut now) = now else {
        return Err(Error::new(Code::NotRunning, "it stopped meanwhile"));
    };
    now.ends_with_app = false;
    state::save(ctx, sid, &now)
}

/// Whether the Steam of `home` ended its start: its console log says so
/// after its last run began, or no longer holds that beginning.
fn up(home: &Path) -> bool {
    let Ok(log) = tail(home) else {
        return false;
    };
    match log.rfind(RUN) {
        Some(run) => log[run..].contains(STARTED),
        None => true,
    }
}

/// The last [`TAIL`] bytes of the console log of `home`.
fn tail(home: &Path) -> io::Result<String> {
    let logs = beneath::open_dir(home, Path::new(LOGS), false)?;
    let Opened::Regular(mut file, meta) = logs.open_regular(OsStr::new(CONSOLE_LOG))? else {
        return Err(io::ErrorKind::NotFound.into());
    };
    file.seek(SeekFrom::Start(meta.len().saturating_sub(TAIL)))?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

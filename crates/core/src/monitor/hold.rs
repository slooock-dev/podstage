//! What `launch-when-ready` says of a session's queued game
//! (`launch.json`, F-MON-06): Steam holds it at a confirmation it may not
//! show on the stream, or, in a session that ends with it, it is over.
//!
//! Code in the session can write the file: it is read with no link
//! followed and bounded, `app` must be decimal digits, `state` one
//! this build knows, and `since` no earlier than this start (a file of an
//! earlier run names a launch of that run). Only a game the sandbox shows
//! is named, so a planted id names nothing else; a planted end is the end
//! of this session alone, which a game can have by ending.

use std::ffi::OsStr;
use std::path::Path;

use podstage_proto::Sid;
use podstage_proto::api::LaunchHold;
use podstage_proto::session_files::limits::LAUNCH_FILE_BYTES;
use podstage_proto::session_files::paths::{APP_SHARE, LAUNCH};
use podstage_proto::session_files::{LaunchFile, LaunchState};

use crate::config::Config;
use crate::fsx::beneath;
use crate::games::model::{self, Game, Roots};
use crate::run::Ctx;
use crate::session::state::Record;

/// A Steam id has at most 20 decimal digits (`u64::MAX`).
const APP_DIGITS: usize = 20;

/// The hold of the session `record` of `sid`; None without a valid one.
pub(super) fn read(ctx: &Ctx, cfg: &Config, sid: &Sid, record: &Record) -> Option<LaunchHold> {
    let (app, file) = said(ctx, sid, record)?;
    if file.state != LaunchState::Interstitial {
        return None;
    }
    Some(LaunchHold {
        name: shown(ctx, cfg, sid, |g| g.id64() == app).map(|g| g.name),
        app: file.app,
        state: file.state,
        since: file.since,
    })
}

/// Whether the game the session `record` of `sid` was started for is over.
pub(crate) fn ended(ctx: &Ctx, sid: &Sid, record: &Record) -> bool {
    said(ctx, sid, record)
        .is_some_and(|(app, file)| file.state == LaunchState::Ended && record.app == Some(app))
}

/// `launch.json` of this start, with its app; None for one that is missing
/// or does not read as such.
fn said(ctx: &Ctx, sid: &Sid, record: &Record) -> Option<(u64, LaunchFile)> {
    let app = Path::new(sid.as_str()).join(APP_SHARE);
    let share = beneath::find_dir(&ctx.paths.shares_dir(), &app).ok()??;
    let bytes = share
        .read_regular(OsStr::new(LAUNCH), LAUNCH_FILE_BYTES)
        .ok()??;
    let file: LaunchFile = serde_json::from_slice(&bytes).ok()?;
    let digits = !file.app.is_empty()
        && file.app.len() <= APP_DIGITS
        && file.app.bytes().all(|b| b.is_ascii_digit());
    let app: u64 = file.app.parse().ok().filter(|_| digits)?;
    (file.since >= record.started).then_some((app, file))
}

/// The own game of sandbox `sid` that `is` names.
pub(super) fn shown(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    is: impl Fn(&Game) -> bool,
) -> Option<Game> {
    let shown = model::shown(cfg, &Roots::resolve(&ctx.paths), sid)
        .map_err(|e| log::warn!("cannot read the games of {sid}: {}", e.detail))
        .ok()?;
    shown.into_iter().find(is)
}

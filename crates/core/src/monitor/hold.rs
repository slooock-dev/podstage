//! The launch hold of a session (`launch.json`, F-MON-06): the queued game
//! Steam holds at a confirmation it may not show on the stream, as
//! `launch-when-ready` writes it into the share dir.
//!
//! Code in the session can write the file: it is read with no link
//! followed and bounded, `app` must be decimal digits, `state` the one
//! this build knows, and `since` no earlier than this start (a file of an
//! earlier run names a launch of that run). Only a game the sandbox shows
//! is named, so a planted id names nothing else.

use std::ffi::OsStr;
use std::path::Path;

use podstage_proto::Sid;
use podstage_proto::api::LaunchHold;
use podstage_proto::session_files::limits::LAUNCH_FILE_BYTES;
use podstage_proto::session_files::paths::{APP_SHARE, LAUNCH};
use podstage_proto::session_files::{LaunchFile, LaunchState};

use crate::config::Config;
use crate::fsx::beneath;
use crate::games::model::{self, Roots};
use crate::run::Ctx;
use crate::session::state::Record;

/// A Steam id has at most 20 decimal digits (`u64::MAX`).
const APP_DIGITS: usize = 20;

/// The hold of the session `record` of `sid`; None without a valid one.
pub(super) fn read(ctx: &Ctx, cfg: &Config, sid: &Sid, record: &Record) -> Option<LaunchHold> {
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
    if file.state != LaunchState::Interstitial || file.since < record.started {
        return None;
    }
    Some(LaunchHold {
        name: name(ctx, cfg, sid, app),
        app: file.app,
        state: file.state,
        since: file.since,
    })
}

/// The game of the sandbox's shortcuts with the 64-bit id `app`; None for
/// a Steam app.
fn name(ctx: &Ctx, cfg: &Config, sid: &Sid, app: u64) -> Option<String> {
    let shown = model::shown(cfg, &Roots::resolve(&ctx.paths), sid)
        .map_err(|e| log::warn!("cannot read the games of {sid}: {}", e.detail))
        .ok()?;
    shown.into_iter().find(|g| g.id64() == app).map(|g| g.name)
}

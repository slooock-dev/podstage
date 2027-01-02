//! The queued app of a session (`session start --app`, F-CLI-21a, or the
//! game it starts with, `lifecycle::first`): the launch whose prepare
//! starts the session's app carries it, no later one. A ticket that asks
//! for another game sends that one in its place ([`super::into`]).
//!
//! A launch carries it while the start's marker says it has not gone out
//! (`state::launched`); a prepare the streamer answered as a new launch
//! sets the marker. A refused prepare and a resume (the streamer keeps the
//! running app and ignores the one sent) leave it for the next launch. So
//! does a prepare without an answer: it counts as not sent, and if the
//! streamer did start the app, the next new launch starts the game once
//! more (Steam's guards apply as to any launch). Two launches at once may
//! both carry it: the streamer starts the app for one of them only, the
//! other gets `in_use`.
//!
//! A browser ticket the streamer answered as launching
//! (`BrowserAnswer.launches`) counts as sent when it is answered, before
//! the page connects: the streamer launches at the page's start. A ticket
//! nobody redeems within its 30 s loses the queued app instead of
//! starting it twice. A ticket answered as joining leaves it; if the
//! session it joins ends before the page's start, that start launches
//! with the app and the next new launch starts the game once more.
//!
//! A new launch also removes `launch.json`: the hold belongs to the app
//! run that wrote it, which ended, and nothing of that run is left to
//! remove it. The new run's helper writes it seconds after the answer at
//! the earliest, once Steam's UI is up.

use std::ffi::OsStr;
use std::path::Path;

use podstage_proto::Sid;
use podstage_proto::session_files::paths::{APP_SHARE, LAUNCH};

use crate::config::Surface;
use crate::fsx::beneath;
use crate::run::Ctx;
use crate::session::Kind;
use crate::session::files::Queued;
use crate::session::state::{self, Record};

/// The app the next launch of the session `record` of `sid` carries: the
/// queued one of a Big Picture play session until a launch took it.
pub(super) fn pending(ctx: &Ctx, sid: &Sid, record: &Record) -> Option<Queued> {
    let queued = Queued {
        app: record.app?,
        reports_end: record.ends_with_app,
    };
    let steam = record.kind == Kind::Play && record.surface == Surface::Bigpicture;
    (steam && !state::launched(ctx, sid, &record.owner)).then_some(queued)
}

/// After a prepare or browser ticket that carried `carried`, answered as
/// a new launch when `launched` (`!PrepareAnswer.resumed`,
/// `BrowserAnswer.launches`): a new launch removes the hold of the run
/// before and marks the queued app as gone out. A marker that cannot be
/// written is a warning: the next launch carries the app again.
pub(super) fn sent(ctx: &Ctx, sid: &Sid, record: &Record, carried: Option<Queued>, launched: bool) {
    if !launched {
        return;
    }
    drop_hold(ctx, sid);
    if carried.is_none() {
        return;
    }
    if let Err(e) = state::set_launched(ctx, sid, &record.owner) {
        log::warn!("{sid}: the queued app stays queued, the next launch starts it again: {e}");
    }
}

/// Removes `launch.json` of `sid`'s share dir (its app folder), a link
/// there as a link. A
/// removal that fails is a warning: the state then hides the hold only
/// while no stream runs.
fn drop_hold(ctx: &Ctx, sid: &Sid) {
    let app = Path::new(sid.as_str()).join(APP_SHARE);
    let share = beneath::find_dir(&ctx.paths.shares_dir(), &app);
    let removed = match share {
        Ok(Some(share)) => share.remove(OsStr::new(LAUNCH)).map(|_| ()),
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(e) = removed {
        log::warn!("{sid}: the launch hold of the last app run stays: {e}");
    }
}

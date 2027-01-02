//! Steam started for the orders of its games: a session of the sandbox
//! with nobody connected and nothing to play ([`Kind::Orders`]), its app
//! launched at once. `ops::steam` decides when, and ends it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Sid;
use podstage_proto::api::{StartRequest, Started, Surface as ApiSurface};
use podstage_proto::host::{Audio, Mode, Peer, PrepareRequest};

use crate::error::Result;
use crate::podman::argv::{Host, Parts};
use crate::run::{Caller, Ctx, Progress};
use crate::session::files::{self, App};
use crate::session::hostlink::Link;
use crate::session::keys::Keys;
use crate::session::{Kind, apps};

use super::{Purpose, open};

/// The size of a picture nobody sees: Steam's own windows fit it.
const MODE: Mode = Mode {
    width: 1280,
    height: 800,
    fps: 30,
    fps_millihz: None,
};
const AUDIO: Audio = Audio {
    channels: 2,
    mask: 3,
};
const CONNECT_WAIT: Duration = Duration::from_secs(5);
/// A launch answers once the compositor and the app are up.
const LAUNCH_WAIT: Duration = Duration::from_secs(75);

/// Where Steam at work on orders writes its games.
#[derive(Debug, Clone, Copy)]
pub enum Work<'a> {
    /// Into this folder of the host, bound over the HOME's own `steamapps`
    /// ([`Parts::installs_to`]): none of the HOME's shares shows then.
    Folder(&'a Path),
    /// Into the HOME, with the desktop's games provisioned as for a play
    /// start, or Steam would find them broken and load them itself. Of
    /// those it can write these folders ([`Parts::updating`]).
    Home(&'a [PathBuf]),
}

impl Work<'_> {
    pub(super) fn folder(self) -> Option<PathBuf> {
        match self {
            Work::Folder(steamapps) => Some(steamapps.to_path_buf()),
            Work::Home(_) => None,
        }
    }

    pub(super) fn on(self, parts: Parts) -> Parts {
        match self {
            Work::Folder(steamapps) => parts.installs_to(steamapps.to_path_buf()),
            Work::Home(games) => parts.updating(games.to_vec()),
        }
    }
}

/// [`orders_on`] on this host.
pub fn orders(ctx: &Ctx, sid: &Sid, work: Work<'_>, progress: &dyn Progress) -> Result<Started> {
    orders_on(ctx, sid, work, progress, &Host::this(ctx))
}

/// Starts the Steam of `sid` for orders: the gates and locks of a play
/// start, refused (`Code::Blocked`) beside any other session. No Steam of
/// the desktop is closed, no game of podstage is mounted, no LAN joined,
/// and the streamer gets no device: nobody can resume this launch. A launch
/// that fails stops the session again.
pub fn orders_on(
    ctx: &Ctx,
    sid: &Sid,
    work: Work<'_>,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    let req = StartRequest {
        sandbox: sid.clone(),
        resolution: Some(format!("{}x{}@{}", MODE.width, MODE.height, MODE.fps)),
        surface: Some(ApiSurface::Bigpicture),
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
        leave_out_taken_over: false,
        game: None,
    };
    let purpose = Purpose {
        kind: Kind::Orders,
        remember: false,
        work: Some(work),
        ..Purpose::PLAY
    };
    let started = open(ctx, Caller::Local, &req, purpose, progress, on)?;
    match launch(ctx, sid, &started.container) {
        Ok(()) => Ok(started),
        Err(e) => {
            if let Err(stop) = super::stop(ctx, sid, Some(started.since)) {
                log::warn!("{sid}: the session of a failed launch stays: {stop}");
            }
            Err(e)
        }
    }
}

fn launch(ctx: &Ctx, sid: &Sid, container: &str) -> Result<()> {
    let mut link = Link::connect(&ctx.paths.share_dir(sid), CONNECT_WAIT)?;
    link.set_timeout(LAUNCH_WAIT);
    link.hello()?;
    link.prove(ctx, container)?;
    link.prepare(PrepareRequest {
        id: 0,
        device: None,
        app_id: apps::app_id(sid),
        mode: MODE,
        // Thrown away: nobody gets a way into this stream.
        keys: Keys::new()?.wire(),
        audio: AUDIO,
        hdr: false,
        bitrate_kbps: None,
        app: Some(files::app_command(App::Orders, None)),
        own_guide: false,
        sealed: false,
        lets_in: false,
        beside: None,
        peer: Peer::Loopback,
    })
    .map(drop)
}

//! Updates of the games of the desktop's Steam, by a sandbox that writes
//! its libraries (`library_rw`). The run is the one for a game in the HOME;
//! of the desktop's libraries it writes the folders of the ordered games and
//! that of Steam's redistributables alone.
//!
//! podstage writes two things of the desktop's Steam, both in the manifest
//! of the ordered game and only while that Steam is closed: that an update
//! is required, before the run, so that no half updated game starts there,
//! and after it the version that is installed. Nothing is installed or
//! removed there.

use std::path::{Path, PathBuf};

use podstage_proto::api::{LibraryUpdate, SteamAction, SteamPlace};
use podstage_proto::{Code, Sid};

use super::{Seat, desktop_open, installed};
use crate::config::{self, Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::library;
use crate::run::Ctx;
use crate::sandbox::{compat, provision};
use crate::steam::acf::{FULLY_INSTALLED, UPDATE_REQUIRED};
use crate::steam::installed::Steamapps;
use crate::steam::libraries::{self, InstalledApp, Libraries, REDISTRIBUTABLES};
use crate::steam::orders::{self, Order};
use crate::steam::owned::{self, Owned};
use crate::steam::shared::{self, Place};

/// Which games of the desktop's Steam a sandbox may update.
pub(super) struct Desk<'a> {
    ctx: &'a Ctx,
    entry: &'a SandboxConfig,
    home: &'a Path,
    owned: &'a Owned,
    writes: bool,
}

impl<'a> Desk<'a> {
    /// With a shared folder a run has that in place of the HOME's
    /// `steamapps`, and the desktop's games are not in it.
    pub(super) fn of(
        ctx: &'a Ctx,
        place: &Place,
        entry: &'a SandboxConfig,
        home: &'a Path,
        owned: &'a Owned,
    ) -> Desk<'a> {
        Desk {
            ctx,
            entry,
            home,
            owned,
            writes: entry.library_rw && matches!(place, Place::Home),
        }
    }

    /// `app` of a desktop's library is one the sandbox shows and its
    /// account owns, on the public branch, and the desktop's Steam has not
    /// begun an update: its half download belongs to files that would be
    /// others then. The sandbox's Steam loads the files it would install
    /// itself: with a DLC the account lacks it would take that one's away,
    /// and with Proton on one side alone swap the build for Windows for the
    /// one for Linux ([`compat::same_files`]). A folder that is a link is not written.
    pub(super) fn takes(&self, app: &InstalledApp) -> bool {
        let as_left = app.state_flags & !UPDATE_REQUIRED == FULLY_INSTALLED;
        let shown = self.entry.apps.is_empty() || self.entry.apps.contains(&app.appid);
        let game = self.owned.games.get(&app.appid);
        let whole = || {
            let at = Steamapps::holding(app);
            let dlcs = at.dlcs(app.appid);
            !at.begun(app.appid)
                && at.has_folder(&app.installdir)
                && dlcs.is_some_and(|d| d.is_subset(&self.owned.licensed))
        };
        self.writes
            && shown
            && as_left
            && !app.is_tool
            && app.public_branch
            && app.buildid != 0
            && game.is_some_and(|game| self.same_files(app.appid, game.linux))
            && whole()
    }

    fn same_files(&self, appid: u32, linux: bool) -> bool {
        let user = self.ctx.paths.home.as_deref();
        let root = user.and_then(|user| libraries::find_steam_root(user).ok().flatten());
        root.is_some_and(|root| compat::same_files(self.home, &root, appid, linux))
    }
}

/// An update of each game of the desktop that `seat` may update and where
/// one waits; of `only` alone if that is named.
pub(super) fn updates(
    ctx: &Ctx,
    cfg: &Config,
    place: &Place,
    seat: &Seat<'_>,
    only: Option<u32>,
) -> Result<Vec<Order>> {
    if !seat.entry.library_rw {
        return Ok(Vec::new());
    }
    let owned = owned::read(&seat.home)?;
    let desk = Desk::of(ctx, place, seat.entry, &seat.home, &owned);
    let found = installed(ctx, place, seat)?;
    let apps: Vec<&InstalledApp> = found
        .elsewhere
        .values()
        .filter(|(at, _)| *at == SteamPlace::Desktop)
        .map(|(_, app)| app)
        .filter(|app| only.is_none_or(|only| app.appid == only))
        .filter(|app| !found.here.contains_key(&app.appid))
        .collect();
    let builds = library::builds(ctx, cfg, apps.iter().copied());
    Ok(apps
        .into_iter()
        .filter(|app| library::update(app, &builds) == Some(LibraryUpdate::Waiting))
        .filter(|app| desk.takes(app))
        .map(|app| {
            Order::new(
                SteamAction::Update,
                seat.sid(),
                app.appid,
                &app.name,
                &app.installdir,
            )
        })
        .collect())
}

/// What is to be done for an order of a game of the desktop.
pub(super) enum Now {
    /// The sandbox may not update it, or that cannot be told (logged).
    Refused,
    /// It is up to date: another Steam was faster.
    Current,
    /// It waits for an update: for the named build, or for one of which no
    /// number above its own is known.
    Waits(Box<InstalledApp>, Option<u64>),
}

pub(super) fn now(ctx: &Ctx, cfg: &Config, sid: &Sid, home: &Path, appid: u32) -> Now {
    let read = || -> Result<Now> {
        let place = shared::place(ctx, cfg)?;
        let owned = owned::read(home)?;
        let libs = libraries::host(ctx)?;
        let entry = cfg.sandboxes.iter().find(|s| &s.name == sid);
        let (Some(entry), Some(app)) = (entry, find(&libs, appid)) else {
            return Ok(Now::Refused);
        };
        if !Desk::of(ctx, &place, entry, home, &owned).takes(app) {
            return Ok(Now::Refused);
        }
        // The flag may be this order's own, from a run before: the build is
        // asked for whatever it says.
        let plain = InstalledApp {
            state_flags: FULLY_INSTALLED,
            ..app.clone()
        };
        let builds = library::builds(ctx, cfg, std::iter::once(&plain));
        if library::update(app, &builds) != Some(LibraryUpdate::Waiting) {
            return Ok(Now::Current);
        }
        let named = Steamapps::holding(app).target(appid);
        let wanted = named.max(builds.get(&appid).copied());
        let wanted = wanted.filter(|build| *build > app.buildid);
        Ok(Now::Waits(Box::new(app.clone()), wanted))
    };
    read().unwrap_or_else(|e| {
        log::warn!("{sid}: app {appid} of the desktop: {e}");
        Now::Refused
    })
}

/// `appid` in the desktop's libraries.
fn find(libs: &Libraries, appid: u32) -> Option<&InstalledApp> {
    let theirs = libs.folders.iter().filter(|l| !libs.is_shared(&l.path));
    let mut apps = theirs.flat_map(|lib| &lib.apps);
    apps.find(|app| app.appid == appid)
}

/// What a run writes of the desktop's libraries: the folders of the games
/// `orders` update there, and that of Steam's redistributables, of which
/// any install or update can need more than is there.
pub(super) fn folders(ctx: &Ctx, orders: &[Order]) -> Result<Vec<PathBuf>> {
    let libs = libraries::host(ctx)?;
    let ids = orders.iter().map(|o| o.appid).chain([REDISTRIBUTABLES]);
    Ok(ids
        .filter_map(|appid| find(&libs, appid))
        .map(InstalledApp::folder)
        .collect())
}

/// Changes while Steam writes the folder of a game of `orders`. Reads
/// every name in them.
pub(super) fn touched(ctx: &Ctx, orders: &[Order]) -> u64 {
    let Ok(libs) = libraries::host(ctx) else {
        return 0;
    };
    let apps = orders.iter().filter_map(|o| find(&libs, o.appid));
    apps.fold(0, |sum, app| {
        sum.rotate_left(1) ^ Steamapps::holding(app).touched(&app.installdir)
    })
}

/// Asks the sandbox's Steam for the update of `app` to `wanted`, under the
/// sandbox's session lock with every Steam off.
pub(super) fn ask(ctx: &Ctx, order: &Order, app: &InstalledApp, wanted: Option<u64>) -> Result<()> {
    Steamapps::holding(app).flag(app.appid)?;
    provision::for_update(ctx, &order.sandbox, app.appid, order.base)?;
    let before = order.wanted.filter(|_| order.base == Some(app.buildid));
    orders::change(ctx, order.appid, order.action, |o| {
        o.base = Some(app.buildid);
        o.wanted = wanted.max(before);
    })
}

/// Tells the desktop's manifest which version the run left. False, and
/// nothing written, once the desktop's Steam is open: it has its manifests
/// in its hands. An error when that manifest is not the one the order began
/// with.
pub(super) fn told(ctx: &Ctx, home: &Path, order: &Order) -> Result<bool> {
    let libs = libraries::host(ctx)?;
    let as_left = |app: &&InstalledApp| {
        order.base == Some(app.buildid) && app.state_flags & !UPDATE_REQUIRED == FULLY_INSTALLED
    };
    let app = find(&libs, order.appid).filter(as_left).ok_or_else(|| {
        Error::new(
            Code::Invalid,
            format!("app {}: another Steam changed it meanwhile", order.appid),
        )
    })?;
    let at = Steamapps::holding(app);
    // Before the last look at that Steam: a large game takes a while.
    at.flush()?;
    if config::load(ctx).map_or(true, |cfg| desktop_open(ctx, &cfg)) {
        return Ok(false);
    }
    at.take_version(order.appid, &Steamapps::of(&Place::Home, home))?;
    Ok(true)
}

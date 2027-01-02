//! Steam's games of a signed-in sandbox: what its account owns, and the
//! orders to install, update and remove them. An order is a line in a file
//! ([`orders`]); [`run`] works on it while nobody plays.
//!
//! An order is refused here for what is known without Steam: no sign-in, a
//! game the account does not own, no space. What Steam finds out later
//! fails the order with a sentence.

use std::collections::BTreeMap;
use std::path::PathBuf;

use podstage_proto::api::{
    LibraryUpdate, SteamAction, SteamGame, SteamGames, SteamOrder, SteamOrderRequest,
    SteamOrderState, SteamPlace, SteamRun, SteamWait, SteamWork,
};
use podstage_proto::host::StreamPhase;
use podstage_proto::{Code, Sid};

use crate::config::{self, Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::lease;
use crate::library;
use crate::locks;
use crate::run::Ctx;
use crate::sandbox::hostlogin;
use crate::session::way;
use crate::steam::installed::{self, Steamapps};
use crate::steam::libraries::{self, InstalledApp};
use crate::steam::orders::{self, Order};
use crate::steam::owned::{self, OwnedGame};
use crate::steam::procs;
use crate::steam::shared::{self, Place, SPARE_BYTES};

mod art;
mod desktop;
pub mod run;

pub use art::art;
use desktop::Desk;

/// A sandbox signed in to Steam.
struct Seat<'a> {
    entry: &'a SandboxConfig,
    home: PathBuf,
}

impl Seat<'_> {
    fn sid(&self) -> &Sid {
        &self.entry.name
    }
}

/// Every sandbox signed in to Steam, in the config's order.
fn signed_in<'a>(ctx: &Ctx, cfg: &'a Config) -> Vec<Seat<'a>> {
    library::signed_in(ctx, cfg)
        .map(|(entry, home)| Seat { entry, home })
        .collect()
}

fn no_login(what: impl Into<String>) -> Error {
    Error::new(Code::NoLogin, what.into())
}

/// The seat of `asked`, None for a sandbox that is not signed in.
/// `Code::Invalid`, field `sandbox`, for an unknown one.
fn seat_of<'a, 's>(
    cfg: &Config,
    seats: &'s [Seat<'a>],
    asked: &Sid,
) -> Result<Option<&'s Seat<'a>>> {
    if !cfg.sandboxes.iter().any(|s| &s.name == asked) {
        return Err(config::field("sandbox", "no sandbox has this name"));
    }
    Ok(seats.iter().find(|s| s.sid() == asked))
}

/// The seat whose games a list shows: of `asked`, `Code::Invalid` with
/// field `sandbox` for one that is not signed in, else the first, if any.
fn seat_shown<'a, 's>(
    cfg: &Config,
    seats: &'s [Seat<'a>],
    asked: Option<&Sid>,
) -> Result<Option<&'s Seat<'a>>> {
    let Some(asked) = asked else {
        return Ok(seats.first());
    };
    match seat_of(cfg, seats, asked)? {
        Some(seat) => Ok(Some(seat)),
        None => Err(config::field("sandbox", "is not signed in to Steam")),
    }
}

/// What is installed for one seat, by app id.
struct Installed {
    /// At the place podstage installs to.
    here: BTreeMap<u32, InstalledApp>,
    /// Elsewhere, where podstage installs and removes nothing.
    elsewhere: BTreeMap<u32, (SteamPlace, InstalledApp)>,
}

/// The games of `seat` at `place`, and those its sessions find in a library
/// of the desktop or, with a shared place, in their own HOME.
fn installed(ctx: &Ctx, place: &Place, seat: &Seat<'_>) -> Result<Installed> {
    let by_id = |apps: Vec<InstalledApp>| apps.into_iter().map(|a| (a.appid, a)).collect();
    let here: BTreeMap<u32, InstalledApp> = by_id(Steamapps::of(place, &seat.home).apps()?);
    let mut elsewhere = BTreeMap::new();
    let libs = libraries::host(ctx)?;
    for lib in libs.folders.iter().filter(|l| !libs.is_shared(&l.path)) {
        for app in &lib.apps {
            // Of an app in two libraries the first counts, as for a share.
            elsewhere
                .entry(app.appid)
                .or_insert_with(|| (SteamPlace::Desktop, app.clone()));
        }
    }
    if matches!(place, Place::Shared(_)) {
        for app in Steamapps::of(&Place::Home, &seat.home).apps()? {
            elsewhere.insert(app.appid, (SteamPlace::Sandbox, app));
        }
    }
    Ok(Installed { here, elsewhere })
}

fn kind_of(place: &Place) -> SteamPlace {
    match place {
        Place::Shared(_) => SteamPlace::Shared,
        Place::Home => SteamPlace::Sandbox,
    }
}

/// The games the account of `sandbox` owns ([`seat_shown`]), of the first
/// sandbox signed in to Steam without one. Empty, never an error, on a host
/// without one.
pub fn games(ctx: &Ctx, sandbox: Option<&Sid>) -> Result<SteamGames> {
    let cfg = config::load(ctx)?;
    let seats = signed_in(ctx, &cfg);
    let place = shared::place(ctx, &cfg)?;
    let seat = seat_shown(&cfg, &seats, sandbox)?;
    let mut out = SteamGames {
        sandbox: seat.map(|s| s.sid().clone()),
        sandboxes: seats.iter().map(|s| s.sid().clone()).collect(),
        place: kind_of(&place),
        free_bytes: None,
        spare_bytes: SPARE_BYTES,
        games: Vec::new(),
        unnamed: 0,
    };
    let Some(seat) = seat else {
        return Ok(out);
    };
    let owned = owned::read(&seat.home)?;
    let found = installed(ctx, &place, seat)?;
    let apps = found.here.values();
    let apps = apps.chain(found.elsewhere.values().map(|(_, app)| app));
    let builds = library::builds(ctx, &cfg, apps);
    let desk = Desk::of(ctx, &place, seat.entry, &seat.home, &owned);
    out.free_bytes = Steamapps::of(&place, &seat.home).free();
    out.unnamed = owned.unnamed;
    out.games = owned
        .games
        .iter()
        .map(|(appid, game)| view(&cfg, &place, seat, (&found, &builds, &desk), *appid, game))
        .collect();
    out.games
        .sort_by_cached_key(|g| (g.name.to_lowercase(), g.appid));
    Ok(out)
}

fn view(
    cfg: &Config,
    place: &Place,
    seat: &Seat<'_>,
    (found, builds, desk): (&Installed, &library::Builds, &Desk<'_>),
    appid: u32,
    game: &OwnedGame,
) -> SteamGame {
    let here = found.here.get(&appid).map(|app| (kind_of(place), app));
    let at = here.or_else(|| found.elsewhere.get(&appid).map(|(p, app)| (*p, app)));
    let counted = at.and_then(|(_, app)| app.size_on_disk).filter(|n| *n > 0);
    let sandboxes = match at {
        None => Vec::new(),
        Some((SteamPlace::Sandbox, _)) => vec![seat.sid().clone()],
        Some(_) => library::selecting(cfg, appid),
    };
    let update = at.and_then(|(_, app)| library::update(app, builds));
    let on_desktop = at.filter(|(p, _)| *p == SteamPlace::Desktop);
    let waits = update == Some(LibraryUpdate::Waiting);
    SteamGame {
        appid,
        name: game.name.clone(),
        size_bytes: counted.or(game.bytes),
        size_estimated: counted.is_none() && game.bytes.is_some(),
        linux: game.linux,
        installed: at.is_some(),
        place: at.map(|(p, _)| p),
        update,
        removable: here.is_some(),
        updatable: here.is_some() || waits && on_desktop.is_some_and(|(_, a)| desk.takes(a)),
        prefix: installed::has_prefix(&seat.home, appid),
        art: art::has(&seat.home, appid),
        sandboxes,
    }
}

/// Takes an order and answers the list with it. `Code::NoLogin` without a
/// signed-in sandbox, `Code::Invalid` with the field for a request that
/// does not fit (an unknown sandbox, several signed-in ones and none named,
/// a game that is installed already, or to be changed and not at the place,
/// but for an update that [`desktop`] takes), `Code::NotFound` for a game the
/// account does not own, `Code::NoSpace` with what an install needs.
pub fn order(ctx: &Ctx, ask: &SteamOrderRequest) -> Result<SteamWork> {
    let cfg = config::load(ctx)?;
    let seats = signed_in(ctx, &cfg);
    let seat = match &ask.sandbox {
        Some(asked) => seat_of(&cfg, &seats, asked)?
            .ok_or_else(|| no_login(format!("{asked} is not signed in to Steam")))?,
        None => match seats.as_slice() {
            [] => return Err(no_login("no sandbox is signed in to Steam")),
            [one] => one,
            _ => {
                return Err(config::field(
                    "sandbox",
                    "several sandboxes are signed in to Steam: name one",
                ));
            }
        },
    };
    if ask.prefix && ask.action != SteamAction::Remove {
        return Err(config::field("prefix", "only a remove takes the prefix"));
    }
    let place = shared::place(ctx, &cfg)?;
    let new = match (ask.action, ask.appid) {
        (SteamAction::Install, Some(appid)) => vec![install(ctx, &place, seat, appid)?],
        (SteamAction::Remove, Some(appid)) => {
            let of = of_installed(&place, seat, SteamAction::Remove, appid);
            let mut order = match of {
                Ok(order) => order,
                Err(e) => cut_short(ctx, seat, appid)?.ok_or(e)?,
            };
            order.prefix = ask.prefix;
            vec![order]
        }
        (SteamAction::Update, Some(appid)) => {
            match of_installed(&place, seat, SteamAction::Update, appid) {
                Ok(order) => vec![order],
                Err(e) => match desktop::updates(ctx, &cfg, &place, seat, Some(appid))? {
                    none if none.is_empty() => return Err(e),
                    one => one,
                },
            }
        }
        (SteamAction::Update, None) => {
            let mut all = updates(&place, seat)?;
            all.extend(desktop::updates(ctx, &cfg, &place, seat, None)?);
            all
        }
        (SteamAction::Install | SteamAction::Remove, None) => {
            return Err(config::field("appid", "the game is missing"));
        }
        (SteamAction::Other(_), _) => {
            return Err(config::field("action", "install, update or remove"));
        }
    };
    orders::add(ctx, new)?;
    work(ctx, false)
}

fn install(ctx: &Ctx, place: &Place, seat: &Seat<'_>, appid: u32) -> Result<Order> {
    let owned = owned::read(&seat.home)?;
    let game = owned.games.get(&appid).ok_or_else(|| {
        Error::new(
            Code::NotFound,
            format!("the account of {} owns no game {appid}", seat.sid()),
        )
    })?;
    let found = installed(ctx, place, seat)?;
    let at = Steamapps::of(place, &seat.home);
    let there = at.status(appid).is_some_and(|s| s.installed());
    if there || found.elsewhere.contains_key(&appid) {
        return Err(config::field("appid", "the game is installed already"));
    }
    if let Some(other) = at.user_of(&game.installdir, appid) {
        return Err(config::field(
            "appid",
            format!("another game uses its folder: {other}"),
        ));
    }
    let needs = game.bytes.unwrap_or(0).saturating_sub(at.loaded(appid));
    // What the orders before this one still load is as good as gone.
    let others: u64 = orders::load(ctx)?
        .iter()
        .filter(|o| o.open() && !o.dropped && o.appid != appid)
        .filter(|o| o.action == SteamAction::Install)
        .map(|o| {
            o.bytes
                .unwrap_or(0)
                .saturating_sub(o.done_bytes.unwrap_or(0))
        })
        .fold(0, u64::saturating_add);
    room(&at, needs, others)?;
    let mut order = Order::new(
        SteamAction::Install,
        seat.sid(),
        appid,
        &game.name,
        &game.installdir,
    );
    order.bytes = game.bytes;
    Ok(order)
}

/// Refuses an install of `needs` bytes beside `others` that are on their
/// way, unless [`SPARE_BYTES`] stay free. Space that cannot be read refuses
/// nothing: Steam then says itself that a disk is full.
fn room(at: &Steamapps, needs: u64, others: u64) -> Result<()> {
    let Some(free) = at.free() else {
        return Ok(());
    };
    let needs = needs.saturating_add(others).saturating_add(SPARE_BYTES);
    if free >= needs {
        return Ok(());
    }
    Err(Error::new(
        Code::NoSpace,
        format!("the install needs {needs} bytes, {free} are free"),
    )
    .with("need_bytes", needs)
    .with("free_bytes", free))
}

/// An order for a game at the place, one that was cut short included.
fn of_installed(place: &Place, seat: &Seat<'_>, action: SteamAction, appid: u32) -> Result<Order> {
    let why = match action {
        SteamAction::Update => {
            "podstage did not install this game, and no update of it waits that \
             the sandbox may write to the desktop's library"
        }
        _ => "podstage did not install this game",
    };
    let missing = || config::field("appid", why);
    let at = Steamapps::of(place, &seat.home);
    let (name, installdir) = at.names(appid).ok_or_else(missing)?;
    if action == SteamAction::Update && !at.status(appid).is_some_and(|s| s.installed()) {
        return Err(missing());
    }
    Ok(Order::new(action, seat.sid(), appid, &name, &installdir))
}

/// The remove of `appid` that failed between the manifest and the folder:
/// the order alone still knows the folder.
fn cut_short(ctx: &Ctx, seat: &Seat<'_>, appid: u32) -> Result<Option<Order>> {
    let failed = orders::load(ctx)?
        .into_iter()
        .find(|o| o.appid == appid && o.action == SteamAction::Remove && &o.sandbox == seat.sid());
    Ok(failed.map(|o| Order::new(o.action, &o.sandbox, appid, &o.name, &o.installdir)))
}

/// An update of every game at the place, none of one that is being
/// installed.
fn updates(place: &Place, seat: &Seat<'_>) -> Result<Vec<Order>> {
    let at = Steamapps::of(place, &seat.home);
    let installed = |appid| at.status(appid).is_some_and(|s| s.installed());
    Ok(at
        .apps()?
        .iter()
        .filter(|a| !a.is_tool && installed(a.appid))
        .map(|a| {
            Order::new(
                SteamAction::Update,
                seat.sid(),
                a.appid,
                &a.name,
                &a.installdir,
            )
        })
        .collect())
}

/// Whether the game of the order of `appid` is installed; None when that is
/// not known.
fn installed_now(ctx: &Ctx, appid: u32) -> Option<bool> {
    let orders = orders::load(ctx).ok()?;
    let order = orders.iter().find(|o| o.appid == appid)?;
    let cfg = config::load(ctx).ok()?;
    let entry = cfg.sandboxes.iter().find(|s| s.name == order.sandbox)?;
    let home = cfg.home_dir(&ctx.paths, entry).ok()?;
    let at = Steamapps::of(&shared::place(ctx, &cfg).ok()?, &home);
    Some(at.status(appid)?.installed())
}

/// Takes the order of `appid` away and answers the rest. What a run loaded
/// for an install goes too, once no Steam writes it ([`run`]), but not a
/// game that is installed by now. `Code::NotFound` without such an order,
/// `Code::Busy` while the game is being removed.
pub fn cancel(ctx: &Ctx, appid: u32) -> Result<SteamWork> {
    let whole = installed_now(ctx, appid).unwrap_or(false);
    let mut refused = None;
    orders::alter(ctx, |orders| {
        let Some(at) = orders.iter().position(|o| o.appid == appid && !o.dropped) else {
            refused = Some(Error::new(
                Code::NotFound,
                format!("app {appid} has no order"),
            ));
            return;
        };
        let order = &mut orders[at];
        match order.action {
            SteamAction::Remove if order.state == SteamOrderState::Running => {
                refused = Some(Error::new(Code::Busy, "the game is being removed"));
            }
            SteamAction::Install if order.begun && !whole => order.dropped = true,
            _ => {
                orders.remove(at);
            }
        }
    })?;
    match refused {
        Some(e) => Err(e),
        None => work(ctx, false),
    }
}

/// The orders and what works on them; None while there is nothing to say,
/// as on a host where nobody ordered anything. `session`: a session of this
/// host runs or starts.
pub fn state(ctx: &Ctx, session: bool) -> Option<SteamWork> {
    if !orders::any(ctx) && !way::working(ctx) {
        return None;
    }
    work(ctx, session)
        .map_err(|e| log::warn!("the orders for Steam's games are not read: {e}"))
        .ok()
}

fn work(ctx: &Ctx, session: bool) -> Result<SteamWork> {
    let orders = orders::load(ctx)?;
    let (run, sandbox) = phase(ctx);
    let waits = match (run, next(&orders)) {
        (SteamRun::Off, Some(next)) => {
            let cfg = config::load(ctx)?;
            Some(if session || locks::steam_way_asked(ctx) {
                SteamWait::Session
            } else if sandbox_open(ctx, &cfg, &next.sandbox, false) {
                SteamWait::SandboxSteam
            } else if !next.removes() && desktop_open(ctx, &cfg) {
                SteamWait::DesktopSteam
            } else {
                SteamWait::Soon
            })
        }
        _ => None,
    };
    Ok(SteamWork {
        run,
        sandbox,
        waits,
        orders: orders.iter().filter(|o| !o.dropped).map(line).collect(),
    })
}

fn line(o: &Order) -> SteamOrder {
    SteamOrder {
        appid: o.appid,
        name: o.name.clone(),
        action: o.action,
        sandbox: o.sandbox.clone(),
        state: o.state,
        prefix: o.prefix,
        done_bytes: o.done_bytes,
        total_bytes: o.total_bytes,
        why: o.why.clone(),
    }
}

/// What the run does, read from its session.
fn phase(ctx: &Ctx) -> (SteamRun, Option<Sid>) {
    let Some((sid, record)) = way::runs(ctx).ok().and_then(|r| r.into_iter().next()) else {
        return (SteamRun::Off, None);
    };
    let up = record.container.is_some() && way::phase(ctx, &sid) == Some(StreamPhase::Starting);
    let run = match (locks::steam_way_asked(ctx), up) {
        (true, _) => SteamRun::Ending,
        (false, true) => SteamRun::Running,
        (false, false) => SteamRun::Starting,
    };
    (run, Some(sid))
}

/// The desktop's Steam runs, or that cannot be told. Nothing is loaded
/// then: podstage closes it for a person who wants to play, never for this.
fn desktop_open(ctx: &Ctx, cfg: &Config) -> bool {
    procs::desktop_steam_open(ctx, &hostlogin::sandbox_homes(ctx, cfg)).possible()
}

/// A Steam of a sandbox is open on the desktop, or about to be, that has
/// the place's manifests in its hands: the one of `sid`, and of a shared
/// place, into which every sandbox has links, any. `runs`: the work's own
/// Steam of `sid` runs, which is none on the desktop.
fn sandbox_open(ctx: &Ctx, cfg: &Config, sid: &Sid, runs: bool) -> bool {
    let shared = || matches!(shared::place(ctx, cfg), Ok(Place::Shared(_)));
    let open = |entry: &SandboxConfig| {
        let home = cfg.home_dir(&ctx.paths, entry).ok();
        home.is_some_and(|home| lease::steam_use(ctx, &entry.name, Some(&home)).possible())
    };
    let (own, others): (Vec<_>, Vec<_>) = cfg
        .sandboxes
        .iter()
        .filter(|entry| entry.steam)
        .partition(|entry| &entry.name == sid);
    !runs && own.into_iter().any(open) || shared() && others.into_iter().any(open)
}

/// The order the next work is for: removes first, they need no Steam.
fn next(orders: &[Order]) -> Option<&Order> {
    let open = || orders.iter().filter(|o| o.open());
    open().find(|o| o.removes()).or_else(|| open().next())
}

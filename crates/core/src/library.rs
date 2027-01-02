//! The library a client shows across hosts: every installed game of this
//! host with the sandboxes that contain it, and the check of the game a
//! start asks for. It reads the config and the manifests of Steam, the
//! desktop's, this host's own library's and those in the sandbox HOMEs, and
//! names no path, account or argument.
//!
//! Steam writes into a library's manifest that an update waits only where it
//! looks after that library. So the build a signed-in sandbox's Steam heard
//! of at its last start counts too ([`builds`]): no Steam starts for it and
//! nothing asks the network, the word is as old as that start.
//!
//! A Steam game of a library is in the sandboxes with Steam whose selection
//! (`apps`, empty: every game) names it, as provisioning shares it; one
//! that a sandbox installed into its HOME in that one; an own game in
//! those that do not hide it. A device that only plays reads the sandboxes
//! it may open and the games in them alone: another one would tell it what
//! the host holds for others.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use podstage_proto::api::{GameLibrary, LibraryGame, LibrarySandbox, LibrarySource, LibraryUpdate};
use podstage_proto::{GameId, Sid};

use crate::auth::rights;
use crate::config::{self, Config, SandboxConfig, Surface};
use crate::error::Result;
use crate::games::model::{self, Game, Roots};
use crate::run::{Caller, Ctx};
use crate::steam::acf::{FULLY_INSTALLED, UPDATE_PENDING};
use crate::steam::installed::Steamapps;
use crate::steam::libraries::{self, InstalledApp};
use crate::steam::shared::Place;
use crate::steam::{Fact, login, owned};

/// Before the appid in the id of a Steam game; no own game's id holds a
/// colon.
const STEAM: &str = "steam:";

/// `StateFlags`: the update runs or was started.
const UPDATE_RUNNING: u32 = 256 | 1024;

/// The library as `caller` may see it, by name.
pub fn list(ctx: &Ctx, caller: Caller) -> Result<GameLibrary> {
    let access = rights::access(ctx, &caller)?;
    let cfg = config::load(ctx)?;
    let apps = steam_apps(ctx, &cfg);
    let builds = builds(ctx, &cfg, apps.iter().map(|(app, _)| app));
    let mut games = all(ctx, &cfg, apps, &builds)?;
    if access.plays_only() {
        for game in &mut games {
            game.sandboxes.retain(|s| access.opens(&s.name));
        }
        games.retain(|g| !g.sandboxes.is_empty());
    }
    Ok(GameLibrary { games })
}

/// Refuses a `game` sandbox `sid` does not contain: `Code::Invalid` with
/// the field `game`, the same for one that is unknown. A sandbox the
/// config does not know passes: the start refuses it by its name.
pub(crate) fn require(ctx: &Ctx, cfg: &Config, sid: &Sid, game: Option<&str>) -> Result<()> {
    let Some(game) = game else {
        return Ok(());
    };
    if !cfg.sandboxes.iter().any(|s| &s.name == sid) {
        return Ok(());
    }
    let held = all(ctx, cfg, steam_apps(ctx, cfg), &Builds::new())?
        .iter()
        .any(|g| g.id == game && g.sandboxes.iter().any(|s| &s.name == sid));
    if held {
        Ok(())
    } else {
        Err(config::field("game", "the sandbox has no such game"))
    }
}

/// The game a library id names.
pub(crate) enum Named {
    Steam(u32),
    Own(GameId),
}

/// The game `id` names; None for a text that is no library id.
pub(crate) fn named(id: &str) -> Option<Named> {
    match id.strip_prefix(STEAM) {
        Some(appid) => appid.parse().ok().map(Named::Steam),
        None => own_id(id).map(Named::Own),
    }
}

/// The own game `asked` names, None for a Steam game.
pub(crate) fn own_id(asked: &str) -> Option<GameId> {
    GameId::parse(asked).ok()
}

/// Sandbox `sid` shows Steam game `appid`, and it is installed.
pub(crate) fn holds(ctx: &Ctx, cfg: &Config, sid: &Sid, appid: u32) -> bool {
    let games = steam_apps(ctx, cfg);
    let game = games.iter().find(|(app, _)| app.appid == appid);
    game.is_some_and(|(app, sandboxes)| installed(app) && sandboxes.contains(sid))
}

/// Every installed game, each with every sandbox that contains it: `apps`
/// ([`steam_apps`]) and the own ones.
fn all(
    ctx: &Ctx,
    cfg: &Config,
    apps: Vec<(InstalledApp, Vec<Sid>)>,
    builds: &Builds,
) -> Result<Vec<LibraryGame>> {
    let mut games: Vec<LibraryGame> = apps
        .into_iter()
        .map(|(app, sandboxes)| steam_game(cfg, &app, sandboxes, builds))
        .collect();
    games.extend(own(ctx, cfg)?);
    games.sort_by_cached_key(|g| (g.name.to_lowercase(), g.id.clone()));
    Ok(games)
}

/// The sandboxes signed in to Steam with their HOMEs, in the config's order.
/// One whose sign-in cannot be read has none to use.
pub(crate) fn signed_in<'a>(
    ctx: &Ctx,
    cfg: &'a Config,
) -> impl Iterator<Item = (&'a SandboxConfig, PathBuf)> {
    let with_steam = cfg.sandboxes.iter().filter(|entry| entry.steam);
    with_steam.filter_map(|entry| {
        let home = cfg.home_dir(&ctx.paths, entry).ok()?;
        (login::logged_in(&home) == Fact::Yes).then_some((entry, home))
    })
}

/// The newest build of the public branch by app id.
pub(crate) type Builds = BTreeMap<u32, u64>;

/// The builds the Steams of the signed-in sandboxes know of `apps`, the
/// newest of each: a build is the same for every account. Nothing is read
/// for an app whose manifest decides alone ([`update`]).
pub(crate) fn builds<'a>(
    ctx: &Ctx,
    cfg: &Config,
    apps: impl Iterator<Item = &'a InstalledApp>,
) -> Builds {
    let asked: BTreeSet<u32> = apps
        .filter(|app| app.buildid != 0 && app.public_branch)
        .filter(|app| said(app.state_flags) == Some(LibraryUpdate::Current))
        .map(|app| app.appid)
        .collect();
    let mut newest = Builds::new();
    if asked.is_empty() {
        return newest;
    }
    for (_, home) in signed_in(ctx, cfg) {
        for (appid, build) in owned::builds(&home, &asked) {
            let known = newest.entry(appid).or_default();
            *known = build.max(*known);
        }
    }
    newest
}

/// The games of the host's Steam libraries and of the sandbox HOMEs, each
/// with the sandboxes that show it, tools left out, an app of two libraries
/// once. A library that is not there is left out by the scan; a Steam that
/// cannot be looked at costs the Steam games, not the own ones.
fn steam_apps(ctx: &Ctx, cfg: &Config) -> Vec<(InstalledApp, Vec<Sid>)> {
    let libs = match libraries::host(ctx) {
        Ok(libs) => libs,
        Err(e) => {
            log::warn!("the desktop Steam cannot be read, its games are not listed: {e}");
            return Vec::new();
        }
    };
    let mut games: BTreeMap<u32, (InstalledApp, Vec<Sid>)> = BTreeMap::new();
    for app in libs.folders.into_iter().flat_map(|l| l.apps) {
        let sandboxes = selecting(cfg, app.appid);
        games.entry(app.appid).or_insert((app, sandboxes));
    }
    for entry in cfg.sandboxes.iter().filter(|s| s.steam) {
        for app in own_installs(ctx, cfg, entry) {
            let (_, sandboxes) = games.entry(app.appid).or_insert((app, Vec::new()));
            if !sandboxes.contains(&entry.name) {
                sandboxes.push(entry.name.clone());
            }
        }
    }
    games
        .into_values()
        .filter(|(app, _)| !app.is_tool)
        .collect()
}

/// What the Steam of `entry` installed into its own HOME: that sandbox's
/// alone, whatever its selection says.
fn own_installs(ctx: &Ctx, cfg: &Config, entry: &SandboxConfig) -> Vec<InstalledApp> {
    let apps = cfg
        .home_dir(&ctx.paths, entry)
        .and_then(|home| Steamapps::of(&Place::Home, &home).apps());
    apps.unwrap_or_else(|e| {
        log::warn!("{}: its own Steam games are not listed: {e}", entry.name);
        Vec::new()
    })
}

/// The sandboxes that show a Steam game of a library of this host: those
/// with Steam whose selection (`apps`, empty: every game) has it.
pub(crate) fn selecting(cfg: &Config, appid: u32) -> Vec<Sid> {
    cfg.sandboxes
        .iter()
        .filter(|s| s.steam && (s.apps.is_empty() || s.apps.contains(&appid)))
        .map(|s| s.name.clone())
        .collect()
}

/// Steam answers the launch of a game that is not installed, or still on
/// its first download, with its install dialog.
fn installed(app: &InstalledApp) -> bool {
    app.state_flags & FULLY_INSTALLED != 0
}

fn steam_game(
    cfg: &Config,
    app: &InstalledApp,
    sandboxes: Vec<Sid>,
    builds: &Builds,
) -> LibraryGame {
    LibraryGame {
        id: format!("{STEAM}{}", app.appid),
        name: app.name.clone(),
        source: LibrarySource::Steam,
        origin: None,
        size_bytes: app.size_on_disk,
        update: update(app, builds),
        sandboxes: sandboxes
            .into_iter()
            .map(|name| LibrarySandbox {
                direct: installed(app)
                    && cfg
                        .sandboxes
                        .iter()
                        .any(|s| s.name == name && big_picture(s)),
                name,
            })
            .collect(),
    }
}

/// What is known of an update of `app`: what its manifest says, and for one
/// that is current there, whether `builds` ([`builds`]) has a newer one. An
/// app on another branch than the public one or without a build number has
/// its manifest's word alone.
pub(crate) fn update(app: &InstalledApp, builds: &Builds) -> Option<LibraryUpdate> {
    let said = said(app.state_flags)?;
    let newer = || builds.get(&app.appid).is_some_and(|n| *n > app.buildid);
    let waits = said == LibraryUpdate::Current && app.public_branch && app.buildid != 0 && newer();
    Some(if waits { LibraryUpdate::Waiting } else { said })
}

/// What `StateFlags` say of an update.
fn said(flags: u32) -> Option<LibraryUpdate> {
    if flags & UPDATE_RUNNING != 0 {
        Some(LibraryUpdate::Running)
    } else if flags & UPDATE_PENDING != 0 {
        Some(LibraryUpdate::Waiting)
    } else if flags & FULLY_INSTALLED != 0 {
        Some(LibraryUpdate::Current)
    } else {
        None
    }
}

/// The own games a start does not leave out as gone ([`Game::gone`]): one
/// on a drive that is not mounted is not installed for now.
fn own(ctx: &Ctx, cfg: &Config) -> Result<Vec<LibraryGame>> {
    let games = model::all(cfg, &Roots::resolve(&ctx.paths))?;
    Ok(games
        .iter()
        .filter(|g| !g.gone())
        .map(|g| own_game(cfg, g))
        .collect())
}

fn own_game(cfg: &Config, game: &Game) -> LibraryGame {
    LibraryGame {
        id: game.id.as_str().to_owned(),
        name: game.name.clone(),
        source: LibrarySource::Own,
        origin: model::source_of(&game.source),
        size_bytes: None,
        update: None,
        sandboxes: cfg
            .sandboxes
            .iter()
            .filter(|s| s.shows(&game.id))
            .map(|s| LibrarySandbox {
                name: s.name.clone(),
                direct: direct(s, game),
            })
            .collect(),
    }
}

/// A start of `sandbox` runs Steam, which every game it shows can be handed
/// to; podstage's launcher starts own games alone.
fn big_picture(sandbox: &SandboxConfig) -> bool {
    sandbox.steam && sandbox.surface == Surface::Bigpicture
}

/// A start of `sandbox` goes straight into own game `game`, unless the
/// sandbox leaves it out for its settings.
fn direct(sandbox: &SandboxConfig, game: &Game) -> bool {
    !model::needs_library_rw(sandbox, game)
}

//! The reads behind the start gates: [`facts`] reads what a start of one
//! sandbox depends on, [`listing`] what runs, [`check`] joins both for the
//! cheap check every surface shows, and [`admit`] decides under the
//! admission lock. [`remember`] stores the answers a start keeps.
//!
//! Every read that fails becomes the fact "cannot tell", which
//! `admission` treats as in the way; the desktop Steam's account alone
//! reads "not known" as "not the same" (`Facts::desktop_account`). podman
//! not answering is a refusal (`no_answer`), never an empty list.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::{self, StartAnswer, StartRequest};
use podstage_proto::{Blocker, Code, Sid};

use crate::config::{self, ASK, Config, SandboxConfig, Surface};
use crate::error::{Error, Result};
use crate::games::model::{self, Roots};
use crate::games::places;
use crate::lease;
use crate::locks;
use crate::paths;
use crate::podman::gpu::{self, Vendor};
use crate::podman::image;
use crate::run::{Caller, Ctx};
use crate::steam::{Fact, procs};
use crate::steam::{libraries, login};

use super::{
    CONTRACT_LABEL, Facts, GameWrites, HostLock, Image, Kind, LAUNCHER_LABEL, Listing, Seat,
    SessionInfo, admission,
};

/// What the admission step waits for another one. The holder lists the
/// sessions: one podman call (`calls::running`, the old container in the
/// same listing), up to its 15 s timeout plus up to 1 s for the runner to
/// end a silent program, so it holds the lock up to 16 s plus the
/// reservation; the wait leaves room for two such holders. A shorter wait
/// refuses a start as `busy` behind a slow podman.
pub const ADMISSION_WAIT: Duration = Duration::from_secs(35);

/// What a start of `sid` by `caller` with `req` depends on besides the
/// sessions that run. `Code::NotFound` for a sandbox the config does not
/// know. For the runtime session (`Sid::RUNTIME`) only the machine facts
/// are read; the sandbox facts are left at "nothing in the way", which
/// `admission` never consults for it.
///
/// Leaves "not read", each refusing with `no_answer` until the caller sets
/// it: [`Facts::listing`] (from [`listing`] or the caller's own),
/// [`Facts::host_lock`] and [`Seat::games`] (from the game model).
/// [`Facts::busy`] is read here: the session lock of `sid` held by another
/// thread or process; one this thread holds is not busy.
pub fn facts(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    req: &StartRequest,
    caller: Caller,
) -> Result<Facts> {
    let sandbox = if *sid == Sid::RUNTIME {
        None
    } else {
        let found = cfg.sandboxes.iter().find(|s| &s.name == sid);
        Some(found.ok_or_else(|| {
            Error::new(Code::NotFound, format!("no sandbox is named {sid}"))
                .with("sandbox", sid.as_str())
        })?)
    };
    Ok(assemble(
        ctx,
        cfg,
        sid,
        sandbox,
        req,
        caller,
        &Machine::read(ctx, cfg),
    ))
}

/// The facts that are the same for every sandbox. One build of the state
/// reads them once for all its sandboxes.
pub(crate) struct Machine {
    homes: BTreeMap<Sid, Option<PathBuf>>,
    /// The seats before their games are read; [`lifecycle::fill_games`]
    /// sets them.
    ///
    /// [`lifecycle::fill_games`]: super::lifecycle::fill_games
    pub(crate) seats: BTreeMap<Sid, Seat>,
    image: Image,
    gpu_known: bool,
}

impl Machine {
    pub(crate) fn read(ctx: &Ctx, cfg: &Config) -> Machine {
        Machine::read_with(ctx, cfg, None)
    }

    /// [`Machine::read`] with the session image's facts from `image`, a
    /// reader's [`image::Cache`]; looked up anew without one.
    pub(crate) fn read_with(ctx: &Ctx, cfg: &Config, image: Option<&image::Cache>) -> Machine {
        let homes = homes(ctx, cfg);
        let seats = cfg
            .sandboxes
            .iter()
            .map(|s| (s.name.clone(), seat(ctx, s, homes.get(&s.name))))
            .collect();
        let labels = match image {
            Some(cache) => cache.get(ctx).map(|f| f.map(|f| f.labels)),
            None => image::labels(ctx, &ctx.paths.session_image()),
        };
        Machine {
            homes,
            seats,
            image: image_fact(labels),
            gpu_known: gpu::vendor(ctx) != Vendor::Unknown,
        }
    }
}

/// [`facts`] of the sandbox `entry` of the config, from a [`Machine`].
pub(crate) fn facts_from(
    ctx: &Ctx,
    cfg: &Config,
    entry: &SandboxConfig,
    req: &StartRequest,
    caller: Caller,
    machine: &Machine,
) -> Facts {
    assemble(ctx, cfg, &entry.name, Some(entry), req, caller, machine)
}

fn assemble(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    sandbox: Option<&SandboxConfig>,
    req: &StartRequest,
    caller: Caller,
    machine: &Machine,
) -> Facts {
    let mut facts = Facts {
        device: matches!(caller, Caller::Device(_)),
        answers: answers(req),
        surface: Surface::Bigpicture,
        bootstrapped: Fact::Yes,
        logged_in: Fact::Yes,
        sandbox_steam: Fact::No,
        lease_waiting: Fact::No,
        desktop_steam: Fact::No,
        desktop_account: Fact::No,
        taken_over: false,
        host_lock: HostLock::NotRead,
        image: machine.image.clone(),
        gpu_known: machine.gpu_known,
        busy: !locks::held_here(Some(sid)) && locks::sandbox_busy(ctx, sid),
        listing: Listing::NotListed,
        seats: machine.seats.clone(),
    };
    if let Some(sandbox) = sandbox {
        sandbox_facts(ctx, cfg, sandbox, req, &machine.homes, &mut facts);
    }
    facts
}

/// The facts of the sandbox itself and of the desktop Steam.
fn sandbox_facts(
    ctx: &Ctx,
    cfg: &Config,
    sandbox: &SandboxConfig,
    req: &StartRequest,
    homes: &BTreeMap<Sid, Option<PathBuf>>,
    facts: &mut Facts,
) {
    let sid = &sandbox.name;
    let home = homes.get(sid).cloned().flatten();
    // An asked surface counts also without Steam: Big Picture there meets
    // `steam_off` (R-SES-01). Unasked, a sandbox without Steam starts the
    // launcher.
    facts.surface = match (sandbox.steam, req.surface) {
        (_, Some(asked)) => surface_of(asked),
        (false, None) => Surface::Podstage,
        (true, None) => sandbox.surface,
    };
    let Some(home) = home else {
        facts.bootstrapped = Fact::Unknown;
        facts.logged_in = Fact::Unknown;
        let used = lease::steam_use(ctx, sid, None);
        facts.sandbox_steam = used.open;
        facts.lease_waiting = used.waiting;
        facts.desktop_steam = Fact::Unknown;
        facts.taken_over = taken_over(ctx, cfg, sid);
        return;
    };
    facts.bootstrapped = login::bootstrapped(&home);
    facts.logged_in = login::logged_in(&home);
    let used = lease::steam_use(ctx, sid, Some(&home));
    facts.sandbox_steam = used.open;
    facts.lease_waiting = used.waiting;
    // A HOME that does not resolve is left out of the scan: a Steam of it
    // then reads as the desktop's, which only asks.
    let known: Vec<PathBuf> = homes.values().flatten().cloned().collect();
    facts.desktop_steam = procs::desktop_steam_running(ctx, &known);
    // Yes or No only: not known is not the same account (see
    // `Facts::desktop_account`). `procs::desktop_account` scans `/proc`
    // again; it answers None unless the desktop Steam runs.
    let mine = facts.seats.get(sid).and_then(|s| s.accounts.as_deref());
    let same = facts.desktop_steam == Fact::Yes && desktop_on_account(ctx, &known, mine);
    facts.desktop_account = if same { Fact::Yes } else { Fact::No };
    facts.taken_over = taken_over(ctx, cfg, sid);
}

/// The desktop Steam is known to run logged into one of `mine`, the
/// account ids of a sandbox. Not knowing either side is no match.
pub(crate) fn desktop_on_account(
    ctx: &Ctx,
    sandbox_homes: &[PathBuf],
    mine: Option<&[u64]>,
) -> bool {
    procs::desktop_account(ctx, sandbox_homes)
        .is_some_and(|a| mine.is_some_and(|m| m.contains(&a.steam_id)))
}

/// The desktop Steam's login is one of `mine`, whether it runs or not:
/// what a start would meet once it runs. Not knowing either side is no
/// match.
pub(crate) fn desktop_login_matches(ctx: &Ctx, mine: Option<&[u64]>) -> bool {
    let root = ctx
        .paths
        .home
        .as_deref()
        .and_then(|h| libraries::find_steam_root(h).ok().flatten());
    root.and_then(|r| login::desktop_active(&r))
        .is_some_and(|a| mine.is_some_and(|m| m.contains(&a.steam_id)))
}

/// The sandbox shows a game that runs in the desktop Steam's prefix: the
/// game model's list for it (`model::shown`) and its one test
/// (`Game::takes_over`). A list that does not parse counts none, with a
/// warning: this gate guards no data (see `Facts::desktop_account`). Once
/// `config::load` has checked the entries, the parse fails only on a value
/// that needs a host home that is not known, or a data folder that is not
/// UTF-8 (`Game::parse`).
fn taken_over(ctx: &Ctx, cfg: &Config, sid: &Sid) -> bool {
    match model::shown(cfg, &Roots::resolve(&ctx.paths), sid) {
        Ok(games) => games.iter().any(model::Game::takes_over),
        Err(e) => {
            log::warn!("cannot read the games of {sid}: {}", e.detail);
            false
        }
    }
}

/// The answers `req` sends. A resolution counts when it names one; its
/// value is the start's to check.
fn answers(req: &StartRequest) -> Vec<StartAnswer> {
    let resolution = req
        .resolution
        .as_deref()
        .is_some_and(|r| !r.is_empty() && r != ASK);
    [
        (req.close_sandbox_steam, StartAnswer::CloseSandboxSteam),
        (resolution, StartAnswer::Resolution),
        (req.force, StartAnswer::Force),
        (req.confirm_desktop_steam, StartAnswer::ConfirmDesktopSteam),
        (
            req.always_close_desktop_steam,
            StartAnswer::AlwaysCloseDesktopSteam,
        ),
        (req.leave_out_taken_over, StartAnswer::LeaveOutTakenOver),
    ]
    .into_iter()
    .filter_map(|(sent, answer)| sent.then_some(answer))
    .collect()
}

fn surface_of(asked: api::Surface) -> Surface {
    match asked {
        api::Surface::Bigpicture => Surface::Bigpicture,
        api::Surface::Podstage => Surface::Podstage,
        // A request never carries one: it is refused at decoding.
        api::Surface::Other(_) => Surface::Bigpicture,
    }
}

/// The session image, its launcher label and its contract label, from one
/// look at its labels.
fn image_fact(labels: Result<Option<HashMap<String, String>>>) -> Image {
    match labels {
        Ok(None) => Image::Missing,
        Ok(Some(mut labels)) => Image::Present {
            launcher: labels.get(LAUNCHER_LABEL).is_some_and(|v| !v.is_empty()),
            contract: labels.remove(CONTRACT_LABEL).unwrap_or_default(),
        },
        Err(e) if e.code == Code::NoAnswer => Image::NoAnswer(e.detail),
        Err(e) => Image::Unreadable(e.detail),
    }
}

/// The HOME of every configured sandbox; None where it does not resolve.
fn homes(ctx: &Ctx, cfg: &Config) -> BTreeMap<Sid, Option<PathBuf>> {
    cfg.sandboxes
        .iter()
        .map(|s| (s.name.clone(), cfg.home_dir(&ctx.paths, s).ok()))
        .collect()
}

/// What the rules between sessions compare of `sandbox`.
fn seat(ctx: &Ctx, sandbox: &SandboxConfig, home: Option<&Option<PathBuf>>) -> Seat {
    let home = home.cloned().flatten();
    let accounts = home
        .as_deref()
        .and_then(|h| login::accounts(h).ok())
        .map(|a| login::candidates(&a));
    Seat {
        accounts,
        writes: home.and_then(|h| writes(ctx, sandbox, &h)),
        games: GameWrites::NotRead,
    }
}

/// The folders the session of `sandbox` writes: its HOME and its writable
/// extra mounts (`/path:rw`), each as configured and, where it exists, as
/// resolved, so a symlink to another sandbox's folder is caught. An entry
/// is read by the parser the session's mounts use ([`places::extra_entry`]):
/// a stricter one would skip a mount the session does write, silently.
/// None when one of them does not read or is no absolute path: it cannot
/// be compared.
fn writes(ctx: &Ctx, sandbox: &SandboxConfig, home: &Path) -> Option<Vec<PathBuf>> {
    let mut written = vec![home.to_path_buf()];
    for mount in &sandbox.extra_mounts {
        match places::extra_entry(&ctx.paths, mount).ok()? {
            Some((path, true)) => written.push(path),
            Some((_, false)) => {}
            None => return None,
        }
    }
    if !written.iter().all(|p| p.is_absolute()) {
        return None;
    }
    Some(paths::with_canonical(written))
}

/// The sessions of this instance and whether podman answered: every live
/// container joined with its state, every reservation, and while podman is
/// silent every state, which refuses every start (`Listing::NoAnswer`),
/// never "nothing runs" (`lifecycle::listing`).
pub fn listing(ctx: &Ctx) -> (Vec<SessionInfo>, Listing) {
    super::lifecycle::listing(ctx)
}

/// The blockers a play start with `req` meets now, from the config, the
/// facts and podman's listing. A surface shows them before it starts; the
/// start itself decides in [`admit`]. The games held on the desktop and the
/// game mounts are not read here, so this refuses with `no_answer`;
/// [`check_with`] takes the reads that fill them.
pub fn check(ctx: &Ctx, caller: Caller, req: &StartRequest) -> Result<Vec<Blocker>> {
    check_with(ctx, caller, req, |_, _| Ok(()))
}

/// [`check`], with `fill` setting what `facts` leaves not read
/// ([`Facts::host_lock`], [`Seat::games`]) before the rules run.
pub fn check_with(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    fill: impl FnOnce(&Config, &mut Facts) -> Result<()>,
) -> Result<Vec<Blocker>> {
    check_as(ctx, caller, req, Kind::Play, false, fill)
}

/// [`check_with`] for a start of `kind`. `replacing` leaves the session of
/// `req.sandbox` that runs now out of what runs, for a start that follows
/// its stop (the regular session after a login): counted, it would block
/// as `busy`.
pub fn check_as(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    kind: Kind,
    replacing: bool,
    fill: impl FnOnce(&Config, &mut Facts) -> Result<()>,
) -> Result<Vec<Blocker>> {
    let cfg = config::load(ctx)?;
    let sid = &req.sandbox;
    let mut facts = facts(ctx, &cfg, sid, req, caller)?;
    fill(&cfg, &mut facts)?;
    let (mut running, listed) = listing(ctx);
    if replacing {
        running.retain(|s| &s.sid != sid);
    }
    facts.listing = listed;
    Ok(admission::blockers(&cfg, sid, kind, &running, &facts))
}

/// The admission step of a start of `sid` (F-SES-07): under the admission
/// lock, `list` the sessions that run or are reserved, apply the rules,
/// and `reserve` the start before the lock is released. Two starts at once
/// thus never both count the sessions without the other.
///
/// The caller holds the session lock of `sid` (`Code::Internal` when this
/// thread does not: a defect). `facts.listing` is replaced by the one
/// `list` returns. Blocked: `Code::Blocked` with the blockers, `reserve`
/// not called. An error of `list` or `reserve` comes back as it is.
pub fn admit<T>(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    kind: Kind,
    mut facts: Facts,
    list: impl FnOnce() -> Result<(Vec<SessionInfo>, Listing)>,
    reserve: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if !locks::held_here(Some(sid)) {
        return Err(Error::new(
            Code::Internal,
            format!("the admission of {sid} runs outside its session lock"),
        ));
    }
    let _admission = locks::admission(ctx, ADMISSION_WAIT)?;
    let (running, listed) = list()?;
    facts.listing = listed;
    let found = admission::blockers(cfg, sid, kind, &running, &facts);
    if !found.is_empty() {
        return Err(blocked(sid, found));
    }
    reserve()
}

/// The refusal of a start of `sid` with `blockers`: `Code::Blocked`
/// carrying them. Empty `blockers` is a defect of the caller; the bridge
/// answers such an error as `internal`.
pub fn blocked(sid: &Sid, blockers: Vec<Blocker>) -> Error {
    let codes: Vec<&str> = blockers.iter().map(|b| b.code.as_str()).collect();
    Error::new(
        Code::Blocked,
        format!("the start of {sid} is blocked: {}", codes.join(", ")),
    )
    .blockers(blockers)
}

/// Stores what a start keeps once its gates passed (F-SES-08): the surface
/// a play start of a sandbox with Steam names explicitly becomes the
/// sandbox's; "always close the desktop Steam" becomes the standing answer
/// (`host.close_desktop_steam_remote`), for a login too. A login never
/// stores a surface. Writes the config only when something changes.
pub fn remember(ctx: &Ctx, cfg: &Config, kind: Kind, req: &StartRequest) -> Result<()> {
    let sid = &req.sandbox;
    let Some(sandbox) = cfg.sandboxes.iter().find(|s| &s.name == sid) else {
        return Ok(());
    };
    let surface = match (kind, req.surface) {
        (Kind::Play, Some(asked)) if sandbox.steam => Some(surface_of(asked)),
        _ => None,
    }
    .filter(|s| *s != sandbox.surface);
    let always = req.always_close_desktop_steam && !cfg.host.close_desktop_steam_remote;
    if surface.is_none() && !always {
        return Ok(());
    }
    config::update(ctx, |cfg| {
        if let Some(surface) = surface {
            let found = cfg.sandboxes.iter_mut().find(|s| &s.name == sid);
            if let Some(sandbox) = found.filter(|s| s.steam) {
                sandbox.surface = surface;
            }
        }
        if always {
            cfg.host.close_desktop_steam_remote = true;
        }
        Ok(())
    })
}

//! The start and the stop of a session (0.11 design 6.8, 6.9; R-RUN-01 to
//! R-RUN-10, R-RUN-18).
//!
//! A start holds the sandbox's session lock from its first check to the
//! return of `podman run`. Under the admission lock inside it, it lists
//! what runs once, applies the gates and writes its state file as the
//! reservation; the long part (Steam, ports, provisioning, games, files,
//! the container) runs after the admission lock is released, so two
//! sandboxes start in parallel. Any error after the reservation removes
//! only this start's own state ([`state::clear`] with its owner). After the
//! lock is released the start watches its container for [`SETTLE`] and
//! ends at the streamer's `hello` (design 6.11); without one that fits, the
//! container is stopped again. A stop says `stop` to the streamer first.
//! The runtime session has a start of its own ([`runtime`]).
//!
//! podman that does not answer is never "gone": a state is removed only
//! when podman said its container is dead or absent, by a holder of the
//! session lock. Read as gone, a silent podman would drop the state of a
//! running session, and the next start would put a second session beside
//! it, silently.

mod begin;
mod first;
mod lan;
mod link;
mod listing;
mod orders;
mod runtime;
mod steam;
mod stop;

pub use link::STREAMER_WAIT;
use listing::listed;
pub use listing::{listing, listing_rows};
pub use orders::{Work, orders, orders_on};
pub use runtime::{ATTACHED_WAIT, HEALTHCHECK_WAIT, RuntimeRun, RuntimeStart, runtime, runtime_on};
pub use stop::{StopReport, stop, stop_all, stop_login, stop_report, stop_with, stop_with_game};

use std::collections::BTreeMap;
use std::time::Duration;

use podstage_proto::api::{Origin, StartRequest, Started, Surface as ApiSurface};
use podstage_proto::host::{ProbeCause, ProbeProblem};
use podstage_proto::{Code, Sid};

use crate::auth::rights;
use crate::config::{self, Config, Surface};
use crate::error::{Error, Result};
use crate::games::model::{self, Game, Roots};
use crate::games::mounts;
use crate::library;
use crate::locks;
use crate::logs;
use crate::paths;
use crate::podman::argv::Host;
use crate::podman::calls::{self, Inspect};
use crate::podman::nvidia;
use crate::prefix::desktop::{self, Hit};
use crate::run::{Caller, Ctx, Progress};
use crate::sandbox::{self, dimensions};

use super::hostlink::no_codec;
use super::state::{self, Record};
use super::{Facts, GameFolders, GameWrites, HostLock, Kind, Seat, gates, way};

/// How long a detached start watches its container (R-RUN-07).
pub const SETTLE: Duration = Duration::from_secs(5);
/// One look of the watch per this.
const SETTLE_POLL: Duration = Duration::from_secs(1);
/// What the watch's reap waits for the session lock: a stop that holds it
/// takes over.
const SETTLE_REAP_WAIT: Duration = Duration::from_millis(500);
/// A state without a live container is reaped only this long after its
/// last write (R-RUN-06): the watch plus podman's slowest answer. A start
/// rewrites its state once `podman run` returned, so a slow run is never
/// taken for a dead one.
pub const REAP_AFTER: Duration = Duration::from_secs(35);
/// What the reap waits for podman's answer about the container.
pub const REAP_INSPECT: Duration = Duration::from_secs(3);
/// What the watch waits for podman's answer about the container.
const SETTLE_INSPECT: Duration = Duration::from_secs(15);
/// What `podman stop` gives the container before it kills it.
pub const STOP_GRACE_S: u32 = 20;

/// [`start_on`] on this host.
pub fn start(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    progress: &dyn Progress,
) -> Result<Started> {
    start_on(ctx, caller, req, progress, &Host::this(ctx))
}

/// Starts the session of `req.sandbox` with the host `on` (R-RUN-01, 0.11
/// design 6.8): the request checked (an unknown sandbox `Code::NotFound`, a
/// resolution that names none `Code::Invalid`, the runtime session
/// `Code::Invalid`: it has its own start); the session lock (`Code::Busy`
/// within [`locks::SESSION_WAIT`]); the facts, the games a desktop process
/// holds and every seat's game mounts; under the admission lock one
/// listing, the gates (`Code::Blocked` with the blockers) and the
/// reservation; then the long part ([`begin`]) and `podman run` in a scope
/// of its own under a unit (R-RUN-18). Returns once the container lived
/// through [`SETTLE`] and its streamer answered `hello` with this build's
/// contract; one that died then is `Code::SessionDied`, another contract
/// `Code::ImageMissing`, no answer within [`STREAMER_WAIT`]
/// `Code::SessionDied`, the container stopped again.
pub fn start_on(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    open(ctx, caller, req, Purpose::PLAY, progress, on)
}

/// [`start_on`] with `app` queued (`session start --app`, F-CLI-21a): the
/// state records it, and the session's first launch starts it once Steam's
/// UI is up ([`crate::session::files::app_command`]). The session runs Big
/// Picture: a request without a surface asks for it, one for the launcher
/// is `Code::Invalid` with the field `app`, as is the app id 0.
pub fn start_queued(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    app: u64,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    if app == 0 {
        return Err(config::field("app", "0 is no Steam app id"));
    }
    let mut req = req.clone();
    match req.surface {
        Some(ApiSurface::Podstage) => {
            return Err(config::field(
                "app",
                "a queued app is a Steam app: it needs the Big Picture surface",
            ));
        }
        // A request never carries another: it is refused at decoding.
        Some(_) => {}
        None => req.surface = Some(ApiSurface::Bigpicture),
    }
    let purpose = Purpose {
        app: Some(app),
        ..Purpose::PLAY
    };
    open(ctx, caller, &req, purpose, progress, on)
}

/// [`start_on`] for a device's launch through the head: the session's
/// origin is the device ([`Origin::Device`]). The companion's idle stop
/// ends such a session once its stream ended for good, and its share gets
/// a disconnect grace even where the sandbox has none.
pub fn start_for_device(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    let purpose = Purpose {
        origin: Origin::Device,
        ..Purpose::PLAY
    };
    open(ctx, caller, req, purpose, progress, on)
}

/// [`start_on`] for the regular session that follows a finished login
/// (F-SES-03): an explicit surface of `req` runs this session only and is
/// not stored for the sandbox (F-SES-08 stores the surface a person picks,
/// not the one a login implies).
pub fn start_after_login(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    let purpose = Purpose {
        remember: false,
        ..Purpose::PLAY
    };
    open(ctx, caller, req, purpose, progress, on)
}

/// [`login_on`] on this host.
pub fn login(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    progress: &dyn Progress,
) -> Result<Started> {
    login_on(ctx, caller, req, progress, &Host::this(ctx))
}

/// A login session of `req.sandbox`: [`start_on`] for Steam's sign-in,
/// with the gates of a login (F-SES-06: no set-up or login gates, no host
/// lock), always on Big Picture, with no provisioning and no game (none
/// mounted, autostarted or written as a shortcut, an empty save plan). A
/// device's login has the device as origin, as a device's launch: the
/// companion's idle stop ends it once its stream ended for good, so a
/// sign-in a client left does not keep the sandbox's slot.
pub fn login_on(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    let origin = match caller {
        Caller::Device(_) => Origin::Device,
        Caller::Local => Origin::Surface,
    };
    let purpose = Purpose {
        kind: Kind::Login,
        origin,
        ..Purpose::PLAY
    };
    open(ctx, caller, req, purpose, progress, on)
}

/// What a start is for: what it runs, who started it, whether an
/// explicit surface of its request becomes the sandbox's (never one of a
/// device that only plays), the app its first launch starts, and for the
/// orders of Steam's games where they go.
#[derive(Clone, Copy)]
struct Purpose<'a> {
    kind: Kind,
    origin: Origin,
    remember: bool,
    app: Option<u64>,
    work: Option<Work<'a>>,
}

impl Purpose<'_> {
    /// A play start from a surface.
    const PLAY: Purpose<'static> = Purpose {
        kind: Kind::Play,
        origin: Origin::Surface,
        remember: true,
        app: None,
        work: None,
    };
}

/// The facts of a session that runs Steam alone, a login or the work on
/// orders: whatever surface was asked for, and it writes no game.
pub(crate) fn as_login(sid: &Sid, facts: &mut Facts) {
    facts.surface = Surface::Bigpicture;
    if let Some(seat) = facts.seats.get_mut(sid) {
        seat.games = GameWrites::Read(GameFolders::default());
    }
}

/// The start of [`start_on`], [`start_queued`], [`start_for_device`],
/// [`start_after_login`], [`login_on`] and [`orders_on`]. Each but the last
/// goes before the work on orders ([`way::first`]), which ends for it
/// before the start takes a lock of its own.
fn open(
    ctx: &Ctx,
    caller: Caller,
    req: &StartRequest,
    purpose: Purpose<'_>,
    progress: &dyn Progress,
    on: &Host,
) -> Result<Started> {
    let Purpose {
        kind,
        origin,
        remember,
        app,
        work,
    } = purpose;
    let sid = &req.sandbox;
    if *sid == Sid::RUNTIME {
        return Err(Error::new(
            Code::Invalid,
            "the runtime session starts with runtime start, not as a sandbox",
        )
        .with("sandbox", sid.as_str()));
    }
    let cfg = config::load(ctx)?;
    resolution(&cfg, req)?;
    // Held to the end of the start: no new work begins before it counts.
    let _way = match kind {
        Kind::Orders => None,
        Kind::Play | Kind::Login => Some(way::first(ctx, progress)?),
    };
    let owner = new_owner()?;
    let guard = locks::sandbox(ctx, sid, locks::SESSION_WAIT)?;
    // Read again under the lock: a patch between the check and the lock
    // applies to this start.
    let cfg = config::load(ctx)?;
    let entry = sandbox::find(&cfg, sid)?.clone();
    sandbox::require_no_unfinished_move(ctx, &cfg, sid)?;
    let res = resolution(&cfg, req)?;
    library::require(ctx, &cfg, sid, req.game.as_deref())?;
    // A device that only plays changes no setting and closes no Steam of the
    // desktop: its surface runs this session only, and both answers read as
    // not given.
    let manages = rights::access(ctx, &caller)?.right.manages();
    let for_device = matches!(caller, Caller::Device(_));
    let mut req = req.clone();
    req.confirm_desktop_steam &= manages;
    req.always_close_desktop_steam &= manages;
    let req = &req;
    let home = cfg.home_dir(&ctx.paths, &entry)?;
    let mut facts = gates::facts(ctx, &cfg, sid, req, caller)?;
    graphics_fit(ctx, sid, on)?;
    let shown = model::shown(&cfg, &Roots::resolve(&ctx.paths), sid)?;
    let hits = desktop::hits(ctx, &shown.iter().collect::<Vec<_>>());
    fill(ctx, &cfg, &shown, &hits, &mut facts);
    if kind != Kind::Play {
        as_login(sid, &mut facts);
    }
    let started = ctx.unix_secs();
    let record = Record {
        owner: owner.clone(),
        started,
        origin,
        kind,
        surface: facts.surface,
        resolution: res,
        container: None,
        home,
        library_rw: entry.library_rw,
        writes: own_writes(&facts, sid).map(|mut w| {
            w.extend(work.and_then(Work::folder));
            w
        }),
        prefixes: own_prefixes(&facts, sid),
        kept: Vec::new(),
        app,
        ends_with_app: false,
        mouse_keyboard: cfg.host.mouse_keyboard,
        lan: None,
    };
    let taken_over = facts.taken_over;
    let surface = facts.surface;
    // podman's answer of the gates' listing: the provisioning judges it
    // and the run clears the dead own container it names (T-RUN-02).
    let mut podman = None;
    gates::admit(
        ctx,
        &cfg,
        sid,
        kind,
        facts,
        || {
            let (sessions, listing, running) = listed(ctx, Some(sid), false);
            podman = running;
            Ok((sessions, listing))
        },
        || state::save(ctx, sid, &record),
    )?;
    let run = begin::Begin {
        ctx,
        req,
        sid,
        kind,
        work,
        remember: remember && manages,
        for_device,
        surface,
        taken_over,
        record,
        podman,
        progress,
        on,
    }
    .run();
    let container = match run {
        Ok(container) => container,
        Err(failed) => {
            if !failed.keep_state {
                // Only this start's own state: another's names a session
                // that runs (R-RUN-04).
                if let Err(e) = state::clear(ctx, sid, Some(&owner)) {
                    log::warn!("the state of the failed start of {sid} stays: {e}");
                }
            }
            return Err(failed.error);
        }
    };
    drop(guard);
    settle(ctx, sid, &owner)?;
    link::greet(ctx, sid, &owner, &container)?;
    Ok(Started {
        sandbox: sid.clone(),
        container,
        since: started,
    })
}

/// `Code::GpuUnknown` while the NVIDIA driver that runs has no graphics
/// libraries, neither the host's nor fetched ones of its version: the
/// session would show nothing. The reason goes in the probe's extras, which
/// every surface says ([`no_codec::refusal`]).
fn graphics_fit(ctx: &Ctx, sid: &Sid, on: &Host) -> Result<()> {
    let Some((version, updated)) = nvidia::no_picture(ctx, &on.root) else {
        return Ok(());
    };
    let why = match nvidia::failure(&ctx.paths, &version) {
        _ if !updated => "are missing, Setup offers to fetch them",
        Some(_) => "could not be fetched, the doctor in Setup says why",
        None => "are still being fetched, see Setup",
    };
    let problem = ProbeProblem {
        cause: ProbeCause::Failed.into(),
        detail: format!("NVIDIA's graphics libraries for driver {version} {why}"),
    };
    Err(no_codec::refusal(sid, Some(&problem)))
}

/// `WxH@R` of the start of `req`: its resolution, else the sandbox's.
/// `Code::Invalid` with the field `resolution` for one that names no
/// preset and no size. A sandbox that asks and a request that names none
/// is the gates' (`resolution_needed`): an empty text here.
pub(crate) fn resolution(cfg: &Config, req: &StartRequest) -> Result<String> {
    let entry = sandbox::find(cfg, &req.sandbox)?;
    let asked = req.resolution.as_deref().filter(|r| !r.is_empty());
    let spec = asked.unwrap_or(&entry.resolution);
    match dimensions(spec) {
        Some((w, h, r)) => Ok(format!("{w}x{h}@{r}")),
        None if asked.is_none() && spec == config::ASK => Ok(String::new()),
        None => {
            let detail = format!("{spec:?} names no resolution preset and no WxH@R");
            Err(Error::new(Code::Invalid, detail.clone())
                .with("fields", serde_json::json!({ "resolution": detail })))
        }
    }
}

/// A new start's owner: 128 random bits as 32 hex digits.
fn new_owner() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("the system random source failed: {e}"),
        )
    })?;
    Ok(crate::fsx::hex(&bytes))
}

/// Sets what [`gates::facts`] leaves not read: the games of `shown` (the
/// sandbox's) a desktop process holds (`hits`), by name, and the writable
/// game mounts of every configured seat, each as configured and as
/// resolved. A seat whose games do not parse stays not read, which
/// refuses with `no_answer`.
pub fn fill(ctx: &Ctx, cfg: &Config, shown: &[Game], hits: &[Hit], facts: &mut Facts) {
    facts.host_lock = held(shown, hits);
    fill_games(ctx, cfg, &mut facts.seats);
}

/// The games of `shown` that a desktop process holds (`hits`), by name.
pub(crate) fn held(shown: &[Game], hits: &[Hit]) -> HostLock {
    let names = shown
        .iter()
        .filter(|g| hits.iter().any(|h| h.game == g.id))
        .map(|g| g.name.clone())
        .collect();
    HostLock::Read(names)
}

/// The folders the games of every seat write: the entries' own `:rw`
/// mounts, and apart from them the shared and desktop prefix folders,
/// which a game runs in only under their prefix lock (exit 75). The lock
/// folder is left out: the session binds it read-only, and counted, any
/// two sandboxes showing a game on such a prefix would refuse each other.
/// A seat whose games do not read stays "not read".
pub(crate) fn fill_games(ctx: &Ctx, cfg: &Config, seats: &mut BTreeMap<Sid, Seat>) {
    let roots = Roots::resolve(&ctx.paths);
    for entry in &cfg.sandboxes {
        let Some(seat) = seats.get_mut(&entry.name) else {
            continue;
        };
        match model::shown(cfg, &roots, &entry.name) {
            Ok(games) => {
                let rows: Vec<mounts::MountRow> = games
                    .iter()
                    .flat_map(mounts::rows)
                    .filter(|r| r.writable)
                    .collect();
                let of = |origin: mounts::Origin| {
                    let found = rows.iter().filter(|r| r.origin == origin);
                    paths::with_canonical(found.map(|r| r.path.clone()).collect())
                };
                seat.games = GameWrites::Read(GameFolders {
                    mounts: of(mounts::Origin::Added),
                    prefixes: of(mounts::Origin::Prefix),
                });
            }
            Err(e) => log::warn!("the games of {} do not read: {}", entry.name, e.detail),
        }
    }
}

/// Every folder the session of `sid` writes by a plain mount, from its
/// seat once filled; None when a part cannot be read.
fn own_writes(facts: &Facts, sid: &Sid) -> Option<Vec<std::path::PathBuf>> {
    let seat = facts.seats.get(sid)?;
    let GameWrites::Read(games) = &seat.games else {
        return None;
    };
    let mut all = seat.writes.clone()?;
    all.extend(games.mounts.iter().cloned());
    Some(all)
}

/// The prefix folders the games of `sid` write under their lock; none
/// when they were not read (the start is refused then).
fn own_prefixes(facts: &Facts, sid: &Sid) -> Vec<std::path::PathBuf> {
    match facts.seats.get(sid).map(|s| &s.games) {
        Some(GameWrites::Read(games)) => games.prefixes.clone(),
        _ => Vec::new(),
    }
}

/// Removes the state of `sid` when podman says its container is dead or
/// absent (R-RUN-06): never under this thread's own session lock (false),
/// the lock taken within `wait` (false when busy), only `owner`'s state
/// (any with None), podman asked for [`REAP_INSPECT`]. No answer keeps
/// the state. True when it removed it. The saves the dead session left
/// are recorded first (`stop::ended_unstopped`): no final reconcile ran. A
/// record that cannot be written is the error and keeps the state.
pub fn reap(ctx: &Ctx, sid: &Sid, owner: Option<&str>, wait: Duration) -> Result<bool> {
    if locks::held_here(sid) {
        return Ok(false);
    }
    let _guard = match locks::sandbox(ctx, sid, wait) {
        Ok(guard) => guard,
        Err(e) if e.code == Code::Busy => return Ok(false),
        Err(e) => return Err(e),
    };
    let record = match state::load(ctx, sid) {
        Ok(Some(record)) => Some(record),
        Ok(None) => return Ok(false),
        Err(_) => None,
    };
    if owner.is_some() && record.as_ref().map(|r| r.owner.as_str()) != owner {
        return Ok(false);
    }
    let kept = record.as_ref().map(|r| r.kept.clone());
    let container = state::container_of(&ctx.paths, sid, record.as_ref());
    match calls::inspect(ctx, &container, REAP_INSPECT) {
        Inspect::Dead | Inspect::Absent => {
            stop::ended_unstopped(ctx, sid, kept.as_deref())?;
            state::clear(ctx, sid, owner)
        }
        Inspect::Running | Inspect::NoAnswer => Ok(false),
    }
}

/// Watches the container of `owner`'s start of `sid` for [`SETTLE`], one
/// look per second (R-RUN-07): another start or a stop wrote the state
/// meanwhile, ok; podman silent, ok (the session stays); the container
/// dead or absent, reaped with [`SETTLE_REAP_WAIT`] and `Code::SessionDied`
/// when it was removed (a stop that holds the lock takes over: ok).
fn settle(ctx: &Ctx, sid: &Sid, owner: &str) -> Result<()> {
    for _ in 0..(SETTLE.as_secs() / SETTLE_POLL.as_secs()) {
        ctx.clock.sleep(SETTLE_POLL);
        let record = match state::load(ctx, sid) {
            Ok(Some(record)) if record.owner == owner => record,
            _ => return Ok(()),
        };
        let started = record.started;
        let container = record.container_or_name(&ctx.paths, sid);
        match calls::inspect(ctx, &container, SETTLE_INSPECT) {
            Inspect::Dead | Inspect::Absent => {
                if reap(ctx, sid, Some(owner), SETTLE_REAP_WAIT)? {
                    let detail = logs::died_detail(ctx, sid, started);
                    return Err(Error::new(Code::SessionDied, detail).with("sandbox", sid.as_str()));
                }
                return Ok(());
            }
            Inspect::Running | Inspect::NoAnswer => {}
        }
    }
    Ok(())
}

/// Whether a start of `surface` in a sandbox with `steam` runs Steam.
fn runs_steam(surface: Surface, steam: bool) -> bool {
    steam && surface == Surface::Bigpicture
}

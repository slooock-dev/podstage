//! Play: the start gates, the start and the stop of a session, the state
//! the surfaces poll, the preview picture, the session logs, a Moonlight
//! device's launch, resume and quit (`device`), a podstage client's stream
//! ticket and Moonlight's connect facts (`stream`) and the streamed login
//! (`login`).
//!
//! Every entry that takes a sandbox from a caller refuses a device that
//! may not open it with `forbidden` before anything else
//! (`auth::rights::require`); the state, a job and a refusal are cut to
//! what their reader may see at the hand-out ([`reader`]). The one state
//! build judges the gates as [`any_device`], an id no device holds, so no
//! rights check runs inside it: there it would refuse every sandbox and
//! blank every device's blockers.

use std::time::Duration;

use podstage_proto::api::{
    CallerKind, DeviceRight, GameLibrary, HostInfo, JobSummary, LogLine, LogPage, LogQuery,
    PlaySandbox, PlayStatus, PreviewQuery, SessionEntry, SessionLimits, StartCheck, StartRequest,
    Started, State, StopRequest, Stopped, limits,
};
use podstage_proto::host::StreamPhase;
use podstage_proto::{Blocker, Code, DeviceId, Sid};

use crate::auth::rights;
use crate::config::{self, Config, SandboxConfig};
use crate::error::{Error, Result};
use crate::games::model::{self, Roots};
use crate::library;
use crate::locks;
use crate::logs as journal;
use crate::monitor::{self, Monitor};
use crate::ops::settings;
use crate::podman::argv::Host;
use crate::podman::calls::Inspect;
use crate::podman::image;
use crate::prefix::desktop;
use crate::run::{Caller, Ctx, Progress};
use crate::sandbox::surface_out;
use crate::session::state;
use crate::session::{
    Facts, Kind, Listing, SessionInfo, admission, gates, headlink, lifecycle, way,
};
use crate::steam::{Fact, login as steam_login};

mod device;
mod into;
mod login;
mod queued;
pub mod reader;
mod refusal;
mod stream;
mod streams;
mod view;

pub use device::{
    BROWSER_JOIN_REFUSED, CANCEL_WAIT, cancel_stream, device_cancel, device_launch,
    device_launch_on, device_resume, end_revoked, held, revoked_stream,
};
pub use login::{
    finish_gate, finish_login, finish_login_on, login, login_gate, login_on, login_request,
};
pub use refusal::{failure, still_starting_text};
pub use stream::{ASK_WAIT, TICKET_WAIT, connect, global_ipv4, stream_ticket};
pub use streams::streams;
pub use view::guest;
use view::{entry, foreign_entry, session_stream};

/// What the preview waits for podman.
const PREVIEW_INSPECT: Duration = Duration::from_secs(5);

/// The id in [`any_device`]. It names no paired device and is stored
/// nowhere.
const ANY_DEVICE: &str = "00000000";

/// A caller that stands for every device: the one build of the state judges
/// the gates as it, and [`at_host`] takes back what only a device is asked.
pub fn any_device() -> Caller {
    DeviceId::parse(ANY_DEVICE).map_or(Caller::Local, Caller::Device)
}

/// A device's `state` as a reader at the host reads it (the socket, the
/// local web session, the tray): without `desktop_steam`, the one gate only
/// a device meets. With it, the tray's Start would open the page for a
/// question the start never asks there.
pub fn at_host(state: &State) -> State {
    let mut state = state.clone();
    state.caller = CallerKind::Local;
    for sandbox in &mut state.sandboxes {
        sandbox.blockers.retain(|b| b.code != Code::DesktopSteam);
        if sandbox.status == PlayStatus::Blocked && sandbox.blockers.is_empty() {
            sandbox.status = PlayStatus::Ready;
        }
    }
    state
}

/// Every installed game of the host as `caller` may see it
/// ([`library::list`]).
pub fn library(ctx: &Ctx, caller: Caller) -> Result<GameLibrary> {
    library::list(ctx, caller)
}

/// The blockers a start with `req` meets now (F-SES-06), with what the
/// game model says filled in: the games a desktop process holds and every
/// seat's game mounts; for a device that only plays as
/// [`reader::blockers`] leaves them. `Code::Forbidden` for a sandbox the
/// caller may not open, `Code::NotFound` for an unknown sandbox,
/// `Code::ManageOnly` as [`reader::require`], `Code::Invalid` for a `game`
/// the sandbox does not contain.
pub fn start_check(ctx: &Ctx, caller: Caller, req: StartRequest) -> Result<StartCheck> {
    let closes = [req.confirm_desktop_steam, req.always_close_desktop_steam];
    reader::require(ctx, &caller, &req.sandbox, closes)?;
    library::require(ctx, &config::load(ctx)?, &req.sandbox, req.game.as_deref())?;
    let mut blockers = blockers(ctx, caller.clone(), &req)?;
    if rights::access(ctx, &caller)?.plays_only() {
        reader::blockers(&mut blockers);
    }
    Ok(StartCheck { blockers })
}

fn blockers(ctx: &Ctx, caller: Caller, req: &StartRequest) -> Result<Vec<Blocker>> {
    gates::check_with(ctx, caller, req, |cfg, facts| {
        filled(ctx, cfg, &req.sandbox, facts)
    })
}

/// [`lifecycle::fill`] for a start of `sid`.
fn filled(ctx: &Ctx, cfg: &Config, sid: &Sid, facts: &mut Facts) -> Result<()> {
    let shown = model::shown(cfg, &Roots::resolve(&ctx.paths), sid)?;
    let hits = desktop::hits(ctx, &shown.iter().collect::<Vec<_>>());
    lifecycle::fill(ctx, cfg, &shown, &hits, facts);
    Ok(())
}

/// The refusals of a start that answer before any lane is busy: a sandbox
/// the caller may not open (`Code::Forbidden`, first: a later refusal
/// would tell a device whether the sandbox exists), an answer only a
/// managing one gives (`Code::ManageOnly`), an unknown sandbox
/// (`Code::NotFound`), a resolution that names none or a `game` the sandbox
/// does not contain (`Code::Invalid`).
pub fn start_request(ctx: &Ctx, caller: &Caller, req: &StartRequest) -> Result<()> {
    reader::require(
        ctx,
        caller,
        &req.sandbox,
        [req.confirm_desktop_steam, req.always_close_desktop_steam],
    )?;
    let cfg = config::load(ctx)?;
    lifecycle::resolution(&cfg, req)?;
    library::require(ctx, &cfg, &req.sandbox, req.game.as_deref())
}

/// What refuses a start before it is a job: `Code::Forbidden` for a
/// sandbox the caller may not open, `Code::Busy` while another process
/// holds the sandbox's session lock, `Code::Blocked` with the blockers of
/// [`start_check`]. The start decides again under its lock.
pub fn start_gate(ctx: &Ctx, caller: Caller, req: StartRequest) -> Result<()> {
    rights::require(ctx, &caller, &req.sandbox)?;
    unlocked(ctx, &req.sandbox)?;
    let found = blockers(ctx, caller, &req)?;
    if found.is_empty() {
        return Ok(());
    }
    let codes: Vec<&str> = found.iter().map(|b| b.code.as_str()).collect();
    Err(Error::new(Code::Blocked, codes.join(", ")).blockers(found))
}

/// What refuses a stop before it is a job: `Code::Forbidden` for a name the
/// caller may not open (the runtime session included, for a device with a
/// list), `Code::NotFound` for a name that is no sandbox, the runtime
/// session or a session state, `Code::Busy` while another process holds
/// the session lock. The stop makes the lock file of the name and lock
/// files are never removed: past 1024 of them the guards that list the
/// locks answer `no_answer` for good.
pub fn stop_gate(ctx: &Ctx, caller: &Caller, req: &StopRequest) -> Result<()> {
    let sid = &req.sandbox;
    rights::require(ctx, caller, sid)?;
    let configured =
        *sid == Sid::RUNTIME || config::load(ctx)?.sandboxes.iter().any(|s| &s.name == sid);
    // A state that does not read is a session too.
    if !configured && matches!(state::load(ctx, sid), Ok(None)) {
        return Err(Error::new(
            Code::NotFound,
            format!("no sandbox named {sid}"),
        ));
    }
    unlocked(ctx, sid)
}

fn unlocked(ctx: &Ctx, sid: &Sid) -> Result<()> {
    // The work on Steam's orders ends for what is asked.
    if locks::sandbox_busy(ctx, sid) && !way::working(ctx) {
        return Err(Error::new(
            Code::Busy,
            format!("another podstage process is starting or stopping {sid}"),
        ));
    }
    Ok(())
}

/// Starts the session of `req.sandbox` (`lifecycle::start`).
/// `Code::Forbidden` for a sandbox the caller may not open, checked again
/// here with [`reader::require`]: rights narrowed after the gate refuse
/// the job.
pub fn start(
    ctx: &Ctx,
    caller: Caller,
    req: StartRequest,
    progress: &dyn Progress,
) -> Result<Started> {
    reader::require(
        ctx,
        &caller,
        &req.sandbox,
        [req.confirm_desktop_steam, req.always_close_desktop_steam],
    )?;
    lifecycle::start(ctx, caller, &req, progress)
}

/// [`start`] with `app` queued (`lifecycle::start_queued`): the session
/// runs Big Picture and its first launch starts the app once Steam's UI is
/// up. Only the CLI queues an app; no API request carries one (R-SRV-09).
pub fn start_queued(
    ctx: &Ctx,
    caller: Caller,
    req: StartRequest,
    app: u64,
    progress: &dyn Progress,
) -> Result<Started> {
    rights::require(ctx, &caller, &req.sandbox)?;
    lifecycle::start_queued(ctx, caller, &req, app, progress, &Host::this(ctx))
}

/// Follows the journal of the session of `sid` started at `started`
/// (`logs::follow`): each line to `on_line`, until that session stops or
/// `go_on` says false.
pub fn attach(
    ctx: &Ctx,
    sid: &Sid,
    started: u64,
    on_line: &mut dyn FnMut(&journal::Line),
    go_on: &dyn Fn() -> bool,
) -> Result<()> {
    journal::follow(ctx, sid, started, on_line, go_on)
}

/// Stops the session of `req.sandbox` (`lifecycle::stop`); `since` names
/// the start the caller saw, and a later session keeps running.
/// `Code::Forbidden` as for [`stop_gate`].
pub fn stop(ctx: &Ctx, caller: Caller, req: StopRequest) -> Result<Stopped> {
    rights::require(ctx, &caller, &req.sandbox)?;
    // Steam at work on the orders is no session of anybody: it ends for a
    // start, and with its orders.
    let run =
        state::load(ctx, &req.sandbox).is_ok_and(|r| r.is_some_and(|r| r.kind == Kind::Orders));
    let stopped = !run && lifecycle::stop(ctx, &req.sandbox, req.since)?;
    Ok(Stopped {
        sandbox: req.sandbox,
        stopped,
    })
}

/// The newest preview picture of the session of `req.sandbox`
/// (`monitor::preview`), `Code::NoPreview` when there is none. A session
/// whose container is gone has none: its state outlives it until it is
/// reaped, and its last frame would show as the running picture.
/// `Code::Forbidden` for a sandbox the caller may not open.
pub fn preview(ctx: &Ctx, caller: Caller, req: PreviewQuery) -> Result<Vec<u8>> {
    rights::require(ctx, &caller, &req.sandbox)?;
    let picture = monitor::preview(ctx, &req.sandbox).filter(|_| live(ctx, &req.sandbox));
    picture.ok_or_else(|| {
        Error::new(
            Code::NoPreview,
            format!("{} has no preview picture", req.sandbox),
        )
    })
}

/// Whether the container of `sid`'s session lives, or podman does not say.
fn live(ctx: &Ctx, sid: &Sid) -> bool {
    let record = state::load(ctx, sid).ok().flatten();
    state::container_lives(ctx, sid, record.as_ref(), PREVIEW_INSPECT)
}

/// The log lines of one sandbox's sessions, or of every session the
/// caller may open, after `req.cursor`; `limit` is held within 1 and the
/// contract's most. While the journal does not answer the page is empty
/// and keeps the cursor. `Code::Forbidden` for a named sandbox the caller
/// may not open, `Code::Invalid` for a name that is neither a sandbox nor
/// the runtime session.
pub fn logs(ctx: &Ctx, caller: Caller, req: LogQuery) -> Result<LogPage> {
    if let Some(sid) = &req.sandbox {
        rights::require(ctx, &caller, sid)?;
    }
    let cfg = config::load(ctx)?;
    let sids: Vec<Sid> = match req.sandbox {
        Some(sid) if sid == Sid::RUNTIME || cfg.sandboxes.iter().any(|s| s.name == sid) => {
            vec![sid]
        }
        Some(sid) => {
            return Err(Error::new(Code::Invalid, format!("no sandbox named {sid}")));
        }
        None => {
            let open = rights::of(ctx, &caller)?;
            let known = cfg.sandboxes.iter().map(|s| s.name.clone());
            known
                .chain([Sid::RUNTIME])
                .filter(|sid| open.allows(sid))
                .collect()
        }
    };
    let limit = req.limit.map_or(limits::LOGS_LIMIT_DEFAULT, |l| {
        u64::from(l).clamp(1, limits::LOGS_LIMIT_MAX)
    });
    let limit = u32::try_from(limit).unwrap_or(u32::MAX);
    let lines = journal::read(ctx, &sids, req.cursor.as_deref(), limit).unwrap_or_else(|e| {
        log::warn!("the session log cannot be read: {e}");
        Vec::new()
    });
    let cursor = lines
        .last()
        .map(|l| l.cursor.clone())
        .filter(|c| !c.is_empty())
        .or(req.cursor)
        .unwrap_or_default();
    let lines = lines
        .into_iter()
        .map(|l| LogLine {
            sandbox: l.sandbox,
            t: l.t,
            msg: l.msg,
        })
        .collect();
    Ok(LogPage { lines, cursor })
}

/// [`state_with`] from a monitor that remembers nothing, cut to what
/// `caller` may see ([`reader::state`]); `jobs` are taken as given.
pub fn state(ctx: &Ctx, caller: Caller, jobs: Vec<JobSummary>) -> Result<State> {
    let mut state = state_with(ctx, caller.clone(), jobs, &mut Monitor::new())?;
    reader::state(&mut state, &rights::access(ctx, &caller)?);
    Ok(state)
}

/// The state the surfaces poll, from one listing and one look of
/// `monitor`: each session that runs or is reserved (a session of an older
/// install as `foreign`) with what it does, each sandbox with its status
/// and, while it is free, the gates that hold now for `caller`, and the
/// host's load while a session runs. `jobs` are the service's. Every
/// sandbox reads `allowed` and the right is manage: a reader's rights are
/// applied at its hand-out ([`reader::state`]), never here, where `caller`
/// judges only the gates.
pub fn state_with(
    ctx: &Ctx,
    caller: Caller,
    jobs: Vec<JobSummary>,
    monitor: &mut Monitor,
) -> Result<State> {
    state_of(ctx, caller, jobs, monitor, None)
}

/// [`state_with`] with the session image's facts from `image`, the
/// service's [`image::Cache`]: a poll asks podman for the image only when
/// the facts are no longer current, never once per poll.
pub fn state_cached(
    ctx: &Ctx,
    caller: Caller,
    jobs: Vec<JobSummary>,
    monitor: &mut Monitor,
    image: &image::Cache,
) -> Result<State> {
    state_of(ctx, caller, jobs, monitor, Some(image))
}

fn state_of(
    ctx: &Ctx,
    caller: Caller,
    jobs: Vec<JobSummary>,
    monitor: &mut Monitor,
    image: Option<&image::Cache>,
) -> Result<State> {
    let cfg = config::load(ctx)?;
    let (listed, listing, rows) = lifecycle::listing_rows(ctx);
    let seen = monitor.snapshot_with(ctx, &cfg, rows.as_deref());
    let counted: Vec<&SessionInfo> = listed.iter().filter(|s| s.counts()).collect();
    let foreign = matches!(listing, Listing::Answered { foreign: true });
    let mut sessions: Vec<SessionEntry> = counted.iter().map(|s| entry(ctx, &cfg, s)).collect();
    for session in &mut sessions {
        let looked = seen
            .sessions
            .iter()
            .find(|s| Some(&s.sandbox) == session.sandbox.as_ref() && s.running != Inspect::Absent);
        if let Some(looked) = looked {
            session.game = looked.game.clone();
            session.perf = looked.perf.clone();
            session.preview = looked.preview;
            session.desktop_steam = looked.desktop_steam;
            session.desktop_games = looked.desktop_games.clone();
            session.quality = looked.quality.clone();
            session.refused = looked.refused.clone();
            session.saves_elsewhere = looked.saves_elsewhere.clone();
            session.first_frame = looked.first_frame;
            session.stream = session_stream(ctx, &looked.sandbox, looked.started);
            // A hold belongs to a running app: with no stream of this start
            // (none yet, or idle) a hold is one of an app run that ended.
            let idle = session
                .stream
                .as_ref()
                .is_none_or(|s| s.state == StreamPhase::Idle);
            session.launch = looked.launch.clone().filter(|_| !idle);
        }
    }
    if foreign {
        sessions.push(foreign_entry());
    }
    sessions.sort_by_key(|s| s.since);
    let mut gates = Gates {
        ctx,
        cfg: &cfg,
        caller: &caller,
        listed: &listed,
        listing: &listing,
        image,
        machine: None,
    };
    let sandboxes = cfg
        .sandboxes
        .iter()
        .map(|s| gates.play_sandbox(s))
        .collect();
    let running = u32::try_from(counted.len() + usize::from(foreign)).unwrap_or(u32::MAX);
    Ok(State {
        sessions,
        sandboxes,
        jobs,
        config_rev: config::revision(ctx),
        limits: SessionLimits {
            max_sessions: cfg.host.max_sessions,
            running,
        },
        host: HostInfo {
            fps_millihz: true,
            library: true,
            own_guide: true,
            sealed: true,
            beside: true,
            steam_orders: true,
            stream_game: true,
            hdr: cfg.experimental.contains("hdr"),
            name: cfg.host.name_in_use(ctx),
            load: seen.load,
            up: headlink::probe(ctx, Duration::ZERO),
            port: cfg.host.port_base,
            mouse_keyboard: cfg.host.mouse_keyboard,
        },
        old_config_present: config::old_config_present(ctx),
        hint: settings::hint(ctx, caller.clone()).unwrap_or_else(|e| {
            log::warn!("the hint on an old config cannot be read: {e}");
            false
        }),
        caller: match caller {
            Caller::Local => CallerKind::Local,
            Caller::Device(_) => CallerKind::Device,
        },
        right: DeviceRight::Manage,
        // One answer serves every reader: the route adds the reader's own.
        offers: None,
        wake: None,
        steam: super::steam::state(ctx, running > 0),
    })
}

/// The Steam of `entry` has a login; one that cannot be read has none to
/// show.
fn signed_in(ctx: &Ctx, cfg: &Config, entry: &SandboxConfig) -> bool {
    cfg.home_dir(&ctx.paths, entry)
        .is_ok_and(|home| steam_login::logged_in(&home) == Fact::Yes)
}

/// The start gates of every free sandbox of one state. What all sandboxes
/// share is read once, at the first free one.
struct Gates<'a> {
    ctx: &'a Ctx,
    cfg: &'a Config,
    caller: &'a Caller,
    listed: &'a [SessionInfo],
    listing: &'a Listing,
    image: Option<&'a image::Cache>,
    machine: Option<gates::Machine>,
}

impl Gates<'_> {
    /// A sandbox as Play shows it: running or reserved from the listing,
    /// else blocked or ready by the gates a start with no answers meets now
    /// (read as for [`start_check`]; facts that cannot be read block).
    fn play_sandbox(&mut self, entry: &SandboxConfig) -> PlaySandbox {
        let own = self
            .listed
            .iter()
            .find(|s| s.sid == entry.name && s.counts());
        let (status, blockers) = match own {
            Some(s) if s.running == Inspect::Running || !s.reserved => {
                (PlayStatus::Running, Vec::new())
            }
            Some(_) => (PlayStatus::Reserved, Vec::new()),
            None => {
                let blockers = self.now(entry);
                let status = if blockers.is_empty() {
                    PlayStatus::Ready
                } else {
                    PlayStatus::Blocked
                };
                (status, blockers)
            }
        };
        PlaySandbox {
            name: entry.name.clone(),
            steam: entry.steam,
            surface: surface_out(entry.surface),
            resolution: entry.resolution.clone(),
            dynamic_resolution: entry.dynamic_resolution,
            status,
            blockers,
            allowed: true,
            steam_login: entry.steam && signed_in(self.ctx, self.cfg, entry),
        }
    }

    /// The blockers of a start of `entry` with no answers.
    fn now(&mut self, entry: &SandboxConfig) -> Vec<Blocker> {
        let (ctx, cfg, image) = (self.ctx, self.cfg, self.image);
        let machine = self.machine.get_or_insert_with(|| {
            let mut machine = gates::Machine::read_with(ctx, cfg, image);
            lifecycle::fill_games(ctx, cfg, &mut machine.seats);
            machine
        });
        let req = StartRequest {
            sandbox: entry.name.clone(),
            resolution: None,
            surface: None,
            force: false,
            close_sandbox_steam: false,
            confirm_desktop_steam: false,
            always_close_desktop_steam: false,
            leave_out_taken_over: false,
            game: None,
        };
        let mut facts = gates::facts_from(ctx, cfg, entry, &req, self.caller.clone(), machine);
        facts.listing = self.listing.clone();
        match model::shown(cfg, &Roots::resolve(&ctx.paths), &entry.name) {
            Ok(shown) => {
                let hits = desktop::hits(ctx, &shown.iter().collect::<Vec<_>>());
                facts.host_lock = lifecycle::held(&shown, &hits);
                admission::blockers(cfg, &entry.name, Kind::Play, self.listed, &facts)
            }
            Err(e) => {
                log::warn!("{}: the start gates cannot be read: {e}", entry.name);
                vec![Blocker::new(Code::NoAnswer, e.detail, Vec::new())]
            }
        }
    }
}

//! The work on the orders for Steam's games: with the sandbox off, games
//! are removed and installs asked for in Steam's manifests; then the
//! sandbox's own Steam runs with nobody connected until it has loaded them
//! (`Kind::Orders`).
//!
//! One process works at a time ([`locks::steam_run`]), and only while no
//! session of this host runs: the folder it writes is the lower layer of
//! their overlays. A session somebody starts goes first
//! ([`crate::session::way`]): the work ends within seconds and its orders
//! stay. What an order came to is in the orders' file after every step, so
//! a process that dies in the middle leaves what the next one needs: an
//! open order, Steam's own manifest with the half download, and the run's
//! session, which the next one takes over.

use std::path::PathBuf;
use std::time::{Duration, Instant, UNIX_EPOCH};

use podstage_proto::api::{SteamAction, SteamOrderState, SteamWait};
use podstage_proto::host::StreamPhase;
use podstage_proto::{ApiError, Code, Sid};

use crate::config::{self, Config};
use crate::error::Result;
use crate::locks;
use crate::podman::argv::Host;
use crate::podman::calls::{self, Inspect};
use crate::run::{Ctx, Progress};
use crate::session::lifecycle::{self, Work};
use crate::session::state::{self, Record};
use crate::session::{Kind, way};
use crate::steam::installed::{self, Status, Steamapps};
use crate::steam::orders::{self, Order};
use crate::steam::shared::{self, Place};

use super::{desktop, desktop_open, next, sandbox_open};

mod prepare;
mod seen;
mod tools;
mod why;

use seen::Seen;
use why::{ASKS, ASKS_SHARED, DIED, NO_SPACE, NOT_TOLD, SIGNED_OUT};

/// How long no session ran before the work begins: the sign-in over the
/// stream ends one session and starts the next, and somebody who leaves a
/// game may come right back.
pub const QUIET: Duration = Duration::from_secs(30);
/// One look at what Steam does per this.
const LOOK: Duration = Duration::from_secs(2);
/// One look whether a start waits per this.
const ASKED: Duration = Duration::from_millis(500);
/// So many times in a row Steam may end by itself or give its downloads up:
/// it is started once more.
const DEATHS: u32 = 2;
/// So many runs in a row may do nothing but bring a game's tool.
const TOOL_RUNS: u32 = 3;
/// So long the updates wait that Steam tried beside the ordered ones.
const PUT_OFF: Duration = Duration::from_secs(24 * 60 * 60);
/// `UpdateResult` of a disk that is full.
const DISK_FULL: u32 = 12;
const INSPECT: Duration = Duration::from_secs(5);

/// What a call of [`work`] came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Worked {
    /// No order is open.
    Done,
    /// Open orders wait for this.
    Waits(SteamWait),
    /// Another process works on them.
    Elsewhere,
}

/// When the service begins the work.
#[derive(Debug, Default)]
pub struct Watch {
    /// The last sign of a session while orders were open, or of work that
    /// had to end.
    busy: Option<Instant>,
    /// No run without an order is left: they are looked for once, and after
    /// work that failed.
    looked: bool,
}

impl Watch {
    /// True once open orders can be worked on: no session ran for
    /// [`QUIET`]. One look at a file that is not there while nothing is
    /// ordered.
    pub fn due(&mut self, ctx: &Ctx) -> bool {
        let open = || orders::load(ctx).is_ok_and(|o| o.iter().any(Order::open));
        let open = orders::any(ctx) && open();
        let mut left = false;
        if !self.looked
            && let Ok(runs) = way::runs(ctx)
        {
            left = !runs.is_empty();
            self.looked = !left;
        }
        if !open && !left {
            return false;
        }
        let now = ctx.clock.monotonic();
        if session(ctx) {
            self.busy = Some(now);
            return false;
        }
        if locks::steam_run_busy(ctx) {
            return false;
        }
        self.busy
            .is_none_or(|at| now.saturating_duration_since(at) >= QUIET)
    }

    /// Notes what [`work`] came to: work that waits is tried again after
    /// [`QUIET`].
    pub fn worked(&mut self, ctx: &Ctx, came: &Result<Worked>) {
        if !matches!(came, Ok(Worked::Done)) {
            self.busy = Some(ctx.clock.monotonic());
        }
        // Its Steam may run on, with no order left that says so.
        self.looked &= came.is_ok();
    }
}

/// A start waits for the work to end, or a session has a state: it runs,
/// starts or is about to be reaped.
fn session(ctx: &Ctx) -> bool {
    let others = || {
        state::sids(ctx).is_ok_and(|sids| {
            sids.iter()
                .any(|sid| !matches!(state::load_session(ctx, sid), Ok(None)))
        })
    };
    locks::steam_way_asked(ctx) || others()
}

/// Works on the open orders until none is left or something else goes
/// first. Blocks for as long as Steam loads. An error of one order is that
/// order's; the call fails for what keeps every order away, and no Steam
/// runs on then.
pub fn work(ctx: &Ctx, on: &Host, progress: &dyn Progress) -> Result<Worked> {
    let Some(_run) = locks::steam_run(ctx)? else {
        return Ok(Worked::Elsewhere);
    };
    let came = turns(ctx, on, progress);
    if came.is_err() {
        for (sid, record) in way::runs(ctx).unwrap_or_default() {
            if let Err(e) = way::end(ctx, &sid, &record) {
                log::warn!("{sid}: its Steam may run on: {e}");
            }
        }
    }
    came
}

fn turns(ctx: &Ctx, on: &Host, progress: &dyn Progress) -> Result<Worked> {
    // On the way the states of ended sessions go.
    lifecycle::listing(ctx);
    let (mut deaths, mut tool_runs, mut held) = (0, 0, false);
    // The shares paused before this run, unless another process began it.
    let mut paused = None;
    loop {
        let all = orders::load(ctx)?;
        let left = way::runs(ctx)?.into_iter().next();
        let sid = match (&left, next(&all)) {
            (Some((sid, _)), _) => sid.clone(),
            (None, Some(order)) => order.sandbox.clone(),
            (None, None) => return Ok(Worked::Done),
        };
        let cfg = config::load(ctx)?;
        let desktop = desktop_open(ctx, &cfg);
        let removes = all.iter().any(|o| o.open() && o.removes());
        let waits = if session(ctx) {
            Some(SteamWait::Session)
        } else if sandbox_open(ctx, &cfg, &sid, left.is_some()) {
            Some(SteamWait::SandboxSteam)
        } else if desktop && (left.is_some() || !removes) {
            Some(SteamWait::DesktopSteam)
        } else {
            None
        };
        if let Some(why) = waits {
            if let Some((sid, record)) = &left {
                way::end(ctx, sid, record)?;
            }
            rest(ctx)?;
            return Ok(Worked::Waits(why));
        }
        let site = Site::of(ctx, &cfg, &sid)?;
        let record = match (left, &site) {
            (Some((sid, record)), None) => {
                way::end(ctx, &sid, &record)?;
                continue;
            }
            (None, None) => {
                fail_all(ctx, &sid, SIGNED_OUT)?;
                continue;
            }
            (Some((_, record)), Some(_)) => record,
            (None, Some(site)) => {
                if !site.prepare(ctx, desktop, progress)? {
                    continue;
                }
                paused = Some(site.at.paused());
                match site.start(ctx, on, held, progress)? {
                    Begun::Runs(record) => {
                        held = false;
                        *record
                    }
                    Begun::Held => {
                        held = true;
                        site.pause(ctx, QUIET);
                        continue;
                    }
                    Begun::Not => continue,
                    Begun::Later => {
                        rest(ctx)?;
                        return Ok(Worked::Waits(SteamWait::Soon));
                    }
                }
            }
        };
        let Some(site) = site else { continue };
        let end = site.follow(ctx, &record, progress)?;
        way::end(ctx, &sid, &record)?;
        if matches!(site.place, Place::Home)
            && let Err(e) = site.at.release(later(ctx), paused.take().as_ref())
        {
            log::warn!("{sid}: updates beside the ordered ones may be paused: {e}");
        }
        match end {
            End::Settled | End::Changed | End::Asked => (deaths, tool_runs) = (0, 0),
            End::Tools => (deaths, tool_runs) = (0, tool_runs + 1),
            End::Died { progressed: true } => deaths = 1,
            End::Died { progressed: false } => deaths += 1,
        }
        if deaths >= DEATHS || tool_runs >= TOOL_RUNS {
            fail_running(ctx, &sid, DIED)?;
            (deaths, tool_runs) = (0, 0);
        }
    }
}

/// What the start of a run came to.
enum Begun {
    Runs(Box<Record>),
    /// A session was faster, or its orders failed: the next look says it.
    Not,
    /// A port of the stream is in use, perhaps for a moment only.
    Held,
    /// The session image is not there, or of another version: after an
    /// update the service builds it by itself. Or a command works on the
    /// sandbox.
    Later,
}

/// Why the look at a run ended.
enum End {
    /// Every order it worked on is done or failed.
    Settled,
    /// The tool of a game is there, the game comes with the next start.
    Tools,
    /// Something is to be removed, which needs Steam off.
    Changed,
    /// A start, or a Steam outside, goes first.
    Asked,
    /// Steam is gone or gave the downloads up; `progressed`: an order got done before.
    Died { progressed: bool },
}

/// The sandbox a run works in.
struct Site {
    sid: Sid,
    home: PathBuf,
    place: Place,
    at: Steamapps,
}

impl Site {
    /// None for a sandbox that is gone or has no Steam.
    fn of(ctx: &Ctx, cfg: &Config, sid: &Sid) -> Result<Option<Site>> {
        let entry = cfg.sandboxes.iter().find(|s| &s.name == sid && s.steam);
        let Some(entry) = entry else {
            return Ok(None);
        };
        let home = cfg.home_dir(&ctx.paths, entry)?;
        let place = shared::place(ctx, cfg)?;
        Ok(Some(Site {
            sid: sid.clone(),
            at: Steamapps::of(&place, &home),
            home,
            place,
        }))
    }

    /// The open orders of this sandbox.
    fn open(&self, ctx: &Ctx) -> Result<Vec<Order>> {
        let mut open = orders::load(ctx)?;
        open.retain(|o| o.open() && o.sandbox == self.sid);
        Ok(open)
    }

    /// `held`: the start before met a port in use, so one more is a failure.
    fn start(&self, ctx: &Ctx, on: &Host, held: bool, progress: &dyn Progress) -> Result<Begun> {
        progress.step("Steam starts to load what is ordered");
        let games = match self.place {
            Place::Shared(_) => Vec::new(),
            Place::Home => desktop::folders(ctx, &self.theirs(ctx)?)?,
        };
        let steamapps = self.at.path();
        let work = match &self.place {
            Place::Shared(_) => Work::Folder(&steamapps),
            Place::Home => Work::Home(&games),
        };
        let started = lifecycle::orders_on(ctx, &self.sid, work, progress, on);
        let Err(e) = started else {
            let record = state::load(ctx, &self.sid)?.filter(|r| r.kind == Kind::Orders);
            return Ok(record.map_or(Begun::Not, |r| Begun::Runs(Box::new(r))));
        };
        log::warn!("{}: Steam did not start for its orders: {e}", self.sid);
        // The gates of the run met it; the next look says so.
        if matches!(e.code, Code::Busy | Code::Blocked) && session(ctx) {
            return Ok(Begun::Not);
        }
        let refused = e.code;
        if refused == Code::PortBusy && !held {
            return Ok(Begun::Held);
        }
        let gates = ApiError::from(e).blockers.unwrap_or_default();
        if refused == Code::Busy || gates.iter().any(|b| b.code == Code::ImageMissing) {
            return Ok(Begun::Later);
        }
        fail_running(ctx, &self.sid, &why::refused(refused, gates.first()))?;
        Ok(Begun::Not)
    }

    /// Looks at what Steam does until something ends the run.
    fn follow(&self, ctx: &Ctx, record: &Record, progress: &dyn Progress) -> Result<End> {
        let mut seen = Seen::new(ctx, desktop::touched(ctx, &self.theirs(ctx)?));
        loop {
            if self.nap(ctx) {
                return Ok(End::Asked);
            }
            // Installs and updates that came since wait for these.
            let (removes, mut running): (Vec<Order>, Vec<Order>) =
                self.open(ctx)?.into_iter().partition(Order::removes);
            running.retain(|o| o.state == SteamOrderState::Running);
            // `asked`: those Steam knows of; the others wait for a tool.
            let (mut left, mut asked, mut stuck) = (0, 0, 0);
            let now = ctx.clock.monotonic();
            for order in &running {
                let status = self.at.status(order.appid);
                let clear = status.as_ref().is_some_and(Status::current);
                let clear = seen.clear(now, order.appid, clear);
                if self.settle(ctx, order, clear, progress)? {
                    seen.progressed = true;
                    continue;
                }
                left += 1;
                asked += u32::from(status.is_some());
                stuck += u32::from(status.is_some_and(|s| s.stuck()));
            }
            if !self.lives(ctx, record, seen.look()) {
                return Ok(if left == 0 {
                    End::Settled
                } else {
                    End::Died {
                        progressed: seen.progressed,
                    }
                });
            }
            if left > 0 && stuck == left {
                // The next start of Steam loads them from the beginning.
                return Ok(End::Died {
                    progressed: seen.progressed,
                });
            }
            if removes.iter().any(|o| o.dropped) || seen.gathered(now, &removes) {
                return Ok(End::Changed);
            }
            if asked == 0 && !self.at.loads_tools() {
                // Steam names a tool a moment after the game that needs it.
                seen.idle += 1;
                if seen.idle > 2 {
                    return Ok(if left == 0 { End::Settled } else { End::Tools });
                }
                continue;
            }
            seen.idle = 0;
            let files = || desktop::touched(ctx, &self.theirs(ctx).unwrap_or_default());
            if seen.still(now, self.pulse(), files) {
                let why = match self.place {
                    Place::Shared(_) => ASKS_SHARED,
                    Place::Home => ASKS,
                };
                fail_running(ctx, &self.sid, why)?;
                return Ok(End::Settled);
            }
        }
    }

    /// Waits for `time`, or until something goes first.
    fn pause(&self, ctx: &Ctx, time: Duration) {
        let until = ctx.clock.monotonic() + time;
        while ctx.clock.monotonic() < until && !self.nap(ctx) {}
    }

    /// Waits for the next look; true when something goes first.
    fn nap(&self, ctx: &Ctx) -> bool {
        let until = ctx.clock.monotonic() + LOOK;
        while ctx.clock.monotonic() < until {
            if session(ctx) {
                return true;
            }
            ctx.clock.sleep(ASKED);
        }
        config::load(ctx)
            .is_ok_and(|cfg| desktop_open(ctx, &cfg) || sandbox_open(ctx, &cfg, &self.sid, true))
    }

    /// `order` updates a game in a library of the desktop's Steam.
    fn on_desktop(&self, order: &Order) -> bool {
        order.action == SteamAction::Update
            && matches!(self.place, Place::Home)
            && !self.at.has_folder(&order.installdir)
    }

    /// The orders this run works on in the desktop's libraries.
    fn theirs(&self, ctx: &Ctx) -> Result<Vec<Order>> {
        let mut orders = self.open(ctx)?;
        orders.retain(|o| o.state == SteamOrderState::Running && self.on_desktop(o));
        Ok(orders)
    }

    /// Writes down where `order` is; true once it is done or failed.
    /// `clear`: what an update of the desktop's game takes for done of which
    /// no newer build is known.
    fn settle(
        &self,
        ctx: &Ctx,
        order: &Order,
        clear: bool,
        progress: &dyn Progress,
    ) -> Result<bool> {
        let status = self.at.status(order.appid);
        let on_desktop = self.on_desktop(order);
        let there = |s: &Status| {
            s.current()
                && match order.wanted {
                    Some(wanted) if s.build >= wanted => true,
                    // That build was taken back, and Steam loaded another.
                    Some(_) => clear && Some(s.build) > order.base,
                    None => clear,
                }
        };
        let ready = |s: &Status| s.complete() || on_desktop && there(s);
        if status.as_ref().is_some_and(ready) {
            match on_desktop.then(|| desktop::told(ctx, &self.home, order)) {
                None | Some(Ok(true)) => {}
                // The next look ends the run.
                Some(Ok(false)) => return Ok(false),
                Some(Err(e)) => {
                    log::warn!("{}: app {}: {e}", self.sid, order.appid);
                    fail(ctx, order, NOT_TOLD)?;
                    return Ok(true);
                }
            }
            progress.step(&format!("{} is ready", order.name));
            if order.action == SteamAction::Install && matches!(self.place, Place::Shared(_)) {
                show(ctx, &self.sid, order.appid)?;
            }
            orders::done(ctx, order)?;
            return Ok(true);
        }
        if status.as_ref().is_some_and(|s| s.result == DISK_FULL) {
            fail(ctx, order, NO_SPACE)?;
            return Ok(true);
        }
        // Before Steam loads anything its size is that of the last time.
        let loaded = self.at.loaded(order.appid);
        let total = status.and_then(|s| s.to_stage).filter(|_| loaded > 0);
        let done = total.map(|t| loaded.min(t));
        if (done, total) != (order.done_bytes, order.total_bytes) && total.is_some() {
            orders::change(ctx, order.appid, order.action, |o| {
                o.done_bytes = done;
                o.total_bytes = total;
            })?;
            progress.step(&percent(&order.name, done, total));
        }
        Ok(false)
    }

    /// Steam runs still, by the streamer; `ask` podman too, since a
    /// container that was killed leaves the streamer's last word.
    fn lives(&self, ctx: &Ctx, record: &Record, ask: bool) -> bool {
        let gone = || {
            let container = record.container.as_deref().unwrap_or_default();
            matches!(
                calls::inspect(ctx, container, INSPECT),
                Inspect::Absent | Inspect::Dead
            )
        };
        way::phase(ctx, &self.sid) == Some(StreamPhase::Starting) && !(ask && gone())
    }

    /// Changes while Steam works: on the games, or on itself, as a Steam
    /// that updates before it signs in.
    fn pulse(&self) -> (u64, u64) {
        (self.at.pulse(), installed::own_update(&self.home))
    }
}

/// When what a run could not update is tried again.
fn later(ctx: &Ctx) -> u64 {
    let now = ctx.clock.now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_secs() + PUT_OFF.as_secs()
}

fn percent(name: &str, done: Option<u64>, total: Option<u64>) -> String {
    let (done, total) = (done.unwrap_or(0), total.unwrap_or(0).max(1));
    format!("{name}: {} %", done.saturating_mul(100) / total)
}

fn fail(ctx: &Ctx, order: &Order, why: &str) -> Result<()> {
    // Nobody reads why a cancelled one did not go: it is asked for again.
    if order.dropped {
        return orders::done(ctx, order);
    }
    orders::change(ctx, order.appid, order.action, |o| o.fail(why))
}

fn fail_where(ctx: &Ctx, sid: &Sid, which: impl Fn(&Order) -> bool, why: &str) -> Result<()> {
    orders::alter(ctx, |orders| {
        orders.retain(|o| !(o.dropped && o.sandbox == *sid && which(o)));
        for order in orders.iter_mut() {
            if order.open() && order.sandbox == *sid && which(order) {
                order.fail(why);
            }
        }
    })
    .map(drop)
}

fn fail_all(ctx: &Ctx, sid: &Sid, why: &str) -> Result<()> {
    fail_where(ctx, sid, |_| true, why)
}

fn fail_running(ctx: &Ctx, sid: &Sid, why: &str) -> Result<()> {
    fail_where(ctx, sid, |o| o.state == SteamOrderState::Running, why)
}

/// The orders wait again: nothing works on them.
fn rest(ctx: &Ctx) -> Result<()> {
    orders::alter(ctx, |orders| {
        for order in orders.iter_mut() {
            if order.state == SteamOrderState::Running {
                order.state = SteamOrderState::Waiting;
            }
        }
    })
    .map(drop)
}

/// A new game joins the sandbox it was ordered for: one with a selection
/// (`apps`) would not show it, one without shows every game.
fn show(ctx: &Ctx, sid: &Sid, appid: u32) -> Result<()> {
    config::update(ctx, |cfg| {
        let entry = cfg.sandboxes.iter_mut().find(|s| &s.name == sid);
        if let Some(entry) = entry.filter(|s| !s.apps.is_empty() && !s.apps.contains(&appid)) {
            entry.apps.push(appid);
        }
        Ok(())
    })
}

/// A removed game starts no session any more. The selections (`apps`) keep
/// it: one that got empty would mean every game.
fn forget(ctx: &Ctx, appid: u32) -> Result<()> {
    config::update(ctx, |cfg| {
        for entry in &mut cfg.sandboxes {
            if entry.autostart_app == Some(appid) {
                entry.autostart_app = None;
            }
        }
        Ok(())
    })
}

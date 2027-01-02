//! The long part of a start, after its reservation and under its session
//! lock (R-RUN-01, R-SAV-28): the Steam clients in the way, the port
//! probe, the provisioning (without Steam only the compat tool links), the
//! games (leave-out, carry, seed, Proton build check, shortcuts, save
//! plan; a login has none of this), the session files and the session
//! binary, the arguments
//! through `podman::argv::gather` (whose link check walks every row and
//! bind again at every start), the dead own container removed, `podman
//! run`, the session LAN joined ([`lan`]), and the state rewritten with the
//! container id.
//!
//! Everything after the leave-out reads the one kept list: a game dropped
//! on the way is neither mounted nor autostarted, and its shortcut is not
//! written (R-RUN-02). A list read twice would mount a dropped game,
//! silently.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::{Origin, StartRequest};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{self, Config, SandboxConfig, Surface};
use crate::error::{Error, Result};
use crate::fsx;
use crate::games::model::{self, Facts as LeaveFacts, Game, GameFacts, Reason, Roots};
use crate::games::mounts::{Cause, HomeLink};
use crate::games::own::{self, Scope};
use crate::games::{carry, outward, places, shortcuts};
use crate::lease;
use crate::podman::argv::{self, Bind, Host, LeftOut, Mode, RunSpec};
use crate::podman::calls::{self, Running};
use crate::podman::cgroup;
use crate::podman::ports;
use crate::prefix::{self, desktop, pin, seed};
use crate::run::{Cmd, Ctx, Outcome, Progress};
use crate::sandbox::{self, hostlogin, provision};
use crate::saves::plan::{self, SavePlan};
use crate::session::files::{self, SessionGames};
use crate::session::{Kind, gates};

use super::state::{self, Record};
use super::{Work, first, lan, runs_steam, steam};

/// What `podman run -d` may take (R-RUN-09).
const RUN_TIMEOUT: Duration = Duration::from_secs(300);
/// The disconnect grace of a device's launch whose sandbox has none.
const DEVICE_GRACE_MIN: u32 = 10;

/// A start that failed past its reservation; `keep_state` when the
/// container may run (podman did not answer the run).
pub(super) struct Failed {
    pub error: Error,
    pub keep_state: bool,
}

impl From<Error> for Failed {
    fn from(error: Error) -> Failed {
        Failed {
            error,
            keep_state: false,
        }
    }
}

pub(super) struct Begin<'a> {
    pub ctx: &'a Ctx,
    pub req: &'a StartRequest,
    pub sid: &'a Sid,
    /// A login provisions nothing and keeps no game; the work on orders
    /// keeps none and joins no LAN.
    pub kind: Kind,
    /// Where orders go. Into a folder of the host nothing is provisioned.
    pub work: Option<Work<'a>>,
    /// An explicit surface of the request becomes the sandbox's
    /// ([`gates::remember`]); false for the start after a login and for one
    /// of a device that only plays.
    pub remember: bool,
    /// A device asked for it.
    pub for_device: bool,
    pub surface: Surface,
    pub taken_over: bool,
    /// The reservation as written.
    pub record: Record,
    /// podman's answer of the gates' listing; None when they had none.
    pub podman: Option<Running>,
    pub progress: &'a dyn Progress,
    pub on: &'a Host,
}

impl Begin<'_> {
    /// The steps; the container id.
    pub(super) fn run(mut self) -> std::result::Result<String, Failed> {
        let (ctx, sid) = (self.ctx, self.sid);
        let mut kept = self.req.clone();
        if !self.remember {
            kept.surface = None;
        }
        gates::remember(ctx, &config::load(ctx)?, self.kind, &kept)?;
        // With what the start stored; the surface and the resolution of
        // this start applied, as the session files take them from the
        // entry.
        let mut cfg = config::load(ctx)?;
        if let Some(entry) = cfg.sandboxes.iter_mut().find(|s| &s.name == sid) {
            entry.surface = self.surface;
            if !self.record.resolution.is_empty() {
                entry.resolution = self.record.resolution.clone();
            }
            // A device's launch with no grace waits 10 minutes for the
            // stream to come back (0.11 design 6.8): the session runs no
            // surface, so the idle stop ends it, and a cut connection must
            // not end the stream session at once.
            if self.record.origin == Origin::Device && entry.disconnect_grace_min == 0 {
                entry.disconnect_grace_min = DEVICE_GRACE_MIN;
            }
        }
        let entry = sandbox::find(&cfg, sid)?.clone();
        let home = self.record.home.clone();
        let steam = runs_steam(self.surface, entry.steam);
        if self.req.close_sandbox_steam {
            steam::close_sandbox(ctx, sid, &home, self.progress)?;
        }
        // The start owns the HOME from here: a host login lease of it ends,
        // also one whose Steam was just closed. A start refused before
        // keeps it; the host login goes on. A sandbox that never ran gets
        // its HOME here, before anything is staged into it.
        lease::end(ctx, sid, None)?;
        sandbox::make_home(&ctx.paths, &home, &cfg.home_keys(&entry))?;
        // Never for orders: podstage closes no Steam of the desktop for them.
        let same_account = steam
            && self.kind != Kind::Orders
            && steam::desktop(ctx, &cfg, self.req, &home, self.taken_over, self.progress)?;
        // Orders try again by themselves, and somebody's start waits for them.
        let outgoing = match self.kind {
            Kind::Orders => Duration::ZERO,
            _ => ports::OUTGOING_WAIT,
        };
        let held = files::ports(&entry)?;
        ports::probe_start(&*ctx.procs, &held, ports::WAIT, outgoing, self.progress)?;
        if self.kind != Kind::Login && self.work.and_then(Work::folder).is_none() {
            // Without Steam only the custom compat tools are linked: the
            // games list names a custom Proton by its path in the HOME.
            let (step, done) = if steam {
                let run = provision::run_with(ctx, sid, self.progress, self.podman.as_ref());
                ("provisioning", run.map(drop))
            } else {
                let linked = provision::link_tools(ctx, &home, self.progress);
                ("linking the custom compat tools", linked)
            };
            match done {
                Ok(()) => {}
                Err(e) if hostlogin::skippable(&e) => {
                    self.progress.step(&format!("{step} skipped: {}", e.detail));
                }
                Err(e) => return Err(e.into()),
            }
        }
        let games = match self.kind {
            Kind::Play => self.games(&cfg, &entry, &home, steam, same_account)?,
            kind @ (Kind::Login | Kind::Orders) => SessionGames {
                kept: Vec::new(),
                left_out: Vec::new(),
                save_plan: SavePlan::default(),
                autostart: None,
                app: files::App::of(kind, self.surface),
            },
        };
        if self.kind == Kind::Play {
            let asked = (self.req.game.as_deref(), self.for_device);
            let (kept, record) = (&games.kept, &mut self.record);
            first::queue(ctx, &cfg, &entry, asked, kept, record, self.progress)?;
        }
        self.record.kept = games.kept.iter().map(|g| g.id.to_string()).collect();
        for line in files::write(ctx, &cfg, sid, &games, self.record.started)? {
            self.progress.step(&line);
        }
        files::stage_session_binary(ctx)?;
        let (mut parts, lines) = files::parts(&entry, &games, self.record.started)?;
        for line in lines {
            self.progress.step(&line);
        }
        parts
            .env
            .extend(options_env(&cfg, &entry, self.record.mouse_keyboard));
        parts.others_write = others_write(ctx, sid)?;
        if let Some(work) = self.work {
            parts = work.on(parts);
        }
        let scope = Scope::new(ctx, &cfg, sid)?;
        let (binds, lines) = own::binds(ctx, &scope, &games.kept)?;
        for line in lines {
            self.progress.step(&line);
        }
        parts.binds.extend(binds.into_iter().map(|b| Bind {
            host: b.copy,
            dest: b.host,
            read_only: false,
        }));
        let mut spec = argv::gather_at(ctx, &cfg, sid, Mode::Stream, parts, self.on)?;
        for left in &spec.left_out {
            self.progress.step(&left_out_line(left));
        }
        argv::prepare(&spec)?;
        // Saved with the kept games before the run: a stop meanwhile
        // reconciles their vaults.
        state::save(ctx, sid, &self.record)?;
        self.clear_dead()?;
        // Last before the run: the switch ends by itself without a session.
        let joins = self.kind != Kind::Orders;
        spec.lan = match joins.then(|| lan::plan(ctx, &cfg, sid)).flatten() {
            Some(Ok(lan)) => Some(lan),
            Some(Err(e)) => {
                self.without_lan(&e);
                None
            }
            None => None,
        };
        let container = run(ctx, &spec).map_err(|error| Failed {
            keep_state: error.code == Code::NoAnswer,
            error,
        })?;
        // Before the start returns: nothing is launched in the session yet.
        if let Some(lan) = &spec.lan {
            match lan::join(ctx, sid, lan, &container) {
                Ok(()) => self.record.lan = Some(true),
                Err(e) => self.without_lan(&e),
            }
        }
        // The rewrite is the reap's measure (R-RUN-06): a run that took
        // long is never taken for a dead one.
        self.record.container = Some(container.clone());
        if let Err(e) = state::save(ctx, sid, &self.record) {
            log::warn!("{sid}: the state keeps no container id: {e}");
        }
        Ok(container)
    }

    fn clear_dead(&self) -> Result<()> {
        clear_dead(self.ctx, self.sid, self.podman.as_ref())
    }

    /// The session runs without the LAN, for `why`: said once in the log
    /// and in the start's lines, and kept in the state for the surfaces.
    fn without_lan(&mut self, why: &Error) {
        self.record.lan = Some(false);
        log::warn!("{}: runs without the session LAN: {why}", self.sid);
        self.progress.step(&format!(
            "LAN games do not find this session: {}",
            why.detail
        ));
    }

    /// The games of the session: the shown ones less those left out
    /// (forced past a host lock, the take-overs beside a desktop Steam with
    /// the same account, every rule of `model::left_out`), carried (a
    /// failed carry stops the start), seeded (a game left without its seed
    /// is left out), the Proton build checked, the shortcuts written when
    /// Steam runs, and the save plan of the kept ones.
    fn games(
        &self,
        cfg: &Config,
        entry: &SandboxConfig,
        home: &Path,
        steam: bool,
        same_account: bool,
    ) -> Result<SessionGames> {
        let (ctx, sid, progress) = (self.ctx, self.sid, self.progress);
        let shown = model::shown(cfg, &Roots::resolve(&ctx.paths), sid)?;
        let scan = places::KeptLibraries::for_call();
        let mut away: BTreeSet<u32> = shown.iter().map(Game::appid).collect();
        let (kept, mut left_out) = leave_out(
            ctx,
            cfg,
            entry,
            home,
            shown,
            same_account,
            self.on.link.as_ref(),
            &scan,
        )?;
        let report = carry::run(ctx, sid, &kept.iter().collect::<Vec<_>>())?;
        for line in report.lines() {
            progress.step(&line);
        }
        let mut seeded = Vec::new();
        for game in kept {
            let line = seed::run(ctx, &game, sid)?;
            if !line.is_empty() {
                progress.step(&line);
            }
            if seed::missing(ctx, &game, sid) {
                progress.step(&format!(
                    "{}: left out, {}",
                    game.name,
                    Reason::NotSeeded.detail()
                ));
                left_out.push((game.id.clone(), Reason::NotSeeded));
            } else {
                seeded.push(game);
            }
        }
        let kept = seeded;
        for game in &kept {
            match pin::drift(ctx, entry, home, game) {
                Ok(Some(warning)) => progress.step(&warning),
                Ok(None) => {}
                Err(e) => log::warn!(
                    "{sid}: the Proton build of {} was not checked: {e}",
                    game.id
                ),
            }
        }
        let refs: Vec<&Game> = kept.iter().collect();
        if steam {
            for game in &kept {
                away.remove(&game.appid());
            }
            let synced = shortcuts::sync(ctx, home, &refs, &away)?;
            if !synced.skipped.is_empty() {
                progress.step(&format!("Steam shortcuts not written: {}", synced.skipped));
            }
            for line in &synced.problems {
                progress.step(line);
            }
        }
        let reach = |g: &Game| argv::reach(ctx, cfg, sid, g, &scan);
        let save_plan = plan::for_session(ctx, cfg, sid, &refs, &reach)?;
        for line in &save_plan.pending {
            progress.step(line);
        }
        let autostart = first::launcher(entry, self.req.game.as_deref(), &kept);
        Ok(SessionGames {
            kept,
            left_out,
            save_plan,
            autostart,
            app: files::App::of(Kind::Play, self.surface),
        })
    }
}

/// Removes the dead own container of `sid` that `podman` (the gates'
/// listing) names: a `podman run` killed before its container started
/// leaves one in `created`, which holds the name and fails every later run
/// (exit 125). Under the session lock nothing else of this instance starts
/// it. Only the own row, by id: a name can be another instance's.
pub(super) fn clear_dead(ctx: &Ctx, sid: &Sid, podman: Option<&Running>) -> Result<()> {
    let dead = podman.into_iter().flat_map(|p| &p.dead);
    for row in dead.filter(|r| &r.sid == sid) {
        if calls::remove(ctx, &row.id)? {
            log::info!("{sid}: the dead container {} is removed", row.id);
        }
    }
    Ok(())
}

/// The games a start leaves out, each with its first reason.
type LeftOutGames = Vec<(GameId, Reason)>;

/// `shown` split into the kept games and those left out with their first
/// reason (`model::left_out`), from what the machine says now: the start
/// file, the resolved desktop prefix, a take-over's `pfx/` (`prefix::has_pfx`, the
/// folder as the session spells it through `link`; one that cannot be
/// looked at counts as missing), a desktop process on the game or its
/// prefix (a start forced past `host_lock`), an unfinished prefix move,
/// the save pairs, the own files, a link out of the game folders on the
/// way to a folder it mounts (`games::outward`), and `same_account`. The
/// save pairs read the host libraries through `scan`, shared with the
/// save plan of the same start.
#[allow(clippy::too_many_arguments)]
fn leave_out(
    ctx: &Ctx,
    cfg: &Config,
    entry: &SandboxConfig,
    home: &Path,
    shown: Vec<Game>,
    same_account: bool,
    link: Option<&HomeLink>,
    scan: &places::KeptLibraries,
) -> Result<(Vec<Game>, LeftOutGames)> {
    let roots = Roots::resolve(&ctx.paths);
    let hits = desktop::hits(ctx, &shown.iter().collect::<Vec<_>>());
    let mut facts = LeaveFacts::new(
        fsx::canonicalize_lax(home),
        fsx::canonicalize_lax(&cfg.sandbox_root(&ctx.paths)?),
        fsx::canonicalize_lax(&ctx.paths.games_dir()),
    );
    facts.same_account = same_account;
    let game_folders = outward::folders(ctx, cfg)?;
    for game in &shown {
        let outward_link = outward::link_of(game, &game_folders);
        if let Some(link) = &outward_link {
            log::warn!(
                "{}: {} is reached through {}, a link below a game folder that leads out of them",
                entry.name,
                game.name,
                link.display()
            );
        }
        let host = game.prefix().host_folder();
        let pfx_missing = game.takes_over()
            && host.is_some_and(|h| {
                let session = places::session_path(h.path(), link);
                !matches!(prefix::has_pfx(h.path(), &session), Ok(true))
            })
            || game.kind == model::Kind::Umu
                && host.is_some_and(|h| !h.owned() && !h.path().is_dir());
        // What the session mounts of the game, read only for a session
        // side outside the sandbox HOME.
        let make = || argv::reach(ctx, cfg, &entry.name, game, scan);
        let reach = places::Reach::new(&make);
        let of = GameFacts {
            gone: game.gone(),
            prefix: host
                .filter(|h| !h.owned())
                .map(|h| fsx::canonicalize_lax(h.path())),
            pfx_missing,
            on_desktop: hits.iter().any(|h| h.game == game.id),
            move_unfinished: prefix::left_out(ctx, game),
            saves: plan::problems(&ctx.paths, &roots, &reach, Some(entry), game)
                .into_iter()
                .next(),
            own_files: own::problems(game).into_iter().next(),
            outward_link,
        };
        facts.games.insert(game.id.clone(), of);
    }
    let out = model::left_out(entry, &shown, &facts);
    let mut kept = Vec::new();
    let mut left = Vec::new();
    for game in shown {
        match out.iter().find(|(id, _)| *id == game.id) {
            Some((id, why)) => {
                if let Some(first) = why.first() {
                    log::info!("{}: {} left out, {}", entry.name, game.name, first.detail());
                    left.push((id.clone(), first.clone()));
                }
            }
            None => kept.push(game),
        }
    }
    Ok((kept, left))
}

/// The HOME and the written folders, prefix folders included, every
/// other session's state names, for the link check. A state that
/// does not read adds nothing: the gates refused this start beside a
/// session whose start is not known.
/// A states folder that cannot be listed is an error: read as empty, the
/// link check would miss every other session's folders, silently.
fn others_write(ctx: &Ctx, sid: &Sid) -> Result<Vec<PathBuf>> {
    let sids = state::sids(ctx)?;
    let mut out = Vec::new();
    for other in sids.iter().filter(|s| *s != sid) {
        match state::load(ctx, other) {
            Ok(Some(record)) => {
                out.push(record.home);
                out.extend(record.writes.unwrap_or_default());
                out.extend(record.prefixes);
            }
            Ok(None) => {}
            Err(e) => log::warn!("{other}: {e}"),
        }
    }
    Ok(out)
}

/// The variables of the image's options (R-SES-04): `PS_DYNAMIC_RES` and
/// `PS_MOUSE_KEYBOARD` always; `PS_PERF_METRICS` with the setting on. The
/// preview interval goes into the app command instead. `mouse_keyboard` is
/// the reservation's: the state shows the value the streamer got, also when
/// the setting changed since. The streamer drops the clients' mouse and
/// keyboard on `disabled` only: any other value passes them.
fn options_env(
    cfg: &Config,
    entry: &SandboxConfig,
    mouse_keyboard: bool,
) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let word = |on: bool| if on { "enabled" } else { "disabled" };
    env.insert(
        "PS_DYNAMIC_RES".to_owned(),
        word(entry.dynamic_resolution).to_owned(),
    );
    env.insert(
        "PS_MOUSE_KEYBOARD".to_owned(),
        word(mouse_keyboard).to_owned(),
    );
    if cfg.host.perf_metrics {
        env.insert("PS_PERF_METRICS".to_owned(), "enabled".to_owned());
    }
    env
}

/// The start's line for a folder `gather` left out: English, as every job
/// line.
fn left_out_line(left: &LeftOut) -> String {
    let path = left.path.display().to_string();
    match &left.cause {
        Cause::Unspellable => format!("{path} is not mounted: podman cannot spell its path"),
        Cause::LinkInside(outer) => format!(
            "{path} is not mounted: a link inside {} leads through it",
            outer.display()
        ),
        other => format!("{path} is not mounted: {}", other.detail()),
    }
}

/// `podman run` of `spec` plain, and in a scope of its own when this
/// process runs as a unit (R-RUN-18); the caller falls back to the plain
/// one when `systemd-run` is missing. The scope lies in the forwarders'
/// slice ([`cgroup`]) only when the container has a cgroup parent of its
/// own: without one it runs in conmon's cgroup, and the game would take the
/// forwarders' weight.
pub(super) fn commands(ctx: &Ctx, spec: &RunSpec) -> (Cmd, Option<Cmd>) {
    detached(ctx, slice(spec), &argv::args(spec))
}

fn slice(spec: &RunSpec) -> Option<String> {
    spec.cgroup_parent
        .then(|| format!("--slice={}", cgroup::FORWARDER_SLICE))
}

/// `podman` with `args` plain, and in a scope of its own (in `slice`) when
/// this process runs as a unit.
fn detached(ctx: &Ctx, slice: Option<String>, args: &[String]) -> (Cmd, Option<Cmd>) {
    let plain = Cmd::new("podman").args(args);
    let scoped = ctx.paths.under_unit.then(|| {
        Cmd::new("systemd-run")
            .args(["--user", "--scope", "--quiet", "--collect"])
            .args(slice)
            .args(["--", "podman"])
            .args(args)
    });
    (plain, scoped)
}

/// `podman` with `args`, which start a container that outlives this
/// process, within `limit`: in a scope under a unit, plain when
/// `systemd-run` is missing. The outcome, and the program it is of.
pub(super) fn run_detached(
    ctx: &Ctx,
    slice: Option<String>,
    args: &[String],
    limit: Duration,
) -> (&'static str, Outcome) {
    const PLAIN: &str = "podman run";
    let (plain, scoped) = detached(ctx, slice, args);
    if let Some(scoped) = scoped {
        match ctx.run.run(&scoped.timeout(limit)) {
            Outcome::NotFound => {}
            other => return ("podman run in a systemd-run scope", other),
        }
    }
    (PLAIN, ctx.run.run(&plain.timeout(limit)))
}

/// `podman run` of `spec`, in a scope of its own when this process runs as
/// a unit (R-RUN-18: a unit's stop kills every process of its cgroup, the
/// container's conmon among them, and the session ends with it). Without
/// `systemd-run` it runs plain. The container id podman printed. Exit not 0:
/// `Code::SessionDied` with the message of the program that ran (in a
/// scope the exit may be `systemd-run`'s own: no user manager, the bus
/// down); no answer within [`RUN_TIMEOUT`]: `Code::NoAnswer` (the
/// container may run).
pub(super) fn run(ctx: &Ctx, spec: &RunSpec) -> Result<String> {
    cgroup::weigh(ctx, spec.cgroup_parent);
    let (ran, outcome) = run_detached(ctx, slice(spec), &argv::args(spec), RUN_TIMEOUT);
    let id = |out: &str| {
        out.lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .map(str::to_owned)
    };
    match outcome {
        Outcome::Ran { status: 0, out, .. } => id(&out)
            .ok_or_else(|| Error::new(Code::SessionDied, "podman run printed no container id")),
        Outcome::Ran {
            status, out, err, ..
        } => {
            let said = id(&err).or_else(|| id(&out)).unwrap_or_default();
            Err(Error::new(
                Code::SessionDied,
                format!("{ran} failed with exit {status}: {said}"),
            ))
        }
        Outcome::NoAnswer => Err(Error::new(
            Code::NoAnswer,
            format!(
                "podman run gave no answer within {} s; the session may run",
                RUN_TIMEOUT.as_secs()
            ),
        )),
        Outcome::NotFound => Err(Error::new(Code::NotFound, "podman is not installed")),
    }
}

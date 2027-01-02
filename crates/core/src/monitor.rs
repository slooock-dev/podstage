//! What the running sessions and the host do (F-MON-01 to F-MON-06): per
//! session its game, frame times, preview age and first frame, the launch
//! Steam holds, what the desktop holds beside it, and the load of the
//! whole machine.
//!
//! A snapshot without a session state runs no program. A session counts as
//! running while its container lives or podman does not answer about it;
//! only such a session is probed. Nothing here reaps or writes.
//!
//! What a session writes (`playing.json`, `thumb.png`, the share dir) is
//! read below its root with no link followed: a link planted there would
//! hand the host's files to every device that asks, silently.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use podstage_proto::Sid;
use podstage_proto::api::limits::PREVIEW_BYTES_MAX;
use podstage_proto::api::{
    ActiveGame, GameNotice, HostLoad, LaunchHold, Perf, PreviewState, Quality,
};
use podstage_proto::session_files::limits::{PERF_FILE_BYTES, PLAYING_FILE_BYTES};
use podstage_proto::session_files::paths::{APP_SHARE, PERF, PLAYING};
use podstage_proto::session_files::{PerfFile, PlayingFile};

use crate::config::{self, Config, SandboxConfig, Surface};
use crate::fsx::{self, Opened, beneath};
use crate::games::model::{self, Roots};
use crate::podman::calls::{self, Inspect, PsRow};
use crate::prefix::desktop;
use crate::quality;
use crate::run::Ctx;
use crate::session::files::LAUNCHER_APP;
use crate::session::state::{self, Record};
use crate::session::{Kind, gates};
use crate::steam::Fact;
use crate::steam::libraries;
use crate::steam::login;
use crate::sys::ProcRead;

pub(crate) use hold::ended as game_ended;

mod hold;
mod host;
mod notices;

/// The frame of the session's preview, below its HOME: the streamer writes
/// it.
pub const THUMB: &str = ".cache/podstage/thumb.png";

/// A frame at least this old, and three capture intervals old, is stale.
const THUMB_STALE_S: u64 = 45;

/// The streamer repeats a picture that stands still once a second; a
/// second of its figures can hold two of them.
const STILL_FPS: f64 = 2.0;

/// A `perf.json` older than this says nothing.
const PERF_MAX_AGE: Duration = Duration::from_secs(6);

/// The command line of Steam's reaper of a game.
const LAUNCH: &str = "SteamLaunch AppId=";

/// The bit every shortcut's appid has and none of Steam's own.
const SHORTCUT: u32 = 0x8000_0000;

/// The most parents walked from a process to its container's init.
const DEPTH: usize = 64;

/// The most runners remembered.
const RUNNERS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// One per session state, sorted by id.
    pub sessions: Vec<SessionSnapshot>,
    /// The whole machine; sampled only while a session runs.
    pub load: Option<HostLoad>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionSnapshot {
    pub sandbox: Sid,
    /// `Running`, `NoAnswer` (counted as running) or `Absent`. Everything
    /// below `started` is empty for an `Absent` one.
    pub running: Inspect,
    /// None for a state that does not read.
    pub kind: Option<Kind>,
    pub surface: Option<Surface>,
    pub started: Option<u64>,
    pub game: Option<ActiveGame>,
    pub perf: Option<Perf>,
    pub preview: PreviewState,
    /// How long ago this session's frame was written.
    pub preview_age: Option<Duration>,
    /// The desktop Steam runs on the account of the session's Steam.
    pub desktop_steam: bool,
    /// The games a desktop process holds, by name.
    pub desktop_games: Vec<String>,
    /// A login session whose sign-in landed.
    pub logged_in: bool,
    /// The streamer's figures of the last second.
    pub quality: Option<Quality>,
    /// The game a lock refused in the last 60 s.
    pub refused: Vec<GameNotice>,
    /// The games that run without save sync.
    pub saves_elsewhere: Vec<GameNotice>,
    /// The preview caught a frame since the start; None with the preview
    /// off.
    pub first_frame: Option<bool>,
    /// The queued game Steam holds at a confirmation; None while any game
    /// runs.
    pub launch: Option<LaunchHold>,
    /// See `Record::lan`.
    pub lan: Option<bool>,
}

/// [`Monitor::snapshot`] on this host, remembering nothing.
pub fn snapshot(ctx: &Ctx, cfg: &Config) -> Snapshot {
    Monitor::new().snapshot(ctx, cfg)
}

/// What a sampler keeps between snapshots.
pub struct Monitor {
    /// The root that holds `proc` and `sys`.
    root: PathBuf,
    /// (pid in the container, start time) to the runner's host pid, None
    /// for a runner found gone: a pid with its start time names one
    /// process, which never comes back. Without it a `playing.json` a
    /// killed runner left costs a process scan per snapshot.
    runners: BTreeMap<(u32, u64), Option<u32>>,
}

impl Default for Monitor {
    fn default() -> Monitor {
        Monitor::new()
    }
}

impl Monitor {
    pub fn new() -> Monitor {
        Monitor::at(Path::new("/"))
    }

    /// A monitor that reads `proc` and `sys` below `root`.
    pub fn at(root: &Path) -> Monitor {
        Monitor {
            root: root.to_path_buf(),
            runners: BTreeMap::new(),
        }
    }

    /// The sessions of this instance and the host's load. It blocks for
    /// the CPU sample while a session runs. podman is listed only while a
    /// state exists.
    pub fn snapshot(&mut self, ctx: &Ctx, cfg: &Config) -> Snapshot {
        self.snapshot_from(ctx, cfg, || calls::ps_sessions(ctx).ok())
    }

    /// [`Monitor::snapshot`] over the rows of a listing the caller made
    /// in this poll (None: podman did not answer it), with the init pids
    /// it names: one poll lists podman once and asks no init per session.
    pub fn snapshot_with(&mut self, ctx: &Ctx, cfg: &Config, rows: Option<&[PsRow]>) -> Snapshot {
        self.snapshot_from(ctx, cfg, || rows.map(<[PsRow]>::to_vec))
    }

    fn snapshot_from(
        &mut self,
        ctx: &Ctx,
        cfg: &Config,
        rows: impl FnOnce() -> Option<Vec<PsRow>>,
    ) -> Snapshot {
        let records = records(ctx);
        let mut out = Snapshot {
            sessions: Vec::new(),
            load: None,
        };
        if records.is_empty() {
            return out;
        }
        let rows = rows();
        for (sid, record) in records {
            let live = rows
                .as_ref()
                .map(|rows| rows.iter().find(|r| r.sid == sid && r.live()));
            let running = match live {
                Some(Some(_)) => Inspect::Running,
                Some(None) => Inspect::Absent,
                None => Inspect::NoAnswer,
            };
            let init = live.flatten().and_then(|r| r.pid);
            let mut session = SessionSnapshot {
                sandbox: sid,
                running,
                kind: record.as_ref().map(|r| r.kind),
                surface: record.as_ref().map(|r| r.surface),
                started: record.as_ref().map(|r| r.started),
                game: None,
                perf: None,
                preview: PreviewState::Off,
                preview_age: None,
                desktop_steam: false,
                desktop_games: Vec::new(),
                logged_in: false,
                quality: None,
                refused: Vec::new(),
                saves_elsewhere: Vec::new(),
                first_frame: None,
                launch: None,
                lan: record.as_ref().and_then(|r| r.lan),
            };
            if let Some(record) = record
                && running != Inspect::Absent
            {
                self.probe(ctx, cfg, &record, init, &mut session);
            }
            out.sessions.push(session);
        }
        if out.sessions.iter().any(|s| s.running != Inspect::Absent) {
            out.load = Some(host::load(ctx, &self.root));
        }
        out
    }

    /// Fills what only a running session has; `init` is its container's
    /// init pid as podman listed it.
    fn probe(
        &mut self,
        ctx: &Ctx,
        cfg: &Config,
        record: &Record,
        init: Option<u32>,
        out: &mut SessionSnapshot,
    ) {
        let sid = out.sandbox.clone();
        out.game = match record.surface {
            Surface::Podstage => self.playing(ctx, record),
            Surface::Bigpicture => launched(ctx, cfg, &sid, record, init).unwrap_or_default(),
        };
        out.quality = quality::read(&ctx.paths.share_dir(&sid), record.started, ctx.unix_secs());
        out.perf = if record.surface == Surface::Podstage {
            let quality = out.quality.as_ref().filter(|_| cfg.host.perf_metrics);
            quality.and_then(stream_rate)
        } else {
            perf(ctx, &sid, record.started)
        };
        (out.refused, out.saves_elsewhere) = notices::read(ctx, cfg, &sid, record);
        let Some(sandbox) = cfg.sandboxes.iter().find(|s| s.name == sid) else {
            return;
        };
        let frame = frame(ctx, cfg, sandbox, record);
        (out.preview, out.preview_age) = (frame.state, frame.age);
        out.first_frame = (frame.state != PreviewState::Off).then_some(frame.file.is_some());
        // A game that runs is past any hold: a hold the helper did not
        // clear (it ended with its session) would show beside it.
        if out.game.is_none() {
            out.launch = hold::read(ctx, cfg, &sid, record);
        }
        if record.surface != Surface::Podstage {
            out.desktop_steam = desktop_steam(ctx, cfg, &record.home);
        }
        out.desktop_games = desktop_games(ctx, cfg, &sid);
        out.logged_in = record.kind == Kind::Login && login::logged_in(&record.home) == Fact::Yes;
    }

    /// The game the runner of this session runs (`playing.json`): the
    /// record carries the session's stamp and its runner lives.
    fn playing(&mut self, ctx: &Ctx, record: &Record) -> Option<ActiveGame> {
        let bytes = beneath::read(&record.home, Path::new(PLAYING), PLAYING_FILE_BYTES).ok()??;
        let file: PlayingFile = serde_json::from_slice(&bytes).ok()?;
        if file.started != record.started || !self.alive(ctx, file.pid, file.pid_start?) {
            return None;
        }
        let name = if file.name.is_empty() {
            file.id.to_string()
        } else {
            file.name
        };
        Some(ActiveGame {
            name,
            appid: None,
            game: Some(file.id),
        })
    }

    /// Whether the process with start time `start` whose pid in its own
    /// namespace is `pid` lives. The host's pid of the same number is
    /// another process.
    fn alive(&mut self, ctx: &Ctx, pid: u32, start: u64) -> bool {
        let started = |host: u32| ctx.procs.start_time(host) == ProcRead::Found(start);
        match self.runners.get(&(pid, start)) {
            Some(None) => return false,
            Some(Some(host)) if started(*host) => return true,
            _ => {}
        }
        let Ok(pids) = ctx.procs.pids() else {
            return false;
        };
        let mut blind = false;
        let found = pids.into_iter().find(|host| {
            match ctx.procs.start_time(*host) {
                ProcRead::Found(at) if at == start => {}
                ProcRead::Unknown => {
                    blind = true;
                    return false;
                }
                _ => return false,
            }
            match ctx.procs.inner_pid(*host) {
                ProcRead::Found(inner) => inner == pid,
                ProcRead::Unknown => {
                    blind = true;
                    false
                }
                ProcRead::Gone => false,
            }
        });
        // A process that could not be read may be the runner: not "gone".
        if found.is_some() || !blind {
            if self.runners.len() >= RUNNERS {
                self.runners.clear();
            }
            self.runners.insert((pid, start), found);
        }
        found.is_some()
    }
}

/// Every session state; None for one that does not read. A folder of them
/// that cannot be listed has none, with a warning.
fn records(ctx: &Ctx) -> Vec<(Sid, Option<Record>)> {
    let sids = state::sids(ctx).unwrap_or_else(|e| {
        log::warn!("the session states cannot be listed: {e}");
        Vec::new()
    });
    sids.into_iter()
        .filter_map(|sid| match state::load_session(ctx, &sid) {
            Ok(Some(record)) => Some((sid, Some(record))),
            Ok(None) => None,
            Err(e) => {
                log::warn!("{sid}: {e}");
                Some((sid, None))
            }
        })
        .collect()
}

/// The game the Steam of the running session `record` of `sid` runs, or
/// why that is not known ([`launched`]).
pub(crate) fn steam_game(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    record: &Record,
) -> Result<Option<ActiveGame>, &'static str> {
    launched(ctx, cfg, sid, record, None)
}

/// The Steam game a Big Picture session runs: the first reaper below its
/// container's init (`init` as listed, else asked) that names an app id
/// other than 0; an own game by its shortcut's. The desktop Steam and other
/// sessions run reapers too. Without an answer of /proc or podman it is not
/// known: the error says whose.
fn launched(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    record: &Record,
    init: Option<u32>,
) -> Result<Option<ActiveGame>, &'static str> {
    let reapers: Vec<(u32, u32)> = ctx
        .procs
        .pids()
        .map_err(|_| "the processes are not listed")?
        .into_iter()
        .filter_map(|pid| Some((pid, app_of(ctx, pid)?)))
        .collect();
    if reapers.is_empty() {
        return Ok(None);
    }
    let init = match init {
        Some(pid) => pid,
        None => {
            let container = record.container_or_name(&ctx.paths, sid);
            calls::init_pid(ctx, &container).ok_or("podman names no process of the session")?
        }
    };
    let Some((_, appid)) = reapers.into_iter().find(|(pid, _)| below(ctx, *pid, init)) else {
        return Ok(None);
    };
    if appid & SHORTCUT != 0 {
        let own = hold::shown(ctx, cfg, sid, |g| g.appid() == appid);
        return Ok(Some(ActiveGame {
            name: own.as_ref().map_or(appid.to_string(), |g| g.name.clone()),
            appid: Some(appid),
            game: own.map(|g| g.id),
        }));
    }
    let name = libraries::host(ctx).ok().and_then(|libs| {
        libs.folders
            .into_iter()
            .flat_map(|l| l.apps)
            .find(|a| a.appid == appid)
            .map(|a| a.name)
    });
    Ok(Some(ActiveGame {
        name: name.unwrap_or_else(|| appid.to_string()),
        appid: Some(appid),
        game: None,
    }))
}

/// The app id a Steam reaper of the own user names. The launcher has a
/// reaper's arguments and is no game.
fn app_of(ctx: &Ctx, pid: u32) -> Option<u32> {
    if ctx.procs.uid(pid) != ProcRead::Found(ctx.procs.own_uid()) {
        return None;
    }
    let ProcRead::Found(argv) = ctx.procs.cmdline(pid) else {
        return None;
    };
    let line = String::from_utf8_lossy(&argv.join(&b' ')).into_owned();
    let (_, rest) = line.split_once(LAUNCH)?;
    let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    digits
        .parse()
        .ok()
        .filter(|id| ![0, LAUNCHER_APP].contains(id))
}

fn below(ctx: &Ctx, mut pid: u32, init: u32) -> bool {
    for _ in 0..DEPTH {
        match ctx.procs.ppid(pid) {
            ProcRead::Found(parent) if parent == init => return true,
            ProcRead::Found(parent) if parent > 1 => pid = parent,
            _ => return false,
        }
    }
    false
}

/// The frame time probe's last window: a file of this run, at most
/// [`PERF_MAX_AGE`] old.
fn perf(ctx: &Ctx, sid: &Sid, started: u64) -> Option<Perf> {
    let app = Path::new(sid.as_str()).join(APP_SHARE);
    let share = beneath::find_dir(&ctx.paths.shares_dir(), &app).ok()??;
    let name = OsStr::new(PERF);
    let written = share.lstat(name).ok()??.mtime;
    if age(ctx, written) > PERF_MAX_AGE {
        return None;
    }
    let bytes = share.read_regular(name, PERF_FILE_BYTES).ok()??;
    let file: PerfFile = serde_json::from_slice(&bytes).ok()?;
    if file.ts < started {
        return None;
    }
    Some(Perf {
        fps: file.fps.filter(|f| *f > 0.0),
        samples: u32::try_from(file.samples).unwrap_or(u32::MAX),
    })
}

/// The stream's rate as the frame rate of a session on the launcher, whose
/// games nothing measures. The streamer sends a picture only when
/// something changed, so below the stream's rate this is the game's own. A
/// moving pointer or another window that draws adds to it. None for the
/// pictures of a screen that stands still ([`STILL_FPS`]).
fn stream_rate(quality: &Quality) -> Option<Perf> {
    (quality.fps > STILL_FPS).then_some(Perf {
        fps: Some(quality.fps),
        samples: quality.fps as u32,
    })
}

/// How long ago `written` was; zero for a time ahead of the clock.
fn age(ctx: &Ctx, written: SystemTime) -> Duration {
    ctx.clock.now().duration_since(written).unwrap_or_default()
}

/// The frame of the session's preview, opened with no link followed;
/// None for a missing file, a link or anything but a regular file.
fn thumb(home: &Path) -> Option<(File, Metadata)> {
    let path = Path::new(THUMB);
    let folder = beneath::find_dir(home, path.parent()?).ok()??;
    match folder.open_regular(path.file_name()?) {
        Ok(Opened::Regular(file, meta)) => Some((file, meta)),
        _ => None,
    }
}

/// What a session of a sandbox shows as its picture.
struct Frame {
    state: PreviewState,
    age: Option<Duration>,
    /// The file, when this start wrote it and it fits the route.
    file: Option<File>,
}

/// The frame of the session `record` of `sandbox`: a regular file within
/// the route's size, written since this start and, unless the last one is
/// kept, not stale. A static picture or a session without a client writes
/// none, so a kept frame counts until the next start.
fn frame(ctx: &Ctx, cfg: &Config, sandbox: &SandboxConfig, record: &Record) -> Frame {
    let none = |state| Frame {
        state,
        age: None,
        file: None,
    };
    if sandbox.preview_interval_s == 0 {
        return none(PreviewState::Off);
    }
    let written = thumb(&record.home).and_then(|(file, meta)| {
        let written = meta.modified().ok()?;
        let secs = written.duration_since(UNIX_EPOCH).ok()?.as_secs();
        (meta.len() <= PREVIEW_BYTES_MAX && secs >= record.started).then_some((file, written))
    });
    let Some((file, written)) = written else {
        return none(PreviewState::Waiting);
    };
    let age = age(ctx, written);
    let limit = THUMB_STALE_S.max(u64::from(sandbox.preview_interval_s) * 3);
    let stale = !cfg.host.preview_keep_last && age >= Duration::from_secs(limit);
    Frame {
        state: if stale {
            PreviewState::Waiting
        } else {
            PreviewState::Ready
        },
        age: Some(age),
        file: Some(file),
    }
}

/// The newest picture of the session of `sid`; None without a session, with
/// the preview off and without a fresh frame. It asks podman nothing: a
/// page asks every few seconds.
pub fn preview(ctx: &Ctx, sid: &Sid) -> Option<Vec<u8>> {
    let cfg = config::load(ctx)
        .map_err(|e| log::warn!("no preview: {e}"))
        .ok()?;
    let sandbox = cfg.sandboxes.iter().find(|s| &s.name == sid)?;
    let record = state::load(ctx, sid)
        .map_err(|e| log::warn!("{sid}: {e}"))
        .ok()??;
    let frame = frame(ctx, &cfg, sandbox, &record);
    let file = frame.file.filter(|_| frame.state == PreviewState::Ready)?;
    fsx::read_capped(file, PREVIEW_BYTES_MAX).ok().flatten()
}

/// Whether the desktop Steam runs on an account the Steam of `home` logs
/// into. Not knowing either side is no.
fn desktop_steam(ctx: &Ctx, cfg: &Config, home: &Path) -> bool {
    let homes: Vec<PathBuf> = cfg
        .sandboxes
        .iter()
        .filter_map(|s| cfg.home_dir(&ctx.paths, s).ok())
        .collect();
    let mine = login::accounts(home).ok().map(|a| login::candidates(&a));
    gates::desktop_on_account(ctx, &homes, mine.as_deref())
}

/// The games `sid` shows that a desktop process holds, by name.
fn desktop_games(ctx: &Ctx, cfg: &Config, sid: &Sid) -> Vec<String> {
    let shown = match model::shown(cfg, &Roots::resolve(&ctx.paths), sid) {
        Ok(shown) => shown,
        Err(e) => {
            log::warn!("cannot read the games of {sid}: {}", e.detail);
            return Vec::new();
        }
    };
    let hits = desktop::hits(ctx, &shown.iter().collect::<Vec<_>>());
    shown
        .iter()
        .filter(|g| hits.iter().any(|h| h.game == g.id))
        .map(|g| g.name.clone())
        .collect()
}

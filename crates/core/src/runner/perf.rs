//! `podstage perf-probe` (F-MON-04): the frame rate of what the stream
//! shows, from gamescope, into `perf.json` of the share dir's app folder. Runs as
//! gamescope's child, which gives it `GAMESCOPE_WAYLAND_DISPLAY`, and ends
//! with gamescope's connection.
//!
//! gamescope hands out each app's presented frame time over its private
//! `gamescope_control` protocol (v6, `request_app_performance_stats`,
//! event `app_performance_stats`): the number Steam's overlay shows,
//! compositor-side and so the same on every GPU vendor. Three details,
//! each silent when missed:
//!
//! - gamescope sends the events only while its convar
//!   `mangoapp_use_output_timing` is 0; the probe sets it first.
//! - A request is one-shot (the app's next present, then dropped), so the
//!   probe arms it again after each event; an armed slot without an
//!   answer means the app draws nothing.
//! - Stats are keyed by gamescope's app id. With Steam that is the Steam
//!   app id: the game's from the `SteamLaunch AppId=` of its reaper, read
//!   once a second, and Steam's own 769 armed beside it, so the menu
//!   reports while a game boots. The file names the game while it drew in
//!   the last 1.5 s, else Steam. Without Steam (no `-e`) an X window's app
//!   id is its window id: the probe reads `GAMESCOPE_FOCUSED_WINDOW` from
//!   the X root window once a second and measures that window. A Wayland
//!   window has no app id there and is never measured, silently: the file
//!   then has `samples` 0.
//!
//! The file (session-files contract, `perf.json`): one line, schema 1,
//! `samples` the frames of the last second, `fps` their mean rate with
//! one decimal and absent for 0 samples; written once a second through
//! `perf.json.tmp` and a rename, so a reader never sees half a file and
//! "nothing draws" (samples 0) differs from "no probe" (an old file).

mod wire;

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant, UNIX_EPOCH};

use podstage_proto::session_files::paths::PERF;

use crate::fsx::Folder;
use crate::monitor;
use crate::run::{Cmd, Ctx, Outcome};

use super::FAILED;
use wire::{Arg, Conn, DISPLAY, Event};

/// Where the probe looks and writes; `main` reads it from the environment.
#[derive(Debug, Clone)]
pub struct Probe {
    /// `GAMESCOPE_WAYLAND_DISPLAY`: gamescope's socket, a name in
    /// `runtime_dir` or a path. None: the newest `gamescope-*` socket of
    /// `runtime_dir`.
    pub display: Option<PathBuf>,
    /// `XDG_RUNTIME_DIR`.
    pub runtime_dir: Option<PathBuf>,
    /// The share dir's app folder as the session sees it.
    pub share: PathBuf,
    /// Measure the focused window instead of Steam's app ids: gamescope
    /// runs without Steam.
    pub focused: bool,
}

/// Steam's own windows: Big Picture and its menu.
const STEAM_APPID: u32 = 769;
/// Frame times kept per slot: two seconds at 240 fps.
const RING: usize = 512;
/// The window `samples` and `fps` cover.
const FPS_WINDOW: Duration = Duration::from_secs(1);
/// The game is reported while its last frame is this new.
const GAME_FRESH: Duration = Duration::from_millis(1500);
/// How often the file is written and the game's app id read.
const TICK: Duration = Duration::from_secs(1);
/// The longest wait for events in one round.
const POLL: Duration = Duration::from_millis(250);
/// How long the probe waits for gamescope to answer at all.
const CONNECT_WAIT: Duration = Duration::from_secs(60);
/// A frame time outside 1 us to 2 s (the first frame after a pause, a
/// clock jump) is dropped: it would wreck the mean.
const FRAME_MIN_NS: u64 = 1_000;
const FRAME_MAX_NS: u64 = 2_000_000_000;
/// What one `gamescopectl` call may take.
const CTL_TIMEOUT: Duration = Duration::from_secs(5);

const INTERFACE: &str = "gamescope_control";
const INTERFACE_VERSION: u32 = 6;
// Requests and events of the objects the probe uses.
const DISPLAY_SYNC: u16 = 0;
const DISPLAY_GET_REGISTRY: u16 = 1;
const DISPLAY_ERROR: u16 = 0;
const REGISTRY_BIND: u16 = 0;
const REGISTRY_GLOBAL: u16 = 0;
const CALLBACK_DONE: u16 = 0;
const CONTROL_REQUEST_STATS: u16 = 6;
const CONTROL_STATS: u16 = 3;

/// One app id's frame times.
struct Slot {
    app_id: u32,
    /// A request is armed and unanswered.
    pending: bool,
    last: Option<Instant>,
    /// (arrival, frame time in ns), newest last.
    frames: VecDeque<(Instant, u64)>,
}

impl Slot {
    fn new(app_id: u32) -> Slot {
        Slot {
            app_id,
            pending: false,
            last: None,
            frames: VecDeque::with_capacity(RING),
        }
    }

    fn push(&mut self, at: Instant, frame_ns: u64) {
        if self.frames.len() == RING {
            self.frames.pop_front();
        }
        self.frames.push_back((at, frame_ns));
        self.last = Some(at);
    }

    /// The frames of the last [`FPS_WINDOW`] and their mean rate.
    fn window(&self, now: Instant) -> (u64, Option<f64>) {
        let recent: Vec<u64> = self
            .frames
            .iter()
            .rev()
            .take_while(|(at, _)| now.saturating_duration_since(*at) <= FPS_WINDOW)
            .map(|(_, ns)| *ns)
            .collect();
        let n = recent.len() as u64;
        if n == 0 {
            return (0, None);
        }
        let mean = recent.iter().sum::<u64>() as f64 / n as f64;
        (n, (mean > 0.0).then_some(1e9 / mean))
    }
}

/// `podstage perf-probe`: sets the convar, connects, and writes the file
/// once a second until gamescope closes the connection (exit 0). No gamescope
/// within [`CONNECT_WAIT`], one without the control protocol, a protocol
/// error or a share dir that cannot be written: a line and [`FAILED`].
pub fn run(ctx: &Ctx, probe: &Probe) -> i32 {
    let share = match Folder::open_beneath(&probe.share, &[], false) {
        Ok(f) => f,
        Err(e) => {
            say(&format!("cannot open {}: {e}", probe.share.display()));
            return FAILED;
        }
    };
    let deadline = ctx.clock.monotonic() + CONNECT_WAIT;
    let mut conn = loop {
        if let Some(conn) = attempt(ctx, probe) {
            break conn;
        }
        if ctx.clock.monotonic() >= deadline {
            say("no gamescope answered; no frame rate in this stream");
            return FAILED;
        }
        ctx.clock.sleep(TICK);
    };
    let control = match bind(&mut conn) {
        Ok(Some(id)) => id,
        Ok(None) => {
            say("gamescope offers no gamescope_control; no frame rate in this stream");
            return FAILED;
        }
        Err(e) => {
            say(&format!("gamescope: {e}"));
            return FAILED;
        }
    };
    match pump(ctx, &mut conn, control, &share, probe) {
        Ok(()) => 0,
        Err(e) if ended(&e) => 0,
        Err(e) => {
            say(&format!("gamescope: {e}"));
            FAILED
        }
    }
}

/// gamescope closed the connection: it ended with the stream.
fn ended(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    )
}

/// One try: the convar set and the socket connected.
fn attempt(ctx: &Ctx, probe: &Probe) -> Option<Conn> {
    let set = Cmd::new("gamescopectl")
        .args(["mangoapp_use_output_timing", "0"])
        .timeout(CTL_TIMEOUT);
    if !matches!(ctx.run.run(&set), Outcome::Ran { status: 0, .. }) {
        return None;
    }
    Conn::connect(&socket(probe)?).ok()
}

/// gamescope's socket: the named one, else the newest `gamescope-*`
/// socket of the runtime folder (not its `.lock`, not its `-ei`).
fn socket(probe: &Probe) -> Option<PathBuf> {
    let dir = probe.runtime_dir.as_deref();
    if let Some(name) = &probe.display {
        return match dir {
            Some(dir) if name.is_relative() => Some(dir.join(name)),
            _ => Some(name.clone()),
        };
    }
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(dir?).ok()?.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("gamescope-") || name.ends_with(".lock") || name.ends_with("-ei") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        if newest.as_ref().is_none_or(|(t, _)| mtime > *t) {
            newest = Some((mtime, entry.path()));
        }
    }
    newest.map(|(_, p)| p)
}

/// The registry's round: binds `gamescope_control` at version 6 at most;
/// its id, None when gamescope offers none.
fn bind(conn: &mut Conn) -> io::Result<Option<u32>> {
    let registry = conn.new_id();
    conn.send(DISPLAY, DISPLAY_GET_REGISTRY, &[Arg::Uint(registry)])?;
    let done = conn.new_id();
    conn.send(DISPLAY, DISPLAY_SYNC, &[Arg::Uint(done)])?;
    let mut control = None;
    let mut waited = Duration::ZERO;
    while waited < CONNECT_WAIT {
        for event in conn.read(POLL)? {
            check_error(&event)?;
            if event.object == registry && event.opcode == REGISTRY_GLOBAL {
                let Some(name) = event.uint(0) else { continue };
                let Some((interface, at)) = event.string(4) else {
                    continue;
                };
                if interface != INTERFACE || control.is_some() {
                    continue;
                }
                let version = event.uint(at).unwrap_or(0);
                if version < INTERFACE_VERSION {
                    say(&format!(
                        "gamescope_control v{version} has no frame time query (needs v6)"
                    ));
                }
                let id = conn.new_id();
                conn.send(
                    registry,
                    REGISTRY_BIND,
                    &[
                        Arg::Uint(name),
                        Arg::Str(INTERFACE),
                        Arg::Uint(version.min(INTERFACE_VERSION)),
                        Arg::Uint(id),
                    ],
                )?;
                control = Some(id);
            } else if event.object == done && event.opcode == CALLBACK_DONE {
                return Ok(control);
            }
        }
        waited += POLL;
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "no answer to the registry round",
    ))
}

/// The probe's loop until the connection ends. `game` is the focused window
/// for a session without Steam, and Steam's slot is then unused.
fn pump(ctx: &Ctx, conn: &mut Conn, control: u32, share: &Folder, probe: &Probe) -> io::Result<()> {
    let mut game = Slot::new(0);
    let mut steam = Slot::new(if probe.focused { 0 } else { STEAM_APPID });
    let mut next_tick = ctx.clock.monotonic();
    loop {
        let now = ctx.clock.monotonic();
        let tick = now >= next_tick;
        if tick {
            next_tick = now + TICK;
            let app_id = if probe.focused {
                focused_window(ctx)
            } else {
                game_app_id(ctx)
            };
            if app_id != game.app_id {
                game = Slot::new(app_id);
            }
        }
        for slot in [&mut game, &mut steam] {
            if slot.app_id != 0 && !slot.pending {
                conn.send(control, CONTROL_REQUEST_STATS, &[Arg::Uint(slot.app_id)])?;
                slot.pending = true;
            }
        }
        if tick {
            let fresh = game
                .last
                .is_some_and(|at| now.saturating_duration_since(at) <= GAME_FRESH);
            let report = if probe.focused || (game.app_id != 0 && fresh) {
                &game
            } else {
                &steam
            };
            if let Err(e) = write(ctx, share, report, now) {
                say(&format!(
                    "cannot write {}: {e}",
                    probe.share.join(PERF).display()
                ));
            }
        }
        let wait = next_tick.saturating_duration_since(ctx.clock.monotonic());
        for event in conn.read(wait.min(POLL))? {
            check_error(&event)?;
            if event.object != control || event.opcode != CONTROL_STATS {
                continue;
            }
            let (Some(app_id), Some(lo), Some(hi)) = (event.uint(0), event.uint(4), event.uint(8))
            else {
                continue;
            };
            let frame_ns = u64::from(hi) << 32 | u64::from(lo);
            let at = ctx.clock.monotonic();
            for slot in [&mut game, &mut steam] {
                if slot.app_id == app_id {
                    slot.pending = false;
                    if (FRAME_MIN_NS..=FRAME_MAX_NS).contains(&frame_ns) {
                        slot.push(at, frame_ns);
                    }
                    break;
                }
            }
        }
    }
}

/// A `wl_display.error`: the compositor ends the connection after it.
fn check_error(event: &Event) -> io::Result<()> {
    if event.object != DISPLAY || event.opcode != DISPLAY_ERROR {
        return Ok(());
    }
    let message = event.string(8).map(|(m, _)| m).unwrap_or_default();
    Err(io::Error::other(format!("protocol error: {message}")))
}

/// The id of gamescope's focused window on the display `DISPLAY` names; 0
/// for none or no answer.
fn focused_window(ctx: &Ctx) -> u32 {
    let cmd = Cmd::new("xprop")
        .args(["-root", "-notype", "GAMESCOPE_FOCUSED_WINDOW"])
        .timeout(CTL_TIMEOUT);
    let Outcome::Ran { status: 0, out, .. } = ctx.run.run(&cmd) else {
        return 0;
    };
    out.rsplit_once('=')
        .and_then(|(_, id)| id.trim().parse().ok())
        .unwrap_or(0)
}

/// The app id of the game a Steam reaper of this user runs; 0 for none.
fn game_app_id(ctx: &Ctx) -> u32 {
    let Ok(pids) = ctx.procs.pids() else {
        return 0;
    };
    pids.into_iter()
        .find_map(|pid| monitor::app_of(ctx, pid))
        .unwrap_or(0)
}

/// `perf.json` of `slot` at `now`, one line.
fn write(ctx: &Ctx, share: &Folder, slot: &Slot, now: Instant) -> io::Result<()> {
    let (samples, fps) = slot.window(now);
    let ts = ctx
        .clock
        .now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut line = format!(
        "{{\"schema\":1,\"source\":\"gamescope_control\",\"ts\":{ts},\"app_id\":{},\"samples\":{samples}",
        slot.app_id
    );
    if let Some(fps) = fps {
        line.push_str(&format!(",\"fps\":{fps:.1}"));
    }
    line.push_str("}\n");
    share.write_atomic_sibling(OsStr::new(PERF), 0o644, |f| f.write_all(line.as_bytes()))
}

fn say(message: &str) {
    eprintln!("podstage perf-probe: {message}");
}

//! `podstage launch-when-ready <id>` (F-IMG-04, T-IMG-02): launches the
//! session's queued Steam app once Steam's UI is up. The app command starts
//! it in the background beside Steam; it never blocks Steam. Every failure
//! is a line on stderr and exit 0; only an id that is no id is exit
//! [`NOT_STARTABLE`].
//!
//! Ready: the `System startup time` line of `console_log.txt` past the end
//! the log had at the role's start, plus 5 s. Steam queues a launch it gets
//! before and runs it in the moment of that line, while its UI does not
//! listen yet: it waits for the UI's answer to `ShowInterstitials` and the
//! game never starts, silently. Without the line, 30 s after the second
//! `BrowserReady:` line of `steamui_html.txt`, and a line on stderr says so.
//! Verified: a `GameAction [AppID ...] ... LaunchApp` line of
//! `console_log.txt` after the launch, looked for 30 s. At most two launches
//! and none once a `LaunchApp` line was seen: a second launch of a game that
//! did start runs it twice. 300 s overall.
//!
//! Held: Steam may log `LaunchApp waiting for user response to
//! ShowInterstitials` and show no dialog on the stream: the game never
//! starts, silently. The role then writes `launch.json` to the share dir's
//! app folder
//! (session-files contract `LaunchFile`) and stays as its watch: it removes
//! the file at this app's `CreatingProcess` (its id, or the 32-bit appid of
//! a 64-bit shortcut id), and ends leaving the file when another writer
//! replaced it or the session's first process is gone. Without the removal
//! the hold would show again after the game ended. The watch has no
//! deadline: it ends with the session.
//!
//! A rotated (new inode) or truncated log is read from its start: Steam
//! keeps `*.previous.txt` next to its logs, and an offset into the old file
//! would hide every new line, silently.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use podstage_proto::session_files::LaunchState;
use podstage_proto::session_files::limits::LAUNCH_FILE_BYTES;
use podstage_proto::session_files::paths::LAUNCH;

use crate::fsx::{Folder, Opened};
use crate::run::{Cmd, Ctx};
use crate::sys::ProcRead;

use super::NOT_STARTABLE;

mod end;

/// Where the role looks and writes; `main` builds it from the environment.
#[derive(Debug, Clone)]
pub struct Queued {
    /// Steam's log folder, `$HOME/.local/share/Steam/logs`.
    pub logs: PathBuf,
    /// The share dir's app folder as the session sees it.
    pub share: PathBuf,
    /// The process whose end ends the watch of a hold: PID 1 of the app's
    /// sandbox.
    pub session_pid: u32,
}

/// Steam's UI log and the line of one of its browsers coming up.
const UI_LOG: &str = "steamui_html.txt";
const BROWSER: &str = "BrowserReady:";
/// The browsers of a Steam that is coming up: the desktop's and Big
/// Picture's.
const BROWSERS: usize = 2;

/// Steam's console log, its line at the end of its start and its lines
/// about a launch.
pub(crate) const CONSOLE_LOG: &str = "console_log.txt";
pub(crate) const STARTED: &str = "System startup time";
const ACTION: &str = "GameAction [AppID ";
const LAUNCH_APP: &str = "LaunchApp";
const CREATING: &str = "CreatingProcess";
/// The steps of a launch after `CreatingProcess`.
const LAST_STEPS: [&str; 2] = ["WaitingGameWindow", "Completed"];
/// A step of a launch, and the two that end one: through, or given up.
const STEP: &str = "LaunchApp changed task to ";
const ENDS: [&str; 2] = ["Completed", "Failed"];
/// The first process of a launch, and the last one of the app gone.
const ADDED: &str = "Game process added : AppID ";
const REMOVED: &str = "Game process removed: AppID ";
const HELD: &str = "waiting for user response to ShowInterstitials";

/// The wait after [`STARTED`]: a launch at once meets the UI before it
/// listens.
const SETTLE: Duration = Duration::from_secs(5);
/// How long after its browsers Steam may take to write [`STARTED`], three
/// times what a busy machine needed (8 to 11 s). A Steam that words the line
/// differently gets the launch then, and one where nobody is signed in,
/// which writes none.
const OVERDUE: Duration = Duration::from_secs(30);
/// How long one launch is looked for in the console log.
const VERIFY: Duration = Duration::from_secs(30);
/// The whole wait, Steam's start included: a Steam that fetches itself
/// again first (about 520 MB) is up within it from some 20 Mbit/s on.
const OVERALL: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_secs(1);
const MAX_LAUNCHES: u32 = 2;

/// A Steam id has at most 20 decimal digits (`u64::MAX`).
const MAX_ID_DIGITS: usize = 20;
/// What one look reads of a log; the rest waits for the next look.
const READ_MAX: u64 = 1 << 20;
/// A line longer than this is dropped: no line the role looks for is.
const LINE_MAX: usize = 64 * 1024;

/// `podstage launch-when-ready <id>`: launches `steam://rungameid/<id>`
/// once Steam's UI is up, reports a hold and watches it, and with
/// `report_end` the end of the game ([`end`]). Returns the exit status.
pub fn run(ctx: &Ctx, at: &Queued, id: &str, report_end: bool) -> i32 {
    let Some(apps) = apps(id) else {
        say("launch-when-ready: bad game id");
        return NOT_STARTABLE;
    };
    let deadline = ctx.clock.monotonic() + OVERALL;
    if !ready(ctx, at, id, deadline) {
        return fail(id, "Steam UI not ready");
    }
    // A hold of an earlier run names a launch that is not this one. A
    // removal that fails changes nothing seen: the host removed any hold at
    // this app run's launch, and the state reads a file of an earlier start
    // as none (its since lies before the start).
    if let Ok(share) = Folder::open_beneath(&at.share, &[], false) {
        let _ = share.remove(OsStr::new(LAUNCH));
    }
    let (mut console, mut seen) = match launch(ctx, at, id, &apps, deadline) {
        Ok(taken) => taken,
        Err(why) => return fail(id, why),
    };
    if seen.held && !seen.created_any {
        hold(ctx, at, id, &apps, &mut console, &mut seen);
    }
    if report_end && end::over(ctx, at, &apps, console, seen) {
        match tell(ctx, at, id, LaunchState::Ended) {
            Ok(_) => say(&format!("queued game {id} is over")),
            Err(e) => say(&format!("queued game {id}: its end is not reported: {e}")),
        }
    }
    0
}

/// Launches `id` until Steam took it: what the console log said since. Why
/// not, when it did not.
fn launch(
    ctx: &Ctx,
    at: &Queued,
    id: &str,
    apps: &[String],
    deadline: Instant,
) -> Result<(Tail, Seen), &'static str> {
    let launch = Cmd::new("steam").arg(format!("steam://rungameid/{id}"));
    for _ in 0..MAX_LAUNCHES {
        let mut console = Tail::at_end(&at.logs, CONSOLE_LOG);
        if let Err(e) = ctx.run.spawn_detached(&launch) {
            say(&format!("queued game {id}: {e}"));
        }
        let end = ctx.clock.monotonic() + VERIFY;
        let mut seen = Seen::default();
        loop {
            seen.read(&mut console, apps);
            if seen.created_any || seen.held {
                return Ok((console, seen));
            }
            let now = ctx.clock.monotonic();
            if now >= end {
                break;
            }
            if now >= deadline {
                return if seen.launched {
                    Ok((console, seen))
                } else {
                    Err("timeout")
                };
            }
            ctx.clock.sleep(POLL);
        }
        // Lines written after the last look: a hold is still reported, and
        // any LaunchApp means Steam took the launch.
        seen.read(&mut console, apps);
        if seen.held || seen.launched {
            return Ok((console, seen));
        }
    }
    Err("Steam did not start it")
}

/// Waits until Steam takes a launch; false when `deadline` came first.
fn ready(ctx: &Ctx, at: &Queued, id: &str, deadline: Instant) -> bool {
    let mut console = Tail::at_end(&at.logs, CONSOLE_LOG);
    let mut ui = Tail::at_end(&at.logs, UI_LOG);
    let mut browsers = 0;
    let mut up = None;
    loop {
        if console.lines().iter().any(|l| l.contains(STARTED)) {
            ctx.clock.sleep(SETTLE);
            return true;
        }
        browsers += ui.lines().iter().filter(|l| l.contains(BROWSER)).count();
        let now = ctx.clock.monotonic();
        if browsers >= BROWSERS && now - *up.get_or_insert(now) >= OVERDUE {
            say(&format!(
                "queued game {id}: no \"{STARTED}\" in Steam's {CONSOLE_LOG} {} s after its \
                 browsers, launching without it",
                OVERDUE.as_secs()
            ));
            return true;
        }
        if now >= deadline {
            return false;
        }
        ctx.clock.sleep(POLL);
    }
}

/// The ids a console line names for `id`: itself, and the 32-bit appid of
/// a 64-bit shortcut id (`appid << 32 | 0x02000000`) when that is not 0.
/// None for an id that is not 1 to 20 decimal digits of a `u64`.
fn apps(id: &str) -> Option<Vec<String>> {
    let digits = !id.is_empty() && id.len() <= MAX_ID_DIGITS;
    if !digits || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = id.parse().ok()?;
    let mut apps = vec![id.to_owned()];
    if n >> 32 != 0 {
        apps.push((n >> 32).to_string());
    }
    Some(apps)
}

/// What the console log said since a launch.
#[derive(Debug, Default)]
struct Seen {
    /// Any game reached `CreatingProcess`.
    created_any: bool,
    /// This app did.
    created_mine: bool,
    /// Steam waits for a confirmation it may not show.
    held: bool,
    /// Steam took a launch.
    launched: bool,
    /// The apps with a process, as the log names them.
    up: BTreeSet<String>,
    /// The other apps whose launch is under way: no process yet.
    coming: BTreeSet<String>,
    /// The last process of this app is gone and no launch of it is under
    /// way.
    gone: bool,
}

impl Seen {
    /// Takes the new lines of the log; true when one names this app.
    fn read(&mut self, console: &mut Tail, apps: &[String]) -> bool {
        let mut named = false;
        for line in console.lines() {
            named |= self.line(&line, apps);
        }
        named
    }

    fn line(&mut self, line: &str, apps: &[String]) -> bool {
        if line.contains(HELD) {
            self.held = true;
        }
        let named = |mark: &str| {
            let (_, rest) = line.split_once(mark)?;
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let (app, rest) = rest.split_at(digits);
            Some((app, rest, apps.iter().any(|a| a == app)))
        };
        if let Some((app, _, mine)) = named(ADDED) {
            self.up.insert(app.to_owned());
            self.coming.remove(app);
            self.gone &= !mine;
            return mine;
        }
        if let Some((app, _, mine)) = named(REMOVED) {
            self.up.remove(app);
            self.gone |= mine;
            return mine;
        }
        let Some((app, rest, mine)) = named(ACTION) else {
            return false;
        };
        if rest.contains(LAUNCH_APP) {
            self.launched = true;
            // The last steps of a launch come after its process.
            let starts = !LAST_STEPS.iter().any(|step| rest.contains(step));
            self.gone &= !(mine && starts);
            if let Some((_, step)) = rest.split_once(STEP) {
                if ENDS.iter().any(|end| step.starts_with(end)) {
                    self.coming.remove(app);
                } else if starts && !mine {
                    self.coming.insert(app.to_owned());
                }
            }
        }
        if rest.contains(CREATING) {
            self.created_any = true;
            self.created_mine |= mine;
        }
        mine
    }
}

/// Writes `launch.json`: `id` at `state` now. The line written.
fn tell(ctx: &Ctx, at: &Queued, id: &str, state: LaunchState) -> io::Result<String> {
    let share = Folder::open_beneath(&at.share, &[], false)?;
    let (state, since) = (state.as_str(), ctx.unix_secs());
    let line = format!("{{\"app\": \"{id}\", \"state\": \"{state}\", \"since\": {since}}}\n");
    share.write_atomic_sibling(OsStr::new(LAUNCH), 0o644, |f| f.write_all(line.as_bytes()))?;
    Ok(line)
}

/// Reports the hold in `launch.json` and watches it. Without the share dir
/// or with a failed write, only the line goes out.
fn hold(ctx: &Ctx, at: &Queued, id: &str, apps: &[String], console: &mut Tail, seen: &mut Seen) {
    say(&format!(
        "queued game {id} waits for a confirmation in Steam (ShowInterstitials)"
    ));
    match tell(ctx, at, id, LaunchState::Interstitial) {
        Ok(line) => watch(ctx, at, line.as_bytes(), apps, console, seen),
        Err(e) => say(&format!("queued game {id}: the hold is not shown: {e}")),
    }
}

/// Removes the hold `line` once this app reaches `CreatingProcess`; ends
/// leaving it when the file changed or the session's first process is
/// gone. Unknown is not gone: the watch goes on.
fn watch(
    ctx: &Ctx,
    at: &Queued,
    line: &[u8],
    apps: &[String],
    console: &mut Tail,
    seen: &mut Seen,
) {
    let name = OsStr::new(LAUNCH);
    let Ok(share) = Folder::open_beneath(&at.share, &[], false) else {
        return;
    };
    let ours = || {
        let read = share.read_regular(name, LAUNCH_FILE_BYTES);
        matches!(read, Ok(Some(b)) if b == line)
    };
    loop {
        if ctx.procs.stat(at.session_pid) == ProcRead::Gone || !ours() {
            return;
        }
        seen.read(console, apps);
        if seen.created_mine {
            if ours() {
                let _ = share.remove(name);
            }
            return;
        }
        ctx.clock.sleep(POLL);
    }
}

/// The complete lines a log gained since the last look. The file is
/// opened by name at each look, so a rotated log is seen.
struct Tail {
    logs: PathBuf,
    name: &'static str,
    /// The inode the offset belongs to; None for a log that was not there.
    ino: Option<u64>,
    offset: u64,
    partial: Vec<u8>,
}

impl Tail {
    /// The log `name` of `logs` from its end as it is now.
    fn at_end(logs: &Path, name: &'static str) -> Tail {
        let mut tail = Tail {
            logs: logs.to_path_buf(),
            name,
            ino: None,
            offset: 0,
            partial: Vec::new(),
        };
        if let Some((_, meta)) = tail.open() {
            tail.ino = Some(meta.ino());
            tail.offset = meta.len();
        }
        tail
    }

    fn open(&self) -> Option<(File, Metadata)> {
        let folder = Folder::open_beneath(&self.logs, &[], false).ok()?;
        match folder.open_regular(OsStr::new(self.name)) {
            Ok(Opened::Regular(file, meta)) => Some((file, meta)),
            _ => None,
        }
    }

    /// The lines written since the last look; none for a log that does not
    /// read.
    fn lines(&mut self) -> Vec<String> {
        let Some((mut file, meta)) = self.open() else {
            return Vec::new();
        };
        if self.ino != Some(meta.ino()) || meta.len() < self.offset {
            self.ino = Some(meta.ino());
            self.offset = 0;
            self.partial.clear();
        }
        let mut bytes = Vec::new();
        let read = file
            .seek(SeekFrom::Start(self.offset))
            .and_then(|_| io::Read::take(&mut file, READ_MAX).read_to_end(&mut bytes));
        if read.is_err() {
            return Vec::new();
        }
        self.offset += u64::try_from(bytes.len()).unwrap_or(0);
        self.partial.extend_from_slice(&bytes);
        let Some(last) = self.partial.iter().rposition(|&b| b == b'\n') else {
            if self.partial.len() > LINE_MAX {
                self.partial.clear();
            }
            return Vec::new();
        };
        let rest = self.partial.split_off(last + 1);
        let done = std::mem::replace(&mut self.partial, rest);
        done.split(|&b| b == b'\n')
            .filter(|l| !l.is_empty() && l.len() <= LINE_MAX)
            .map(|l| String::from_utf8_lossy(l).into_owned())
            .collect()
    }
}

/// The end of a launch that did not happen: a line, exit 0.
fn fail(id: &str, why: &str) -> i32 {
    say(&format!("queued game {id} not launched: {why}"));
    0
}

fn say(message: &str) {
    eprintln!("podstage: {message}");
}

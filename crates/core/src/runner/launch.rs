//! `podstage launch-when-ready <id>` (F-IMG-04, T-IMG-02): launches the
//! session's queued Steam app once Steam's UI is up. The app command starts
//! it in the background beside Steam; it never blocks Steam. Every failure
//! is a line on stderr and exit 0; only an id that is no id is exit
//! [`NOT_STARTABLE`].
//!
//! Ready: the second `BrowserReady:` line of `steamui_html.txt` past the
//! end the log had at the role's start, plus 3 s. Verified: a `GameAction
//! [AppID ...] ... LaunchApp` line of `console_log.txt` after the launch,
//! looked for 30 s. At most two launches and none once a `LaunchApp` line
//! was seen: a second launch of a game that did start runs it twice. 180 s
//! overall.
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

use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use podstage_proto::session_files::limits::LAUNCH_FILE_BYTES;
use podstage_proto::session_files::paths::LAUNCH;

use crate::fsx::{Folder, Opened};
use crate::run::{Cmd, Ctx};
use crate::sys::ProcRead;

use super::NOT_STARTABLE;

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
const READY: &str = "BrowserReady:";
/// The browsers up before Steam takes a launch: the desktop's and Big
/// Picture's.
const READY_LINES: usize = 2;

/// Steam's console log and its lines about a launch.
const CONSOLE_LOG: &str = "console_log.txt";
const ACTION: &str = "GameAction [AppID ";
const LAUNCH_APP: &str = "LaunchApp";
const CREATING: &str = "CreatingProcess";
const HELD: &str = "waiting for user response to ShowInterstitials";

/// The wait after the ready line: Steam drops a launch it gets while its
/// UI still loads, silently.
const SETTLE: Duration = Duration::from_secs(3);
/// How long one launch is looked for in the console log.
const VERIFY: Duration = Duration::from_secs(30);
/// The whole wait, Steam's start included.
const OVERALL: Duration = Duration::from_secs(180);
const POLL: Duration = Duration::from_secs(1);
const MAX_LAUNCHES: u32 = 2;

/// A Steam id has at most 20 decimal digits (`u64::MAX`).
const MAX_ID_DIGITS: usize = 20;
/// What one look reads of a log; the rest waits for the next look.
const READ_MAX: u64 = 1 << 20;
/// A line longer than this is dropped: no line the role looks for is.
const LINE_MAX: usize = 64 * 1024;

/// `podstage launch-when-ready <id>`: launches `steam://rungameid/<id>`
/// once Steam's UI is up, reports a hold and watches it. Returns the exit
/// status.
pub fn run(ctx: &Ctx, at: &Queued, id: &str) -> i32 {
    let Some(apps) = apps(id) else {
        say("launch-when-ready: bad game id");
        return NOT_STARTABLE;
    };
    let deadline = ctx.clock.monotonic() + OVERALL;
    let mut ui = Tail::at_end(&at.logs, UI_LOG);
    let mut ready = 0;
    loop {
        ready += ui.lines().iter().filter(|l| l.contains(READY)).count();
        if ready >= READY_LINES {
            break;
        }
        if ctx.clock.monotonic() >= deadline {
            return fail(id, "Steam UI not ready");
        }
        ctx.clock.sleep(POLL);
    }
    ctx.clock.sleep(SETTLE);
    // A hold of an earlier run names a launch that is not this one. A
    // removal that fails changes nothing seen: the host removed any hold at
    // this app run's launch, and the state reads a file of an earlier start
    // as none (its since lies before the start).
    if let Ok(share) = Folder::open_beneath(&at.share, &[], false) {
        let _ = share.remove(OsStr::new(LAUNCH));
    }

    let launch = Cmd::new("steam").arg(format!("steam://rungameid/{id}"));
    let mut launched = false;
    for _ in 0..MAX_LAUNCHES {
        let mut console = Tail::at_end(&at.logs, CONSOLE_LOG);
        if let Err(e) = ctx.run.spawn_detached(&launch) {
            say(&format!("queued game {id}: {e}"));
        }
        let end = ctx.clock.monotonic() + VERIFY;
        let mut seen = Seen::default();
        loop {
            seen.read(&mut console, &apps);
            if seen.created_any {
                return 0;
            }
            if seen.held {
                return hold(ctx, at, id, &apps, console, seen);
            }
            launched |= seen.launched;
            let now = ctx.clock.monotonic();
            if now >= end {
                break;
            }
            if now >= deadline {
                return if launched { 0 } else { fail(id, "timeout") };
            }
            ctx.clock.sleep(POLL);
        }
        // Lines written after the last look: a hold is still reported, and
        // any LaunchApp means Steam took the launch.
        seen.read(&mut console, &apps);
        if seen.held {
            return hold(ctx, at, id, &apps, console, seen);
        }
        if launched || seen.launched {
            return 0;
        }
    }
    fail(id, "Steam did not start it")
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
}

impl Seen {
    fn read(&mut self, console: &mut Tail, apps: &[String]) {
        for line in console.lines() {
            self.line(&line, apps);
        }
    }

    fn line(&mut self, line: &str, apps: &[String]) {
        if line.contains(HELD) {
            self.held = true;
        }
        let Some(at) = line.find(ACTION) else {
            return;
        };
        let rest = &line[at + ACTION.len()..];
        if rest.contains(LAUNCH_APP) {
            self.launched = true;
        }
        if rest.contains(CREATING) {
            self.created_any = true;
            let mine = apps.iter().any(|app| {
                rest.strip_prefix(app.as_str())
                    .and_then(|r| r.strip_prefix(','))
                    .is_some_and(|r| r.contains(CREATING))
            });
            self.created_mine |= mine;
        }
    }
}

/// Reports the hold, writes `launch.json` and watches it. Without the
/// share dir or with a failed write, only the line goes out.
fn hold(ctx: &Ctx, at: &Queued, id: &str, apps: &[String], console: Tail, seen: Seen) -> i32 {
    say(&format!(
        "queued game {id} waits for a confirmation in Steam (ShowInterstitials)"
    ));
    let Ok(share) = Folder::open_beneath(&at.share, &[], false) else {
        return 0;
    };
    let since = ctx
        .clock
        .now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("{{\"app\": \"{id}\", \"state\": \"interstitial\", \"since\": {since}}}\n");
    let written =
        share.write_atomic_sibling(OsStr::new(LAUNCH), 0o644, |f| f.write_all(line.as_bytes()));
    if let Err(e) = written {
        say(&format!("queued game {id}: the hold is not shown: {e}"));
        return 0;
    }
    watch(ctx, at, &share, line.as_bytes(), apps, console, seen);
    0
}

/// Removes the hold `line` once this app reaches `CreatingProcess`; ends
/// leaving it when the file changed or the session's first process is
/// gone. Unknown is not gone: the watch goes on.
fn watch(
    ctx: &Ctx,
    at: &Queued,
    share: &Folder,
    line: &[u8],
    apps: &[String],
    mut console: Tail,
    mut seen: Seen,
) {
    let name = OsStr::new(LAUNCH);
    let ours = |share: &Folder| {
        let read = share.read_regular(name, LAUNCH_FILE_BYTES);
        matches!(read, Ok(Some(b)) if b == line)
    };
    loop {
        if ctx.procs.stat(at.session_pid) == ProcRead::Gone || !ours(share) {
            return;
        }
        seen.read(&mut console, apps);
        if seen.created_mine {
            if ours(share) {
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

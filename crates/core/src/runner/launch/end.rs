//! When the launched game is over (`launch-when-ready --report-end`), for a
//! session that ends with it.
//!
//! `console_log.txt` says it: `Game process added : AppID <id>` at a launch
//! and `Game process removed: AppID <id>` once Steam counts no process below
//! the launch any more. A launcher that ends before its game ends nothing
//! that way. A game that restarts itself through Steam is removed and added
//! again, with the `LaunchApp` steps of its new launch between the two: a
//! step takes the end back. Over is a game that was removed, with no step
//! since, nothing said of it for [`QUIET`] and its saves uploaded.
//! `gameprocess_log.txt` names single processes alone, and `content_log.txt`
//! says `App Running` of Steam's apps, never of a shortcut.
//!
//! Steam uploads the saves as a game ends, and the session's end cuts that.
//! `cloud_log.txt` says `Starting sync (up` and, silent for as long as a
//! file takes, `Upload complete` or `Failed sync`. One without such an end
//! is waited for until [`UPLOAD`] after the game.
//!
//! A game that never came up is never over. Another game that runs at the
//! end, or whose launch is under way then, keeps the session: nothing is
//! reported then, or later.

use std::time::Duration;

use crate::run::Ctx;
use crate::sys::ProcRead;

use super::{POLL, Queued, Seen, Tail};

/// Steam's log of the saves it syncs, each line with `[AppID <id>]`.
const CLOUD_LOG: &str = "cloud_log.txt";

/// How long nothing is said of a game without a process before it is over.
const QUIET: Duration = Duration::from_secs(5);

/// The upload of an app's saves begins; it is through, or given up.
const UP: &str = "Starting sync (up";
const UP_ENDS: [&str; 2] = ["Upload complete", "Failed sync"];

/// How long after its end a game's upload holds the session at most.
const UPLOAD: Duration = Duration::from_secs(120);

/// Waits for the end of the game `apps` names; false when the session's
/// first process went first, or another game runs or starts then.
pub(super) fn over(
    ctx: &Ctx,
    at: &Queued,
    apps: &[String],
    mut console: Tail,
    mut seen: Seen,
) -> bool {
    let mut cloud = Tail::at_end(&at.logs, CLOUD_LOG);
    let tags: Vec<String> = apps.iter().map(|app| format!("[AppID {app}]")).collect();
    let (mut uploads, mut quiet, mut gone) = (false, None, None);
    loop {
        if ctx.procs.stat(at.session_pid) == ProcRead::Gone {
            return false;
        }
        if seen.read(&mut console, apps) {
            quiet = None;
        }
        for line in cloud.lines() {
            if !tags.iter().any(|t| line.contains(t)) {
                continue;
            }
            quiet = None;
            uploads |= line.contains(UP);
            uploads &= !UP_ENDS.iter().any(|end| line.contains(end));
        }
        let now = ctx.clock.monotonic();
        if seen.gone {
            let silent = now - *quiet.get_or_insert(now) >= QUIET;
            let late = now - *gone.get_or_insert(now) >= UPLOAD;
            if late || (silent && !uploads) {
                return seen.up.is_empty() && seen.coming.is_empty();
            }
        } else {
            gone = None;
        }
        ctx.clock.sleep(POLL);
    }
}

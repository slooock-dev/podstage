//! The journal of the session containers (F-MON-07) and the line that says
//! why one died (F-SES-07). podman runs every session container with
//! `--log-driver=journald`; without it both read nothing, silently.
//!
//! A read matches `CONTAINER_NAME` of each session asked for (journald
//! ORs matches of one field). A read with no session runs no `journalctl`:
//! without a match it would hand out the user's whole journal.

use std::time::Duration;

use podstage_proto::{Code, Sid};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::podman::calls::{self, Inspect};
use crate::run::{Cmd, Ctx, Outcome, Stream};
use crate::saves::text::iso_utc;
use crate::session::state;

/// What one journal read waits.
const TIMEOUT: Duration = Duration::from_secs(15);

/// One read of a followed session per this.
const FOLLOW_POLL: Duration = Duration::from_secs(1);

/// What a look of the follow waits for podman's answer about the container.
const FOLLOW_INSPECT: Duration = Duration::from_secs(5);

/// How many of the last lines of a dead container are searched.
const DIED_LINES: &str = "200";

/// The words that mark a line as naming a failure, at a word's start.
const FAILURE_WORDS: [&str; 4] = ["error", "failed", "fatal", "panic"];

/// One journal line of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub sandbox: Sid,
    /// UTC with milliseconds, `""` when the entry names no time.
    pub t: String,
    pub msg: String,
    /// Where the next read goes on (`--after-cursor`), `""` without one.
    pub cursor: String,
}

fn journalctl(ctx: &Ctx, args: Vec<String>) -> Result<String> {
    let cmd = Cmd::new("journalctl").args(args).timeout(TIMEOUT);
    answered(ctx.run.run(&cmd))
}

/// The output of a `journalctl` run that exited 0, else its error.
fn answered(outcome: Outcome) -> Result<String> {
    match outcome {
        Outcome::Ran { status: 0, out, .. } => Ok(out),
        Outcome::Ran { status, err, .. } => Err(Error::new(
            Code::Internal,
            format!("journalctl failed with exit {status}: {}", err.trim()),
        )),
        Outcome::NoAnswer => Err(Error::new(Code::NoAnswer, "journalctl gave no answer")),
        Outcome::NotFound => Err(Error::new(Code::NotFound, "journalctl is not installed")),
    }
}

fn matching(ctx: &Ctx, sid: &Sid) -> String {
    format!("CONTAINER_NAME={}", ctx.paths.container_name(sid))
}

/// The lines of the sessions `sids` after the cursor `since`, at most
/// `limit` (the last ones without a cursor). A journal that does not
/// answer is an error, never an empty journal.
pub fn read(ctx: &Ctx, sids: &[Sid], since: Option<&str>, limit: u32) -> Result<Vec<Line>> {
    if sids.is_empty() {
        return Ok(Vec::new());
    }
    let mut args: Vec<String> = ["-o", "json", "--no-pager", "-n"]
        .map(str::to_owned)
        .to_vec();
    args.push(limit.to_string());
    if let Some(cursor) = since.filter(|c| !c.is_empty()) {
        args.push(format!("--after-cursor={cursor}"));
    }
    args.extend(sids.iter().map(|sid| matching(ctx, sid)));
    let out = journalctl(ctx, args)?;
    let names: Vec<(String, &Sid)> = sids
        .iter()
        .map(|sid| (ctx.paths.container_name(sid), sid))
        .collect();
    Ok(out.lines().filter_map(|raw| line(raw, &names)).collect())
}

/// Follows the journal of the session of `sid` started at `started`
/// (`session start --attach`, F-CLI-21a): every line since its start goes
/// to `on_line` in order, then each second the lines after the last one's
/// cursor, until that session stops: its state gone or of another start,
/// or its container dead or absent. The look comes before the read, so the
/// lines the session wrote before its end still go out. podman silent
/// keeps the follow: it does not say the session stopped. A journal that
/// does not answer is an error. The follow also ends, with Ok, once
/// `go_on` says false, a read it cut short included.
pub fn follow(
    ctx: &Ctx,
    sid: &Sid,
    started: u64,
    on_line: &mut dyn FnMut(&Line),
    go_on: &dyn Fn() -> bool,
) -> Result<()> {
    let names = [(ctx.paths.container_name(sid), sid)];
    let matched = matching(ctx, sid);
    let mut cursor = String::new();
    loop {
        if !go_on() {
            return Ok(());
        }
        let runs = still_runs(ctx, sid, started);
        let from = if cursor.is_empty() {
            format!("--since=@{started}")
        } else {
            format!("--after-cursor={cursor}")
        };
        let args = ["-o", "json", "--no-pager", from.as_str(), matched.as_str()];
        let cmd = Cmd::new("journalctl").args(args).timeout(TIMEOUT);
        let outcome = ctx.run.run_lines(&cmd, &mut |stream, raw| {
            let entry = (stream == Stream::Out)
                .then(|| std::str::from_utf8(raw).ok())
                .flatten()
                .and_then(|raw| line(raw, &names));
            if let Some(entry) = entry {
                if !entry.cursor.is_empty() {
                    cursor.clone_from(&entry.cursor);
                }
                on_line(&entry);
            }
        });
        // An interrupt ends the read it arrives in: its outcome is no
        // journal error.
        if !go_on() {
            return Ok(());
        }
        answered(outcome)?;
        if !runs {
            return Ok(());
        }
        ctx.clock.sleep(FOLLOW_POLL);
    }
}

/// Whether the session of `sid` started at `started` may still run: its
/// state names this start and its container lives or podman is silent. A
/// state that does not read leaves the container's name to decide.
fn still_runs(ctx: &Ctx, sid: &Sid, started: u64) -> bool {
    let container = match state::load(ctx, sid) {
        Ok(Some(record)) if record.started == started => record
            .container
            .unwrap_or_else(|| ctx.paths.container_name(sid)),
        Ok(_) => return false,
        Err(_) => ctx.paths.container_name(sid),
    };
    !matches!(
        calls::inspect(ctx, &container, FOLLOW_INSPECT),
        Inspect::Dead | Inspect::Absent
    )
}

/// One `-o json` entry of a session in `names`; None for any other text.
fn line(raw: &str, names: &[(String, &Sid)]) -> Option<Line> {
    let entry: Value = serde_json::from_str(raw).ok()?;
    let name = entry.get("CONTAINER_NAME")?.as_str()?;
    let (_, sid) = names.iter().find(|(n, _)| n == name)?;
    let text = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or_default();
    Some(Line {
        sandbox: (*sid).clone(),
        t: time(text("__REALTIME_TIMESTAMP")),
        msg: message(entry.get("MESSAGE")),
        cursor: text("__CURSOR").to_owned(),
    })
}

/// journald hands a message that is no UTF-8 over as a list of bytes.
fn message(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(bytes)) => bytes
            .iter()
            .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
            .collect::<Option<Vec<u8>>>()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Microseconds since the epoch, as the entry spells them.
fn time(us: &str) -> String {
    let Ok(us) = us.parse::<i64>() else {
        return String::new();
    };
    let secs = us.div_euclid(1_000_000);
    let millis = us.rem_euclid(1_000_000) / 1000;
    format!("{}.{millis:03}+00:00", iso_utc(secs, ""))
}

/// Why the session container of `sid`, started at `started`, exited right
/// after its start: its last log line since then that names a failure,
/// else its last line, else a pointer at the session log.
pub fn died_detail(ctx: &Ctx, sid: &Sid, started: u64) -> String {
    let args = vec![
        "-o".to_owned(),
        "cat".to_owned(),
        "--no-pager".to_owned(),
        "-n".to_owned(),
        DIED_LINES.to_owned(),
        format!("--since=@{started}"),
        matching(ctx, sid),
    ];
    let out = journalctl(ctx, args).unwrap_or_else(|e| {
        log::warn!("{sid}: {e}");
        String::new()
    });
    let lines: Vec<String> = out
        .lines()
        .map(|l| plain(l).trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    let found = lines
        .iter()
        .rev()
        .find(|l| names_failure(l))
        .or(lines.last());
    let text = "the session container exited right after its start";
    match found {
        Some(line) => format!("{text}: {line}"),
        None => format!("{text}; see the session log"),
    }
}

/// `line` without its terminal colour and cursor sequences
/// (`ESC [ digits and ; letter`).
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find("\u{1b}[") {
        out.push_str(&rest[..at]);
        let body = &rest[at + 2..];
        let end = body.find(|c: char| !(c.is_ascii_digit() || c == ';'));
        match end {
            Some(end) if body[end..].starts_with(|c: char| c.is_ascii_alphabetic()) => {
                rest = &body[end + 1..];
            }
            _ => {
                out.push_str("\u{1b}[");
                rest = body;
            }
        }
    }
    out.push_str(rest);
    out
}

fn names_failure(line: &str) -> bool {
    let lower = line.to_lowercase();
    FAILURE_WORDS.iter().any(|word| {
        lower.match_indices(word).any(|(at, _)| {
            !lower[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    })
}

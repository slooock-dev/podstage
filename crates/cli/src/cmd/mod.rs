//! The commands: each takes its parsed arguments, calls one operation of
//! the core and prints its result. No rule lives here.
//!
//! Exit codes: 0 done, 1 a refusal or a failure, 2 a usage error or an
//! unanswered question.

pub mod config;
pub mod desktop;
pub mod device;
pub mod doctor;
pub mod experimental;
pub mod game;
pub mod interrupt;
pub mod provision;
pub mod runtime;
pub mod sandbox;
pub mod saves;
pub mod session;
pub mod setup;
pub mod steam;
pub mod take_over;
pub mod uninstall;
pub mod web;

use std::io::{BufRead, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::Arc;

use podstage_core::error::{Error, Result};
use podstage_core::paths::Paths;
use podstage_core::run::{Ctx, Progress};
use podstage_core::session::{Listing, SessionInfo, lifecycle};
use podstage_proto::{Blocker, Code, Sid, api::StartAnswer};

/// The exit status of a usage error or an unanswered question.
pub const USAGE: u8 = 2;

/// What a command runs with.
pub struct Env {
    pub ctx: Ctx,
    /// The signals the command takes over ([`interrupt::watch`]).
    pub interrupt: Arc<interrupt::Interrupt>,
}

impl Env {
    pub fn new(paths: Result<Paths>) -> std::result::Result<Env, ExitCode> {
        match paths {
            Ok(paths) => Ok(Env {
                ctx: Ctx::system(paths),
                interrupt: Arc::default(),
            }),
            Err(e) => Err(fail(&e)),
        }
    }
}

/// Every line of a long call, on stdout as it arrives.
pub struct Print;

impl Progress for Print {
    fn step(&self, line: &str) {
        println!("{line}");
    }
}

/// Progress of a call whose answer says everything.
pub struct Quiet;

impl Progress for Quiet {
    fn step(&self, _line: &str) {}
}

/// A refused question: the request needs a flag or an answer.
fn unanswered(code: Code) -> bool {
    matches!(code, Code::ConfirmNeeded | Code::KeepSyncNeeded)
}

/// The exit status of a refusal with `code`.
fn status_of(code: Code) -> u8 {
    if unanswered(code) { USAGE } else { 1 }
}

/// The lines of a refusal: `podstage: <code>: <detail>`, a busy lock with
/// the advice to retry, a field error as `field: message` lines.
fn refusal(e: &Error) -> Vec<String> {
    let code = e.code.as_str();
    let fields = e.extra.get("fields").and_then(|f| f.as_object());
    if let (Code::Invalid | Code::ConfigInvalid, Some(fields)) = (e.code, fields)
        && !fields.is_empty()
    {
        let mut lines = vec![format!("podstage: {code}: {}", e.detail)];
        lines.extend(
            fields
                .iter()
                .map(|(key, value)| format!("  {key}: {}", value.as_str().unwrap_or_default())),
        );
        return lines;
    }
    let again = if e.code == Code::Busy {
        "; try again in a moment"
    } else {
        ""
    };
    vec![format!("podstage: {code}: {}{again}", e.detail)]
}

/// Prints the refusal and answers its exit status.
pub fn fail(e: &Error) -> ExitCode {
    for line in refusal(e) {
        eprintln!("{line}");
    }
    ExitCode::from(status_of(e.code))
}

/// A usage error clap cannot express.
pub fn usage(text: &str) -> ExitCode {
    eprintln!("podstage: {text}");
    ExitCode::from(USAGE)
}

/// Runs a command body and prints its refusal.
pub fn run(body: impl FnOnce() -> Result<ExitCode>) -> ExitCode {
    body().unwrap_or_else(|e| fail(&e))
}

/// The flag that answers `answer`.
fn flag(answer: StartAnswer) -> &'static str {
    match answer {
        StartAnswer::CloseSandboxSteam => "--close-sandbox-steam",
        StartAnswer::Resolution => "--resolution WxH@R",
        StartAnswer::Force => "--force",
        StartAnswer::ConfirmDesktopSteam => "--close-desktop-steam",
        StartAnswer::AlwaysCloseDesktopSteam => "--always-close-desktop-steam",
        StartAnswer::LeaveOutTakenOver => "--leave-out-taken-over",
        StartAnswer::Other(_) => "",
    }
}

/// The blockers of a `blocked` refusal, each with the flags that answer it;
/// any other refusal as [`fail`].
pub fn blocked(e: &Error) -> ExitCode {
    let blockers = e
        .extra
        .get("blockers")
        .and_then(|b| serde_json::from_value::<Vec<Blocker>>(b.clone()).ok());
    let (Code::Blocked, Some(blockers)) = (e.code, blockers) else {
        return fail(e);
    };
    for line in blocker_lines(&e.detail, &blockers) {
        eprintln!("{line}");
    }
    ExitCode::FAILURE
}

fn blocker_lines(detail: &str, blockers: &[Blocker]) -> Vec<String> {
    let mut lines = vec![format!("podstage: blocked: {detail}")];
    for b in blockers {
        lines.push(format!("  {}: {}", b.code.as_str(), b.detail));
        if !b.answers.is_empty() {
            let flags: Vec<&str> = b.answers.iter().map(|a| flag(*a)).collect();
            lines.push(format!("    answer with: {}", flags.join(" or ")));
        }
        if let Some(choices) = &b.choices {
            lines.push(format!("    choices: {}", choices.join(", ")));
        }
    }
    lines
}

/// Asks `question` on stdout and reads one line of stdin, the empty string
/// at its end.
pub fn ask(question: &str) -> String {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() {
        return String::new();
    }
    line.trim().to_owned()
}

/// `text` in the ANSI colour `code` on a terminal, bare otherwise.
pub fn colour(text: &str, code: &str) -> String {
    if std::io::stdout().is_terminal() {
        format!("\u{1b}[{code}m{text}\u{1b}[0m")
    } else {
        text.to_owned()
    }
}

/// Unix seconds as `YYYY-MM-DD HH:MM UTC`.
pub fn stamp(secs: u64) -> String {
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Gregorian, proleptic).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3600,
        rest % 3600 / 60
    )
}

/// What is known of this instance's sessions.
pub struct Sessions {
    pub listed: Vec<SessionInfo>,
    /// A session of an older version runs.
    pub foreign: bool,
    /// Why the container engine gave no answer. Then `listed` holds only
    /// the recorded sessions, and a sandbox missing from it may run.
    pub silent: Option<String>,
}

/// What a list says when it is partial.
pub const INCOMPLETE: &str = "note: podman gave no answer, the list is incomplete";

/// `Code::NoAnswer` when nothing is known: silence never reads as
/// "nothing runs".
pub fn sessions(ctx: &Ctx) -> Result<Sessions> {
    let (listed, listing) = lifecycle::listing(ctx);
    let listed: Vec<SessionInfo> = listed.into_iter().filter(SessionInfo::counts).collect();
    let (foreign, silent) = match listing {
        Listing::Answered { foreign } => (foreign, None),
        Listing::NoAnswer(why) if listed.is_empty() => {
            return Err(Error::new(Code::NoAnswer, why));
        }
        Listing::NoAnswer(why) => (false, Some(why)),
        Listing::NotListed => {
            return Err(Error::new(Code::NoAnswer, "the sessions were not listed"));
        }
    };
    Ok(Sessions {
        listed,
        foreign,
        silent,
    })
}

/// The configured sandbox `sid`, or `not_found`.
pub fn known(ctx: &Ctx, sid: &Sid) -> Result<()> {
    let cfg = podstage_core::config::load(ctx)?;
    podstage_core::sandbox::find(&cfg, sid).map(drop)
}

/// A sandbox name argument.
pub fn sid(text: &str) -> std::result::Result<Sid, String> {
    Sid::parse(text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use podstage_testkit::covers;

    #[test]
    fn test_exit_codes_follow_the_error_code() {
        covers!("T-CLI-04", "F-CLI-01");
        assert_eq!(status_of(Code::ConfirmNeeded), 2);
        assert_eq!(status_of(Code::KeepSyncNeeded), 2);
        for code in [
            Code::NotFound,
            Code::Invalid,
            Code::ConfigInvalid,
            Code::Busy,
        ] {
            assert_eq!(status_of(code), 1, "{code:?}");
        }
    }

    #[test]
    fn test_blockers_name_their_flags() {
        covers!("F-CLI-21");
        let lines = blocker_lines(
            "session 'stream-a' cannot start",
            &[
                Blocker::new(Code::HostLock, "a game is held", vec![StartAnswer::Force]),
                Blocker::new(
                    Code::DesktopSteam,
                    "steam runs",
                    vec![
                        StartAnswer::ConfirmDesktopSteam,
                        StartAnswer::AlwaysCloseDesktopSteam,
                    ],
                ),
            ],
        );
        assert!(
            lines.contains(&"    answer with: --force".to_owned()),
            "{lines:?}"
        );
        assert!(
            lines.contains(
                &"    answer with: --close-desktop-steam or --always-close-desktop-steam"
                    .to_owned()
            ),
            "{lines:?}"
        );
    }

    #[test]
    fn test_stamp_is_utc() {
        covers!("F-CLI-12");
        assert_eq!(stamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(stamp(1_800_000_000), "2027-01-15 08:00 UTC");
        assert_eq!(stamp(951_827_696), "2000-02-29 12:34 UTC");
    }
}

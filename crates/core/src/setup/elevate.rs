//! Root lines run through `pkexec` for a local caller of the service
//! (design section 0, F-SET-06): the person authenticates in the system's
//! dialog. A device gets the same line to copy; the CLI prints it.
//!
//! A [`Staged`] comes only from `fix::staged`, `fix::staged_of` and
//! `uninstall::staged`, which build it from fixed words and staged files:
//! nothing outside the core can make one, so no text of a request reaches
//! root. It runs as `pkexec /bin/sh -c <line>`, bounded by [`TIMEOUT`] (the
//! person may take minutes to type) with each output stream cut at
//! [`OUTPUT_MAX`].
//!
//! Every staged line is a marker script (`shell::script`) whose last command
//! prints its marker, so a line that ran exits 0. Exit 126 or 127 without a
//! marker of the line's nonce is therefore `pkexec`'s own answer (dismissed,
//! no agent or not authorized), never a step's status; read as a step's
//! status it would report a root part as run while nothing ran. In those
//! cases a fix line stays pending, so the person can run it by hand and
//! report its output to `setup.applied`.

use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::api::{AppliedRequest, RootRun};

use super::{fix, shell};
use crate::doctor::Host;
use crate::error::{Error, Result};
use crate::run::{Cmd, Ctx, Outcome};

/// What the person and the line may take together.
pub const TIMEOUT: Duration = Duration::from_secs(600);

/// What is kept of the line's output: of each stream by the runner, and of
/// both together in `RootRun.output`. A marker past it is lost, and its
/// item counts as failed, never as done.
pub const OUTPUT_MAX: usize = 64 * 1024;

/// How much of the output a `fix_failed` detail quotes.
const DETAIL_TAIL: usize = 2 * 1024;

/// A root line the core staged, and what reading its output needs.
#[derive(Debug, Clone)]
pub struct Staged {
    line: String,
    nonce: String,
    items: usize,
    report: Report,
}

#[derive(Debug, Clone)]
enum Report {
    /// A fix line, pending until its output is reported: `fix::applied`
    /// reads its markers against the system's files of `Host`.
    Fix(Host),
    /// The root part of the uninstall: one item, nothing pending.
    Uninstall,
}

impl Staged {
    /// A fix line of `items` items with markers of `nonce`, registered as
    /// pending by the caller.
    pub(crate) fn fix(host: &Host, nonce: String, line: String, items: usize) -> Staged {
        Staged {
            line,
            nonce,
            items,
            report: Report::Fix(host.clone()),
        }
    }

    /// The root part of the uninstall, `steps` as one item under a nonce of
    /// its own. The device's copy of it (`UninstallHandoff.root_shell`) is
    /// the same chain without the marker.
    pub(crate) fn uninstall(steps: &[Vec<String>]) -> Result<Staged> {
        let nonce = shell::nonce()?;
        Ok(Staged {
            line: shell::script(&[shell::chain(steps)], &nonce),
            nonce,
            items: 1,
            report: Report::Uninstall,
        })
    }

    /// The line `pkexec` runs.
    pub fn line(&self) -> &str {
        &self.line
    }

    pub(crate) fn into_line(self) -> String {
        self.line
    }
}

/// Runs `staged` through `pkexec` and reads its output: a fix line's
/// output goes to `fix::applied` (the function `setup.applied` uses), the
/// uninstall's is read for its one marker. Refusals: `Code::NoAgent` when
/// `pkexec` is missing or answers 127, `Code::Dismissed` for 126,
/// `Code::NoAnswer` when [`TIMEOUT`] passed (the line may still run as
/// root), `Code::FixFailed` when `pkexec` ran and the output holds no
/// marker of the line's nonce. A fix line is pending after each of them.
/// `Code::Invalid` when a fix line is no longer pending
/// (`pending::take`).
pub fn run(ctx: &Ctx, staged: &Staged) -> Result<RootRun> {
    let cmd = Cmd::new("pkexec")
        .args(["/bin/sh", "-c"])
        .arg(&staged.line)
        .timeout(TIMEOUT)
        .max_output(OUTPUT_MAX);
    let (status, output) = match ctx.run.run(&cmd) {
        Outcome::Ran {
            status, out, err, ..
        } => (status, capped(out + &err)),
        Outcome::NotFound => {
            return Err(Error::new(
                Code::NoAgent,
                "pkexec is not installed; run the line by hand",
            ));
        }
        Outcome::NoAnswer => {
            return Err(Error::new(
                Code::NoAnswer,
                format!(
                    "pkexec gave no answer within {} s; the line may still run",
                    TIMEOUT.as_secs()
                ),
            ));
        }
    };
    if !shell::marked_by(&output, &staged.nonce) {
        return Err(match status {
            126 => Error::new(
                Code::Dismissed,
                "the authentication dialog was dismissed (pkexec exit 126)",
            ),
            127 => Error::new(
                Code::NoAgent,
                "pkexec found no authentication agent or was not authorized (exit 127); run the \
                 line by hand",
            ),
            _ => Error::new(
                Code::FixFailed,
                format!(
                    "pkexec exited {status} and the line printed no marker: {}",
                    tail(&output)
                ),
            ),
        });
    }
    match &staged.report {
        Report::Fix(host) => {
            let req = AppliedRequest {
                check: None,
                output: Some(output.clone()),
            };
            let applied = fix::applied(ctx, host, &req)?;
            Ok(RootRun {
                ok: applied.failed.is_empty(),
                output,
                done: applied.done,
                failed: applied.failed,
            })
        }
        Report::Uninstall => Ok(RootRun {
            ok: shell::outcomes(&output, &staged.nonce, staged.items)
                .iter()
                .all(std::result::Result::is_ok),
            output,
            done: Vec::new(),
            failed: Vec::new(),
        }),
    }
}

/// `text` cut to [`OUTPUT_MAX`] bytes at a character boundary, its start
/// kept as the runner keeps it.
fn capped(mut text: String) -> String {
    if text.len() > OUTPUT_MAX {
        let mut end = OUTPUT_MAX;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// The last [`DETAIL_TAIL`] bytes of `text`, trimmed.
fn tail(text: &str) -> &str {
    let mut start = text.len().saturating_sub(DETAIL_TAIL);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].trim()
}

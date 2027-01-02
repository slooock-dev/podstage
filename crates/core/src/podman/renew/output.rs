//! The output of `podman build`: the progress lines in it, and what an
//! error keeps of it.

use std::collections::VecDeque;

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::podman::calls::failure;
use crate::run::{Cmd, Ctx, Outcome, Progress};

/// Lines of the build output an error carries, the last ones.
const TAIL_LINES: usize = 12;

/// How a line of the recipe's own scripts starts that tells the person what
/// went wrong (`arch-install.sh`); the error of a failed build starts with
/// the last one.
const SAID: &str = "podstage: ";

/// Characters kept of each of those lines. A podman error line fits; a
/// longer line is a step's command or a tool's log line, whose start says
/// what it is, and 12 lines this wide stay readable in a dialog.
const TAIL_WIDTH: usize = 200;

/// What a build's output leaves for an error.
#[derive(Default)]
pub(super) struct Output {
    steps: Steps,
    said: String,
    tail: VecDeque<String>,
}

impl Output {
    /// The end of a build: what the recipe said last and the last lines in
    /// the error of a failed one.
    pub(super) fn verdict(self, cmd: &Cmd, outcome: Outcome) -> Result<()> {
        match outcome {
            Outcome::Ran { status: 0, .. } => Ok(()),
            Outcome::Ran { status, .. } => {
                let tail: Vec<String> = self.tail.into();
                Err(Error::new(
                    Code::Internal,
                    format!(
                        "{}{} failed (exit {status}):\n{}",
                        self.said,
                        cmd.display(),
                        tail.join("\n")
                    ),
                ))
            }
            other => Err(failure(cmd, other)),
        }
    }

    /// Runs the build `cmd`: its progress lines go to `progress` while it
    /// runs, the rest is kept for [`Output::verdict`].
    pub(super) fn run(&mut self, ctx: &Ctx, cmd: &Cmd, progress: &dyn Progress) -> Outcome {
        ctx.run.run_lines(cmd, &mut |_, line| {
            let line = String::from_utf8_lossy(line);
            let line = line.trim_end();
            if line.trim().is_empty() {
                return;
            }
            let mut kept: String = line.chars().take(TAIL_WIDTH).collect();
            if kept.len() < line.len() {
                kept.push_str("...");
            }
            if let Some(text) = kept.strip_prefix(SAID) {
                self.said = format!("{text}\n");
            } else {
                if self.tail.len() == TAIL_LINES {
                    self.tail.pop_front();
                }
                self.tail.push_back(kept);
            }
            if let Some(step) = self.steps.feed(line) {
                progress.step(&step);
            }
        })
    }
}

/// Picks the progress lines out of the output of `podman build`, from
/// either stream: `STEP n/m: <text>`, and once a step was seen `-->
/// Using cache ...` (the step came from the cache) and `COMMIT ...` (the
/// image is written). A multi-stage build puts the stage, `[k/K] `, before
/// its step and commit lines; the progress line keeps it. After such a
/// step a `STEP` line without a stage is the output of a `RUN` command. A
/// line goes on trimmed, its white space runs after the stage collapsed to
/// one space, otherwise whole: a front end elides it to its width. Every
/// other line is no progress line.
#[derive(Default)]
pub(super) struct Steps {
    seen: bool,
    staged: bool,
}

impl Steps {
    pub(super) fn feed(&mut self, line: &str) -> Option<String> {
        let text = line.trim();
        let (stage, rest) = split_stage(text);
        if let Some(step) = step_line(rest) {
            if stage.is_empty() && self.staged {
                return None;
            }
            self.seen = true;
            self.staged = !stage.is_empty();
            return Some(format!("{stage}{step}"));
        }
        let cached = text
            .strip_prefix("-->")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .is_some_and(|rest| word_at(rest.trim_start(), "Using cache"));
        (self.seen && (cached || word_at(rest, "COMMIT")))
            .then(|| format!("{stage}{}", collapse(rest)))
    }
}

/// `text` as its stage prefix `[<digits>/<digits>] ` and the rest; the
/// prefix is empty when `text` starts with none.
fn split_stage(text: &str) -> (&str, &str) {
    let staged = text
        .strip_prefix('[')
        .and_then(|inner| inner.split_once("] "))
        .filter(|(count, _)| is_count(count));
    match staged {
        Some((_, rest)) => text.split_at(text.len() - rest.len()),
        None => ("", text),
    }
}

/// `<digits>/<digits>`.
fn is_count(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    text.split_once('/')
        .is_some_and(|(n, m)| digits(n) && digits(m))
}

/// `STEP <digits>/<digits>:<text>` as `STEP n/m: <text>`.
fn step_line(text: &str) -> Option<String> {
    let (count, rest) = text.strip_prefix("STEP ")?.split_once(':')?;
    if !is_count(count) {
        return None;
    }
    let rest = collapse(rest);
    Some(if rest.is_empty() {
        format!("STEP {count}:")
    } else {
        format!("STEP {count}: {rest}")
    })
}

/// `text` starts with the word(s) `word`, not with a longer word.
fn word_at(text: &str, word: &str) -> bool {
    text.strip_prefix(word)
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

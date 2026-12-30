//! The script of a [`FakeRun`]: calls expected in order, each with its
//! whole argv (program first; [`ANY`] matches any one argument) and the
//! outcome it answers.
//!
//! A scripted call answers its outcome as given: a `truncated` flag the
//! test set stays, and the text is cut on a character boundary at the
//! call's `max_output`, which sets the flag. Its lines go out uncut, the
//! standard output's first, while [`FakeRun::in_call`] reads true.
//!
//! The order is checked when a call is made, against the next step only:
//! a call that is not the next step and that no declaration answers fails
//! the test at once. A test that scripts every call keeps the order and
//! the count of calls; one that also declares answers lets those calls
//! come in between.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use podstage_core::run::{Cmd, Outcome, Stream};

use super::{Effect, FakeRun, Reply};
use crate::{fail, lock};

/// An argument of [`FakeRun::expect`] that matches any one argument.
pub const ANY: &str = "*";

pub(super) struct Step {
    argv: Vec<String>,
    reply: Reply,
}

impl Step {
    fn matches(&self, got: &[String]) -> bool {
        self.argv.len() == got.len() && self.argv.iter().zip(got).all(|(w, g)| w == ANY || w == g)
    }
}

/// The program exited with `status` and printed `out`.
pub fn ran(status: i32, out: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

/// The program exited with `status` and wrote `err` to standard error.
pub fn failed(status: i32, err: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: String::new(),
        err: err.to_owned(),
        truncated: false,
    }
}

fn argv(cmd: &Cmd) -> Vec<String> {
    std::iter::once(&cmd.program)
        .chain(&cmd.args)
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// The reply of the next step when `cmd` is that step; the step is used up.
pub(super) fn take(script: &mut VecDeque<Step>, cmd: &Cmd) -> Option<Reply> {
    if !script.front()?.matches(&argv(cmd)) {
        return None;
    }
    script.pop_front().map(|s| s.reply)
}

/// Why `cmd` failed while `next` was expected.
pub(super) fn off(cmd: &Cmd, next: &Step) -> String {
    format!("call {:?}, expected {:?}", argv(cmd), next.argv)
}

impl FakeRun {
    /// The next call is `argv` (program first; [`ANY`] matches any one
    /// argument) and answers `outcome`.
    pub fn expect(&self, argv: &[&str], outcome: Outcome) {
        self.push_step(argv, Reply::Step(outcome, None));
    }

    /// [`FakeRun::expect`], and `effect` runs on the call before it
    /// answers: what the program would leave on disk.
    pub fn expect_with(
        &self,
        argv: &[&str],
        outcome: Outcome,
        effect: impl Fn(&Cmd) + Send + Sync + 'static,
    ) {
        let effect: Effect = Arc::new(effect);
        self.push_step(argv, Reply::Step(outcome, Some(effect)));
    }

    /// Fails the test for an expected call that never came, then clears the
    /// record of [`FakeRun::calls`].
    pub fn finish(&self) {
        let mut state = lock(&self.state);
        let left: Vec<Vec<String>> = state.script.drain(..).map(|s| s.argv).collect();
        if !left.is_empty() {
            drop(state);
            fail(format!("expected calls never came: {left:?}"));
        }
        state.calls.clear();
    }

    /// True while a scripted call hands out its lines: a caller that sees
    /// this in its callback got the line before the call returned.
    pub fn in_call(&self) -> bool {
        self.in_call.load(Ordering::SeqCst)
    }

    fn push_step(&self, argv: &[&str], reply: Reply) {
        lock(&self.state).script.push_back(Step {
            argv: argv.iter().map(|a| (*a).to_owned()).collect(),
            reply,
        });
    }

    /// Answers a scripted call: the effect, the lines, then the outcome cut
    /// at the call's `max_output`.
    pub(super) fn step(
        &self,
        cmd: &Cmd,
        mut outcome: Outcome,
        effect: Option<&(dyn Fn(&Cmd) + Send + Sync)>,
        on_line: &mut dyn FnMut(Stream, &[u8]),
    ) -> Outcome {
        if let Some(effect) = effect {
            effect(cmd);
        }
        match &mut outcome {
            Outcome::Ran {
                out,
                err,
                truncated,
                ..
            } => {
                self.in_call.store(true, Ordering::SeqCst);
                for (stream, text) in [(Stream::Out, &*out), (Stream::Err, &*err)] {
                    for line in text.split_inclusive('\n') {
                        on_line(stream, line.strip_suffix('\n').unwrap_or(line).as_bytes());
                    }
                }
                self.in_call.store(false, Ordering::SeqCst);
                *truncated |= cut(out, cmd.max_output) | cut(err, cmd.max_output);
            }
            Outcome::NoAnswer => self.wait_out(cmd),
            Outcome::NotFound => {}
        }
        outcome
    }
}

/// Cuts `text` to at most `max` bytes, on a character boundary; true when
/// it cut.
fn cut(text: &mut String, max: usize) -> bool {
    if text.len() <= max {
        return false;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

//! A scripted [`Runner`] for the core's tests. Each expected call names its
//! program and arguments and the outcome to answer, in order; an argument
//! [`ANY`] matches any one argument. A call off the script fails the test
//! at once, [`FakeRunner::finish`] fails it for an expected call that never
//! came. Nothing is started. Every call is logged with its whole [`Cmd`]
//! (timeout included). A call through `run_lines` gets the lines of the
//! scripted stdout, then of the scripted stderr, before it returns; the
//! outcome then keeps at most `Cmd::max_output` bytes of each, as the real
//! runner does.

// Each test binary uses a part of this module.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use podstage_core::error::Result;
use podstage_core::paths::Paths;
use podstage_core::run::{Cmd, Ctx, Outcome, Runner, Stream};
use podstage_core::sys::{SystemClock, SystemProcs};

/// An expected argument that matches any one argument.
pub const ANY: &str = "*";

type Effect = Box<dyn Fn(&Cmd) + Send + Sync>;

struct Step {
    argv: Vec<String>,
    answer: Outcome,
    effect: Option<Effect>,
}

#[derive(Default)]
pub struct FakeRunner {
    steps: Mutex<VecDeque<Step>>,
    calls: Mutex<Vec<Cmd>>,
    in_call: AtomicBool,
}

impl FakeRunner {
    pub fn new() -> Arc<FakeRunner> {
        Arc::new(FakeRunner::default())
    }

    /// The next call is `argv` (program first) and answers `answer`.
    pub fn expect(&self, argv: &[&str], answer: Outcome) {
        self.push(argv, answer, None);
    }

    /// [`FakeRunner::expect`], and `effect` runs on the call before it
    /// answers: what the program would leave on disk.
    pub fn expect_with(
        &self,
        argv: &[&str],
        answer: Outcome,
        effect: impl Fn(&Cmd) + Send + Sync + 'static,
    ) {
        self.push(argv, answer, Some(Box::new(effect)));
    }

    /// True while a call hands out its lines: a caller that sees this in
    /// its callback got the line before the call returned.
    pub fn in_call(&self) -> bool {
        self.in_call.load(Ordering::SeqCst)
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<Cmd> {
        self.calls.lock().unwrap().clone()
    }

    /// Fails for expected calls that never came, then clears the log.
    pub fn finish(&self) {
        let left: Vec<Vec<String>> = self
            .steps
            .lock()
            .unwrap()
            .drain(..)
            .map(|s| s.argv)
            .collect();
        assert!(left.is_empty(), "expected calls never came: {left:?}");
        self.calls.lock().unwrap().clear();
    }

    fn push(&self, argv: &[&str], answer: Outcome, effect: Option<Effect>) {
        self.steps.lock().unwrap().push_back(Step {
            argv: argv.iter().map(|a| (*a).to_owned()).collect(),
            answer,
            effect,
        });
    }
}

impl Runner for FakeRunner {
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        let got: Vec<String> = std::iter::once(&cmd.program)
            .chain(&cmd.args)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        self.calls.lock().unwrap().push(cmd.clone());
        let step = self.steps.lock().unwrap().pop_front();
        let Some(step) = step else {
            panic!("unexpected call: {}", cmd.display());
        };
        let matches = step.argv.len() == got.len()
            && step.argv.iter().zip(&got).all(|(w, g)| w == ANY || w == g);
        assert!(matches, "call {got:?}, expected {:?}", step.argv);
        if let Some(effect) = &step.effect {
            effect(cmd);
        }
        let mut answer = step.answer;
        if let Outcome::Ran {
            out,
            err,
            truncated,
            ..
        } = &mut answer
        {
            self.in_call.store(true, Ordering::SeqCst);
            for (stream, text) in [(Stream::Out, &*out), (Stream::Err, &*err)] {
                for line in text.split_inclusive('\n') {
                    on_line(stream, line.strip_suffix('\n').unwrap_or(line).as_bytes());
                }
            }
            self.in_call.store(false, Ordering::SeqCst);
            *truncated |= cut(out, cmd.max_output) | cut(err, cmd.max_output);
        }
        answer
    }

    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32> {
        panic!("unexpected detached start: {}", cmd.display());
    }
}

/// Cuts `text` to at most `max` bytes (on a character boundary); true when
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

/// The program exited with `status` and printed `out`.
pub fn ran(status: i32, out: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

/// The program exited with `status` and wrote `err` to stderr.
pub fn failed(status: i32, err: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: String::new(),
        err: err.to_owned(),
        truncated: false,
    }
}

/// A context over `paths` that runs every program through `runner`.
pub fn ctx(paths: Paths, runner: &Arc<FakeRunner>) -> Ctx {
    Ctx {
        paths,
        run: runner.clone(),
        procs: Arc::new(SystemProcs::new()),
        clock: Arc::new(SystemClock),
    }
}

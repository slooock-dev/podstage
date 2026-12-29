//! A [`Runner`] that answers from a script and records every call.
//!
//! Declare what each program answers with [`FakeRun::on`]; a call nobody
//! declared fails the test with its argv. A declaration matches the
//! program and the leading arguments it names; when several match, the
//! longest argument prefix wins and the earlier declaration breaks a tie.
//! A declaration answers every matching call unless it is marked
//! [`Declare::once`]; a consumed one is skipped, so a list of `once`
//! declarations is a sequence of answers.
//!
//! `run` and `run_lines` share one resolve path: a call counts once in
//! [`FakeRun::calls`] whichever the code used, and an undeclared one fails
//! the same way. `run_lines` hands out the scripted lines before it returns
//! the outcome.
//!
//! Scripted output is kept as bytes per stream and decoded lossily only
//! when a call returns, as the real runner does, so a method that hands
//! out lines while a command runs reads the same bytes.

use std::ffi::OsString;
use std::sync::{Arc, Mutex};

use crate::fake_podman::PodmanFake;
use crate::world::FixedClock;
use crate::{fail, lock};
use podstage_core::error::{Error, Result};
use podstage_core::run::{Cmd, LINE_MAX, Outcome, Runner, Stream};
use podstage_proto::Code;

type Dynamic = Arc<dyn Fn(&Cmd) -> Outcome + Send + Sync>;

#[derive(Clone)]
enum Reply {
    Ran {
        status: i32,
        out: Vec<u8>,
        err: Vec<u8>,
        /// Lines in the order they are handed out, when the test gave one;
        /// else the lines of `out`, then those of `err`.
        order: Option<Vec<(Stream, Vec<u8>)>>,
    },
    NoAnswer,
    NotFound,
    Spawned(u32),
    Dynamic(Dynamic),
}

struct Rule {
    program: OsString,
    prefix: Vec<OsString>,
    reply: Reply,
    once: bool,
    used: bool,
}

#[derive(Default)]
pub(crate) struct State {
    rules: Vec<Rule>,
    calls: Vec<Cmd>,
    pub(crate) undeclared: Vec<String>,
}

#[derive(Default)]
pub struct FakeRun {
    pub(crate) state: Arc<Mutex<State>>,
    clock: Mutex<Option<Arc<FixedClock>>>,
    podman: Mutex<Option<PodmanFake>>,
}

impl FakeRun {
    pub fn new() -> FakeRun {
        FakeRun::default()
    }

    /// Starts a declaration for `program` called with `args_prefix` as its
    /// first arguments (none: every call of the program).
    pub fn on<S: Into<OsString>>(
        &self,
        program: impl Into<OsString>,
        args_prefix: impl IntoIterator<Item = S>,
    ) -> Declare<'_> {
        Declare {
            run: self,
            program: program.into(),
            prefix: args_prefix.into_iter().map(Into::into).collect(),
            once: false,
        }
    }

    /// The podman preset of this runner: a table of containers and images
    /// that answers the command lines of `podman::{calls, image, prune}`
    /// (see [`crate::fake_podman`]). Every call gives the same table; the
    /// first call registers the preset's declarations, which follow the
    /// usual rules: a test's own, longer declaration wins, an equal one
    /// made earlier wins.
    pub fn podman(&self) -> PodmanFake {
        lock(&self.podman)
            .get_or_insert_with(|| PodmanFake::install(self))
            .clone()
    }

    /// Registers a call-shaped answer from the preset: `prefix` of the
    /// `podman` command line goes to `f`.
    pub(crate) fn dynamic(
        &self,
        prefix: &[&str],
        f: impl Fn(&Cmd) -> Outcome + Send + Sync + 'static,
    ) {
        self.on("podman", prefix.iter().copied()).answer_with(f);
    }

    /// A call that answers `NoAnswer` moves this clock by the call's
    /// timeout, as a real timeout takes that long. [`World`](crate::World)
    /// sets it.
    pub fn set_clock(&self, clock: Arc<FixedClock>) {
        *lock(&self.clock) = Some(clock);
    }

    /// The calls nobody declared, and the calls that met a declaration of
    /// the other kind (a run declared as a detached start, or the reverse),
    /// as argv lines, in order. A call off the
    /// test thread fails only its own thread, so the drop of the
    /// [`World`](crate::World) checks this list too.
    pub fn undeclared(&self) -> Vec<String> {
        lock(&self.state).undeclared.clone()
    }

    /// Fails the test now when an undeclared call was made, on any thread.
    pub fn assert_no_undeclared(&self) {
        let calls = self.undeclared();
        if !calls.is_empty() {
            fail(format!("undeclared calls: {}", calls.join("; ")));
        }
    }

    /// Every call so far, in order, `run` and `spawn_detached` alike.
    pub fn calls(&self) -> Vec<Cmd> {
        lock(&self.state).calls.clone()
    }

    fn wait_out(&self, cmd: &Cmd) {
        if let Some(clock) = lock(&self.clock).as_ref() {
            clock.advance(cmd.timeout);
        }
    }

    fn resolve(&self, cmd: &Cmd, how: &str) -> Reply {
        let mut state = lock(&self.state);
        state.calls.push(cmd.clone());
        let best = state
            .rules
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                !(r.once && r.used) && r.program == cmd.program && cmd.args.starts_with(&r.prefix)
            })
            // Longest prefix first; `min_by_key` keeps the earliest of equals.
            .min_by_key(|(i, r)| (usize::MAX - r.prefix.len(), *i))
            .map(|(i, _)| i);
        let Some(i) = best else {
            let message = format!("undeclared call ({how}): {}", cmd.display());
            state.undeclared.push(cmd.display());
            drop(state);
            fail(message);
        };
        state.rules[i].used = true;
        state.rules[i].reply.clone()
    }
}

/// The lines the real runner would hand out for `bytes` of one stream: no
/// break, a CR of CR LF stays, a last line without a break goes out, a line
/// longer than [`LINE_MAX`] goes out cut once and its rest is dropped.
fn split_lines(stream: Stream, bytes: &[u8]) -> Vec<(Stream, Vec<u8>)> {
    let mut lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
    // What follows the last break is a line only when it holds something.
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
        .into_iter()
        .map(|l| (stream, l[..l.len().min(LINE_MAX)].to_vec()))
        .collect()
}

fn text(bytes: Vec<u8>, cap: usize) -> (String, bool) {
    let (bytes, cut) = keep(bytes, cap);
    (String::from_utf8_lossy(&bytes).into_owned(), cut)
}

/// The outcome for scripted bytes, cut at the caller's cap like `run`.
fn ran(cmd: &Cmd, status: i32, out: Vec<u8>, err: Vec<u8>) -> Outcome {
    let (out, cut_out) = text(out, cmd.max_output);
    let (err, cut_err) = text(err, cmd.max_output);
    Outcome::Ran {
        status,
        out,
        err,
        truncated: cut_out || cut_err,
    }
}

impl FakeRun {
    /// Records a call that met a declaration of the other kind, so the drop
    /// of the world fails even when the panic ended a thread nobody joins.
    fn mismatch(&self, cmd: &Cmd, message: &str) -> ! {
        lock(&self.state)
            .undeclared
            .push(format!("{} ({message})", cmd.display()));
        fail(format!("{message}: {}", cmd.display()))
    }
}

impl Runner for FakeRun {
    /// The scripted standard output goes out line by line, then the
    /// standard error (or the order the declaration gave), then the outcome
    /// as `run` gives it. A `NoAnswer` hands out no line. `run` is this with
    /// no callback, so a call is recorded once whichever method made it.
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        match self.resolve(cmd, "run") {
            Reply::Ran {
                status,
                out,
                err,
                order,
            } => {
                let lines = order.unwrap_or_else(|| {
                    let mut l = split_lines(Stream::Out, &out);
                    l.extend(split_lines(Stream::Err, &err));
                    l
                });
                for (stream, line) in &lines {
                    on_line(*stream, line);
                }
                ran(cmd, status, out, err)
            }
            Reply::NoAnswer => {
                self.wait_out(cmd);
                Outcome::NoAnswer
            }
            Reply::NotFound => Outcome::NotFound,
            Reply::Dynamic(f) => match f(cmd) {
                Outcome::Ran {
                    status, out, err, ..
                } => {
                    for (stream, line) in split_lines(Stream::Out, out.as_bytes())
                        .into_iter()
                        .chain(split_lines(Stream::Err, err.as_bytes()))
                    {
                        on_line(stream, &line);
                    }
                    ran(cmd, status, out.into_bytes(), err.into_bytes())
                }
                Outcome::NoAnswer => {
                    self.wait_out(cmd);
                    Outcome::NoAnswer
                }
                Outcome::NotFound => Outcome::NotFound,
            },
            Reply::Spawned(_) => self.mismatch(cmd, "declared as a detached start but run"),
        }
    }

    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32> {
        match self.resolve(cmd, "spawn_detached") {
            Reply::Spawned(pid) => Ok(pid),
            Reply::NotFound => Err(Error::new(
                Code::NotFound,
                format!("{} is not installed", cmd.program.to_string_lossy()),
            )
            .with("program", cmd.program.to_string_lossy().into_owned())),
            Reply::NoAnswer => Err(Error::new(
                Code::Internal,
                format!("cannot start {}", cmd.display()),
            )),
            Reply::Ran { .. } | Reply::Dynamic(_) => {
                self.mismatch(cmd, "declared as a run but started detached")
            }
        }
    }
}

/// At most `cap` bytes of `bytes`, and whether the rest was cut.
fn keep(mut bytes: Vec<u8>, cap: usize) -> (Vec<u8>, bool) {
    let cut = bytes.len() > cap;
    bytes.truncate(cap);
    (bytes, cut)
}

/// One declaration in the making; a method that gives the answer registers
/// it.
#[must_use = "a declaration answers nothing until `answer` or a sibling is called"]
pub struct Declare<'a> {
    run: &'a FakeRun,
    program: OsString,
    prefix: Vec<OsString>,
    once: bool,
}

impl Declare<'_> {
    /// The declaration answers one call, then is skipped.
    pub fn once(mut self) -> Self {
        self.once = true;
        self
    }

    fn register(self, reply: Reply) {
        lock(&self.run.state).rules.push(Rule {
            program: self.program,
            prefix: self.prefix,
            reply,
            once: self.once,
            used: false,
        });
    }

    /// Answers with `outcome`; the text of a `Ran` is kept as bytes.
    pub fn answer(self, outcome: Outcome) {
        let reply = match outcome {
            Outcome::Ran {
                status, out, err, ..
            } => Reply::Ran {
                status,
                out: out.into_bytes(),
                err: err.into_bytes(),
                order: None,
            },
            Outcome::NoAnswer => Reply::NoAnswer,
            Outcome::NotFound => Reply::NotFound,
        };
        self.register(reply);
    }

    /// Exit status 0 with `stdout`.
    pub fn ok(self, stdout: &str) {
        self.ran(0, stdout, "");
    }

    pub fn ran(self, status: i32, stdout: &str, stderr: &str) {
        self.ran_bytes(status, stdout.as_bytes(), stderr.as_bytes());
    }

    /// For output that is no UTF-8.
    pub fn ran_bytes(self, status: i32, stdout: impl Into<Vec<u8>>, stderr: impl Into<Vec<u8>>) {
        self.register(Reply::Ran {
            status,
            out: stdout.into(),
            err: stderr.into(),
            order: None,
        });
    }

    /// Exit status `status` with lines handed out in the given order across
    /// both streams. Standard output and error hold the lines of their
    /// stream, each followed by a break, so the outcome keeps what the
    /// lines say.
    pub fn interleaved(self, status: i32, lines: &[(Stream, &str)]) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        for (stream, line) in lines {
            let buf = if *stream == Stream::Out {
                &mut out
            } else {
                &mut err
            };
            buf.extend_from_slice(line.as_bytes());
            buf.push(b'\n');
        }
        let order = lines
            .iter()
            .map(|(s, l)| (*s, l.as_bytes().to_vec()))
            .collect();
        self.register(Reply::Ran {
            status,
            out,
            err,
            order: Some(order),
        });
    }

    /// The program does not answer in time.
    pub fn no_answer(self) {
        self.register(Reply::NoAnswer);
    }

    /// The program does not exist.
    pub fn not_found(self) {
        self.register(Reply::NotFound);
    }

    /// For `spawn_detached`: the start succeeds with this pid.
    pub fn spawns(self, pid: u32) {
        self.register(Reply::Spawned(pid));
    }

    /// Answers each `run` from the call itself.
    pub fn answer_with(self, f: impl Fn(&Cmd) -> Outcome + Send + Sync + 'static) {
        self.register(Reply::Dynamic(Arc::new(f)));
    }
}

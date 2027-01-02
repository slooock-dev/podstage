//! External programs and the context every core call runs in.
//!
//! Every external program goes through a [`Runner`], so a test answers in
//! its place. A run ends in one of three outcomes: the program ran (with
//! its status), it did not answer in time, or it does not exist. "No
//! answer" is never "gone": read as gone, it kills the helpers of a
//! running session without a message (R-RUN-05).

use std::ffi::OsString;
use std::io;
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use podstage_proto::DeviceId;

use crate::error::Result;
use crate::paths::Paths;
use crate::sys::{Clock, Procs, SystemClock, SystemProcs};

mod system;

/// What a [`Cmd`] waits for when its caller sets nothing else.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// What a [`Cmd`] keeps of each output stream when its caller sets
/// nothing else.
pub const DEFAULT_MAX_OUTPUT: usize = 8 * 1024 * 1024;

/// Longest single sleep of the output loop: a deadline is missed by at
/// most this much.
const SLICE: Duration = Duration::from_millis(50);

/// Bytes read from one stream per turn of the output loop. One read per
/// turn keeps the deadline check in reach of a writer faster than the
/// reader: a loop that reads until the pipe runs empty never ends then.
const CHUNK: usize = 64 * 1024;

/// Longest line [`Runner::run_lines`] hands out. A longer line goes out
/// cut to this length, once; its rest up to the break is dropped, so a
/// program that never writes a break cannot grow the line buffer.
pub const LINE_MAX: usize = 64 * 1024;

/// What a stopped program of [`Runner::run_foreground`] gets between
/// SIGTERM and SIGKILL.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

/// One external program run. Without `stdin` the program reads an empty
/// input, never the caller's terminal. `env` is added to the inherited
/// environment, in order (a later entry of a key wins), after the keys of
/// `env_remove` were taken out of it. `cwd` is the program's working
/// folder, the caller's when None. `max_output` bounds what is kept of
/// stdout and of stderr, each; the rest is read and dropped, so the program
/// does not block.
#[derive(Clone, PartialEq, Eq)]
pub struct Cmd {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub env_remove: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub timeout: Duration,
    pub stdin: Option<Vec<u8>>,
    pub max_output: usize,
    /// Indexes into `args` of the arguments that carry a secret (a ticket
    /// in a URL): [`Cmd::display`] prints `..` for them, so no log line or
    /// error detail built from it holds the secret.
    pub secret: Vec<usize>,
}

impl Cmd {
    /// A run of `program` with no arguments, [`DEFAULT_TIMEOUT`] and
    /// [`DEFAULT_MAX_OUTPUT`].
    pub fn new(program: impl Into<OsString>) -> Cmd {
        Cmd {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            env_remove: Vec::new(),
            cwd: None,
            timeout: DEFAULT_TIMEOUT,
            stdin: None,
            max_output: DEFAULT_MAX_OUTPUT,
            secret: Vec::new(),
        }
    }

    /// An argument that [`Cmd::display`] never prints.
    pub fn secret_arg(mut self, arg: impl Into<OsString>) -> Cmd {
        self.secret.push(self.args.len());
        self.args.push(arg.into());
        self
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Cmd {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Cmd
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Cmd {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Takes `key` out of the inherited environment; an `env` entry of
    /// the same key still sets it.
    pub fn env_remove(mut self, key: impl Into<OsString>) -> Cmd {
        self.env_remove.push(key.into());
        self
    }

    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Cmd {
        self.cwd = Some(dir.into());
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Cmd {
        self.timeout = timeout;
        self
    }

    pub fn stdin(mut self, bytes: impl Into<Vec<u8>>) -> Cmd {
        self.stdin = Some(bytes.into());
        self
    }

    pub fn max_output(mut self, bytes: usize) -> Cmd {
        self.max_output = bytes;
        self
    }

    /// Program and arguments as one line, for logs and error details; a
    /// secret argument prints as `..`.
    pub fn display(&self) -> String {
        let args = self.args.iter().enumerate().map(|(i, a)| {
            if self.secret.contains(&i) {
                "..".into()
            } else {
                a.to_string_lossy()
            }
        });
        std::iter::once(self.program.to_string_lossy())
            .chain(args)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Prints a secret argument as `..`, like [`Cmd::display`].
impl std::fmt::Debug for Cmd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let args: Vec<String> = self
            .args
            .iter()
            .enumerate()
            .map(|(i, a)| {
                if self.secret.contains(&i) {
                    "..".to_owned()
                } else {
                    a.to_string_lossy().into_owned()
                }
            })
            .collect();
        f.debug_struct("Cmd")
            .field("program", &self.program)
            .field("args", &args)
            .field("env", &self.env)
            .field("env_remove", &self.env_remove)
            .field("cwd", &self.cwd)
            .field("timeout", &self.timeout)
            .field("stdin", &self.stdin.as_ref().map(Vec::len))
            .field("max_output", &self.max_output)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The program exited. `status` is its exit code, `128 + n` when
    /// signal `n` ended it. Output decoded lossily as UTF-8. `truncated`:
    /// stdout or stderr passed [`Cmd::max_output`] and was cut there.
    Ran {
        status: i32,
        out: String,
        err: String,
        truncated: bool,
    },
    /// The timeout passed first, or the program could not be started for
    /// another reason than its absence. Its process group was killed.
    NoAnswer,
    /// The program does not exist.
    NotFound,
}

/// Which output stream of a program a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

/// How a [`Runner::run_attached`] run ended.
#[derive(Debug)]
pub enum Attached {
    /// The program ended with this exit code, `128 + n` when signal `n`
    /// ended it.
    Exited(i32),
    /// The program could not be started; the error as the start reported
    /// it (`NotFound`, `PermissionDenied`, ...).
    NotStarted(io::Error),
    /// The program started, and waiting for its end failed.
    Unwaited(io::Error),
}

pub trait Runner: Send + Sync {
    /// Runs `cmd` to its exit or its timeout: [`Runner::run_lines`] with a
    /// callback that does nothing.
    fn run(&self, cmd: &Cmd) -> Outcome {
        self.run_lines(cmd, &mut |_, _| {})
    }

    /// [`Runner::run`], and each complete output line goes to `on_line` as
    /// it arrives: its bytes without the break, tagged with its stream. A
    /// last line without a break goes out at the end of its stream; a line
    /// longer than [`LINE_MAX`] goes out cut to it, once. Lines past
    /// [`Cmd::max_output`] still go out; what the outcome keeps, and
    /// `truncated`, are the same as for `run`. On a timeout a line without
    /// its break does not go out.
    ///
    /// A line of CR LF output keeps its trailing `\r`.
    ///
    /// `on_line` is called on the calling thread and never after the
    /// return. It must return quickly: the output loop and the deadline
    /// check wait for it, so while it runs the deadline is not checked and
    /// the program is not killed, and the program blocks once its pipe is
    /// full.
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome;

    /// [`Runner::run`], and a start the kernel refused is its error, not
    /// `NotFound` or `NoAnswer`: for a caller that must tell a busy
    /// executable (`ExecutableFileBusy`, ETXTBSY: a write descriptor of it
    /// is open, as in a child another thread forked before its exec) from
    /// one that does not run. `run` folds both into `NoAnswer`. A runner
    /// that cannot tell answers `run`'s outcome.
    fn run_started(&self, cmd: &Cmd) -> io::Result<Outcome> {
        Ok(self.run(cmd))
    }

    /// Runs a long-lived program in front of the caller until it ends or
    /// `stop` turns true: each stdout line goes to `on_line` as it comes
    /// (cut to [`LINE_MAX`]), stderr is the caller's, there is no input and
    /// `timeout` and `max_output` are not used. On `stop` the program's
    /// whole process group gets SIGTERM, and SIGKILL after [`STOP_GRACE`]:
    /// without the group a helper of the program outlives the stop. The
    /// outcome holds the exit status and no output. A runner that only
    /// answers from a script starts nothing: the default is `NoAnswer`.
    fn run_foreground(
        &self,
        cmd: &Cmd,
        stop: &AtomicBool,
        on_line: &mut dyn FnMut(&[u8]),
    ) -> Outcome {
        let _ = (stop, on_line);
        log::warn!("this runner starts nothing in front: {}", cmd.display());
        Outcome::NoAnswer
    }

    /// Starts `cmd` in a session of its own with no input and output, and
    /// returns its pid; it outlives the caller. `stdin` and `timeout` are
    /// not used.
    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32>;

    /// Runs `cmd` attached to the caller and waits for its end, however
    /// long it takes: it reads and writes the caller's stdin, stdout and
    /// stderr, stays in the caller's process group (a signal to the group
    /// reaches it), and holds no descriptor of the caller but those three
    /// and `keep`. `stdin`, `timeout` and `max_output` are not used. The
    /// in-session runner starts its game this way. A runner that only
    /// answers from a script starts nothing: the default refuses.
    fn run_attached(&self, cmd: &Cmd, keep: Option<BorrowedFd<'_>>) -> Attached {
        let _ = keep;
        Attached::NotStarted(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("this runner starts nothing attached: {}", cmd.display()),
        ))
    }
}

pub use self::system::SystemRunner;

/// Everything a core call needs from outside: where files are, how to run
/// programs, how to see processes, what time it is.
#[derive(Clone)]
pub struct Ctx {
    pub paths: Paths,
    pub run: Arc<dyn Runner>,
    pub procs: Arc<dyn Procs>,
    pub clock: Arc<dyn Clock>,
}

impl Ctx {
    /// The context of a real process: [`SystemRunner`], `/proc`, the
    /// system clock.
    pub fn system(paths: Paths) -> Ctx {
        Ctx {
            paths,
            run: Arc::new(SystemRunner),
            procs: Arc::new(SystemProcs::new()),
            clock: Arc::new(SystemClock),
        }
    }

    /// The wall clock of [`Ctx::clock`] in whole Unix seconds; 0 before
    /// 1970.
    pub fn unix_secs(&self) -> u64 {
        crate::sys::unix_secs(self.clock.now())
    }
}

/// Who asks. `Local`: the CLI or the unix socket, which only the user
/// reaches. `Device`: a signed-in device over TCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    Local,
    Device(DeviceId),
}

/// Progress lines of a long call; a job shows them, the CLI prints them.
pub trait Progress {
    fn step(&self, line: &str);
}

/// For a call whose progress nobody reads.
pub struct Silent;

impl Progress for Silent {
    fn step(&self, _line: &str) {}
}

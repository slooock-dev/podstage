//! [`SystemRunner`]: real processes, each in a process group of its own,
//! read without blocking past the deadline and killed as a group on it.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use podstage_proto::Code;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};

use super::{Attached, CHUNK, Cmd, LINE_MAX, Outcome, Runner, SLICE, STOP_GRACE, Stream};
use crate::error::{Error, Result};
use crate::sys::{self, OwnChild};

/// The [`Runner`] that starts real processes.
pub struct SystemRunner;

/// [`Runner::run_lines`] with the start's error as it came.
fn lines(cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> io::Result<Outcome> {
    let mut command = command(cmd);
    command
        .stdin(if cmd.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let (mut child, own) = sys::spawn_own(&mut command)?;
    // A timeout too long to represent is no deadline.
    let deadline = Instant::now().checked_add(cmd.timeout);
    let input = cmd.stdin.as_deref().unwrap_or_default();
    let result = collect(&mut child, input, cmd.max_output, deadline, on_line)
        .and_then(|(out, err)| Some((wait_until(&mut child, deadline)?, out, err)));
    Ok(match result {
        Some((status, out, err)) => Outcome::Ran {
            status: exit_code(status),
            truncated: out.cut || err.cut,
            out: lossy(out.buf),
            err: lossy(err.buf),
        },
        None => {
            log::warn!("{} gave no answer within {:?}", cmd.display(), cmd.timeout);
            kill_group(child, own);
            Outcome::NoAnswer
        }
    })
}

impl Runner for SystemRunner {
    /// The child runs in a process group of its own; on the timeout the
    /// whole group is killed, so a helper it started does not linger. The
    /// timeout covers both the exit and the end of output: a program that
    /// exits while a child of it holds the output open is no answer.
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        match lines(cmd, on_line) {
            Ok(outcome) => outcome,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Outcome::NotFound,
            Err(e) => {
                log::warn!("cannot start {}: {e}", cmd.display());
                Outcome::NoAnswer
            }
        }
    }

    fn run_started(&self, cmd: &Cmd) -> io::Result<Outcome> {
        lines(cmd, &mut |_, _| {})
    }

    fn run_foreground(
        &self,
        cmd: &Cmd,
        stop: &AtomicBool,
        on_line: &mut dyn FnMut(&[u8]),
    ) -> Outcome {
        let mut command = command(cmd);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .process_group(0);
        let (mut child, own) = match sys::spawn_own(&mut command) {
            Ok(spawned) => spawned,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Outcome::NotFound,
            Err(e) => {
                log::warn!("cannot start {}: {e}", cmd.display());
                return Outcome::NoAnswer;
            }
        };
        match follow(&mut child, stop, on_line) {
            Some(status) => Outcome::Ran {
                status: exit_code(status),
                out: String::new(),
                err: String::new(),
                truncated: false,
            },
            None => {
                kill_group(child, own);
                Outcome::NoAnswer
            }
        }
    }

    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32> {
        let mut command = command(cmd);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        sys::detach_session(&mut command);
        let (mut child, own) = match sys::spawn_own(&mut command) {
            Ok(spawned) => spawned,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(Error::new(
                    Code::NotFound,
                    format!("{} is not installed", cmd.program.to_string_lossy()),
                )
                .with("program", cmd.program.to_string_lossy().into_owned()));
            }
            Err(e) => {
                return Err(Error::new(
                    Code::Internal,
                    format!("cannot start {}: {e}", cmd.display()),
                ));
            }
        };
        let pid = child.id();
        // Reaps the child when it ends: a long-running service would
        // otherwise collect a zombie per detached start.
        let reaper = thread::Builder::new()
            .name("podstage-reap".into())
            .spawn(move || {
                let _own = own;
                child.wait()
            });
        if let Err(e) = reaper {
            log::warn!("pid {pid} is not reaped: {e}");
        }
        Ok(pid)
    }

    fn run_attached(&self, cmd: &Cmd, keep: Option<BorrowedFd<'_>>) -> Attached {
        let mut command = command(cmd);
        sys::inherit_only(&mut command, keep.map(|fd| fd.as_raw_fd()));
        let (mut child, _own) = match sys::spawn_own(&mut command) {
            Ok(spawned) => spawned,
            Err(e) => return Attached::NotStarted(e),
        };
        match child.wait() {
            Ok(status) => Attached::Exited(exit_code(status)),
            Err(e) => Attached::Unwaited(e),
        }
    }
}

/// Reads `child`'s stdout into `on_line` until it ended and the child
/// exited, ending the child's group once `stop` is set. After the exit,
/// output a surviving helper holds open is read for one second at most. A
/// group id is not reused while a member lives. None when the pipe or the
/// wait fails.
fn follow(
    child: &mut Child,
    stop: &AtomicBool,
    on_line: &mut dyn FnMut(&[u8]),
) -> Option<ExitStatus> {
    let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw)?;
    let mut out = child.stdout.take().map(|p| File::from(OwnedFd::from(p)));
    if let Some(f) = &out {
        rustix::io::ioctl_fionbio(f, true).ok()?;
    }
    let mut drain = Drain {
        kept: Kept::new(0),
        lines: Splitter::new(Stream::Out),
    };
    let mut chunk = vec![0u8; CHUNK];
    let mut line = |_: Stream, bytes: &[u8]| on_line(bytes);
    let (mut asked, mut killed, mut exited) =
        (None::<Instant>, false, None::<(ExitStatus, Instant)>);
    loop {
        if stop.load(Ordering::Acquire) && asked.is_none() && exited.is_none() {
            let _ = kill_process_group(pid, Signal::TERM);
            asked = Some(Instant::now());
        }
        if !killed && asked.is_some_and(|at| at.elapsed() >= STOP_GRACE) {
            let _ = kill_process_group(pid, Signal::KILL);
            killed = true;
        }
        if out.is_some() {
            match wait_ready(&out, &None, &None, SLICE) {
                Ok(ready) => {
                    if ready[0] && read_once(out.as_ref(), &mut chunk, &mut drain, &mut line) {
                        out = None;
                    }
                }
                Err(Errno::INTR) => {}
                Err(e) => {
                    log::warn!("poll on a child's output failed: {e}");
                    return None;
                }
            }
        } else {
            thread::sleep(Duration::from_millis(10));
        }
        if exited.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    // A stopped program's helpers go with it.
                    if asked.is_some() {
                        let _ = kill_process_group(pid, Signal::KILL);
                    }
                    exited = Some((status, Instant::now()));
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!("cannot wait for pid {}: {e}", child.id());
                    return None;
                }
            }
        }
        if let Some((status, at)) = exited
            && (out.is_none() || at.elapsed() >= Duration::from_secs(1))
        {
            drain.lines.finish(&mut line);
            return Some(status);
        }
    }
}

/// The `Command` of `cmd`: program, arguments, environment and folder.
fn command(cmd: &Cmd) -> Command {
    let mut command = Command::new(&cmd.program);
    command.args(&cmd.args);
    for key in &cmd.env_remove {
        command.env_remove(key);
    }
    command.envs(cmd.env.iter().map(|(k, v)| (k, v)));
    if let Some(dir) = &cmd.cwd {
        command.current_dir(dir);
    }
    command
}

/// What is kept of one output stream: at most `cap` bytes, `cut` once
/// more arrived.
struct Kept {
    buf: Vec<u8>,
    cap: usize,
    cut: bool,
}

impl Kept {
    fn new(cap: usize) -> Kept {
        Kept {
            buf: Vec::new(),
            cap,
            cut: false,
        }
    }

    fn keep(&mut self, bytes: &[u8]) {
        let room = self.cap.saturating_sub(self.buf.len());
        if bytes.len() > room {
            self.cut = true;
        }
        self.buf.extend_from_slice(&bytes[..bytes.len().min(room)]);
    }
}

/// Cuts one output stream into the lines [`Runner::run_lines`] hands out.
struct Splitter {
    stream: Stream,
    line: Vec<u8>,
    /// The current line passed [`LINE_MAX`] and went out cut: the rest up
    /// to its break is dropped.
    cut: bool,
}

impl Splitter {
    fn new(stream: Stream) -> Splitter {
        Splitter {
            stream,
            line: Vec::new(),
            cut: false,
        }
    }

    fn feed(&mut self, mut bytes: &[u8], on_line: &mut dyn FnMut(Stream, &[u8])) {
        while let Some(i) = bytes.iter().position(|&b| b == b'\n') {
            self.add(&bytes[..i], on_line);
            if !self.cut {
                on_line(self.stream, &self.line);
            }
            self.line.clear();
            self.cut = false;
            bytes = &bytes[i + 1..];
        }
        self.add(bytes, on_line);
    }

    /// Bytes of the current line, without a break.
    fn add(&mut self, piece: &[u8], on_line: &mut dyn FnMut(Stream, &[u8])) {
        if self.cut {
            return;
        }
        let room = LINE_MAX.saturating_sub(self.line.len());
        if piece.len() > room {
            self.line.extend_from_slice(&piece[..room]);
            on_line(self.stream, &self.line);
            self.line.clear();
            self.cut = true;
        } else {
            self.line.extend_from_slice(piece);
        }
    }

    /// The end of the stream: a last line without a break goes out.
    fn finish(&mut self, on_line: &mut dyn FnMut(Stream, &[u8])) {
        if !self.cut && !self.line.is_empty() {
            on_line(self.stream, &self.line);
        }
        self.line.clear();
        self.cut = false;
    }
}

/// What the output loop does with one stream: keep it, cut it into lines.
struct Drain {
    kept: Kept,
    lines: Splitter,
}

/// Time left until `deadline`, at most [`SLICE`]; None once it passed.
fn slice_until(deadline: Option<Instant>) -> Option<Duration> {
    match deadline {
        None => Some(SLICE),
        Some(d) => {
            let now = Instant::now();
            (now < d).then(|| (d - now).min(SLICE))
        }
    }
}

/// Feeds `input` and reads both outputs until both end, keeping at most
/// `cap` bytes of each and handing their lines to `on_line`. None when the
/// deadline passes first or the pipes fail.
fn collect(
    child: &mut Child,
    input: &[u8],
    cap: usize,
    deadline: Option<Instant>,
    on_line: &mut dyn FnMut(Stream, &[u8]),
) -> Option<(Kept, Kept)> {
    let mut out = child.stdout.take().map(|p| File::from(OwnedFd::from(p)));
    let mut err = child.stderr.take().map(|p| File::from(OwnedFd::from(p)));
    // Closed at once when there is nothing to write: the program sees EOF.
    let mut stdin = child
        .stdin
        .take()
        .filter(|_| !input.is_empty())
        .map(|p| File::from(OwnedFd::from(p)));
    for f in [&out, &err, &stdin].into_iter().flatten() {
        rustix::io::ioctl_fionbio(f, true).ok()?;
    }
    let mut out_drain = Drain {
        kept: Kept::new(cap),
        lines: Splitter::new(Stream::Out),
    };
    let mut err_drain = Drain {
        kept: Kept::new(cap),
        lines: Splitter::new(Stream::Err),
    };
    let mut chunk = vec![0u8; CHUNK];
    let mut written = 0;
    while out.is_some() || err.is_some() || stdin.is_some() {
        let slice = slice_until(deadline)?;
        let ready = match wait_ready(&out, &err, &stdin, slice) {
            Ok(ready) => ready,
            Err(Errno::INTR) => continue,
            Err(e) => {
                log::warn!("poll on a child's pipes failed: {e}");
                return None;
            }
        };
        if ready[0] && read_once(out.as_ref(), &mut chunk, &mut out_drain, on_line) {
            out = None;
        }
        if ready[1] && read_once(err.as_ref(), &mut chunk, &mut err_drain, on_line) {
            err = None;
        }
        if ready[2]
            && let Some(mut f) = stdin.as_ref()
        {
            match f.write(&input[written..]) {
                Ok(n) => written += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                // The program closed its input (EPIPE): it read what it wanted.
                Err(_) => written = input.len(),
            }
            if written == input.len() {
                stdin = None;
            }
        }
    }
    Some((out_drain.kept, err_drain.kept))
}

/// Which of stdout, stderr and stdin have something to read, room to
/// write, or ended, after at most `slice`.
fn wait_ready(
    out: &Option<File>,
    err: &Option<File>,
    stdin: &Option<File>,
    slice: Duration,
) -> std::result::Result<[bool; 3], Errno> {
    let mut fds = Vec::with_capacity(3);
    let mut which = Vec::with_capacity(3);
    for (i, (f, flags)) in [
        (out, PollFlags::IN),
        (err, PollFlags::IN),
        (stdin, PollFlags::OUT),
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(f) = f {
            fds.push(PollFd::new(f, flags));
            which.push(i);
        }
    }
    let timeout = Timespec {
        tv_sec: slice.as_secs() as _,
        tv_nsec: slice.subsec_nanos() as _,
    };
    poll(&mut fds, Some(&timeout))?;
    let mut ready = [false; 3];
    for (fd, i) in fds.iter().zip(which) {
        ready[i] = !fd.revents().is_empty();
    }
    Ok(ready)
}

/// One read of at most `chunk.len()` bytes into `drain`, then back to the
/// loop and its deadline check. True at the end of the stream (or on a
/// read error, which ends it too); the last line without a break goes out
/// then.
fn read_once(
    f: Option<&File>,
    chunk: &mut [u8],
    drain: &mut Drain,
    on_line: &mut dyn FnMut(Stream, &[u8]),
) -> bool {
    let Some(mut f) = f else { return true };
    let ended = match f.read(chunk) {
        Ok(0) => true,
        Ok(n) => {
            drain.kept.keep(&chunk[..n]);
            drain.lines.feed(&chunk[..n], on_line);
            false
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            false
        }
        Err(_) => true,
    };
    if ended {
        drain.lines.finish(on_line);
    }
    ended
}

fn wait_until(child: &mut Child, deadline: Option<Instant>) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(e) => {
                log::warn!("cannot wait for pid {}: {e}", child.id());
                return None;
            }
        }
        let slice = slice_until(deadline)?;
        thread::sleep(slice.min(Duration::from_millis(10)));
    }
}

/// Kills the process group of `child` and the child itself (it may have
/// left its group), then reaps it. A child that does not die within a
/// second (uninterruptible sleep) is reaped by a thread later.
fn kill_group(mut child: Child, own: OwnChild) {
    if let Some(pid) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
    let _ = child.kill();
    for _ in 0..100 {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _ = thread::Builder::new()
        .name("podstage-reap".into())
        .spawn(move || {
            let _own = own;
            child.wait()
        });
}

fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

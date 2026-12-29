//! `Runner::run_lines`: lines while the program runs, under the deadline,
//! the caps and the line bound. Part of the `run` test binary. No
//! inventory id names the line delivery itself; the deadline test covers
//! R-RUN-05 like the runner's other timeout tests.

use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::run::{Cmd, LINE_MAX, Outcome, Runner, Stream, SystemRunner};
use podstage_core::sys::{ProcRead, Procs, SystemProcs};
use podstage_testkit::covers;
use rustix::fs::{Mode, OFlags};

use super::{read_pid, sh};

/// Runs `cmd` through `run_lines` and returns the outcome and every line.
fn lines_of(cmd: &Cmd) -> (Outcome, Vec<(Stream, String)>) {
    let mut lines = Vec::new();
    let outcome = SystemRunner.run_lines(cmd, &mut |stream, line| {
        lines.push((stream, String::from_utf8_lossy(line).into_owned()));
    });
    (outcome, lines)
}

fn ran(outcome: Outcome) -> (i32, String, String, bool) {
    match outcome {
        Outcome::Ran {
            status,
            out,
            err,
            truncated,
        } => (status, out, err, truncated),
        other => panic!("not ran: {other:?}"),
    }
}

#[test]
fn test_lines_arrive_while_the_command_runs() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("go");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    // The child holds the fifo open (read-write, so the open does not
    // wait), prints a line, then blocks until the fifo carries a word. Only
    // the callback for the first line writes it, so the child cannot exit
    // before that line was handed out: a runner that hands out lines after
    // the exit runs into the timeout here. The callback opens without
    // waiting: with the child gone (lines handed out late) the open fails
    // instead of blocking the test for good.
    let cmd = sh(r#"exec 3<>"$1"; echo first; read go <&3; echo "second $go""#)
        .arg(&fifo)
        .timeout(Duration::from_secs(30));
    let mut lines = Vec::new();
    let outcome = SystemRunner.run_lines(&cmd, &mut |stream, line| {
        if line == b"first" {
            let flags = OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let fd = rustix::fs::open(&fifo, flags, Mode::empty()).unwrap();
            assert_eq!(rustix::io::write(&fd, b"go\n").unwrap(), 3);
        }
        lines.push((stream, String::from_utf8_lossy(line).into_owned()));
    });
    let (status, out, _, truncated) = ran(outcome);
    assert_eq!((status, truncated), (0, false));
    assert_eq!(out, "first\nsecond go\n", "the outcome keeps the output");
    assert_eq!(
        lines,
        [
            (Stream::Out, "first".to_owned()),
            (Stream::Out, "second go".to_owned())
        ]
    );
}

#[test]
fn test_run_lines_keeps_the_deadline_and_the_caps() {
    covers!("R-RUN-05");
    // The deadline: a line before it goes out, a line without its break
    // does not, and the process group dies as with `run`.
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("grandchild");
    // The grandchild outlives the wait for its end below: only the group
    // kill ends it in time.
    let orphan = 2 * podstage_testkit::wait::LIVENESS.as_secs();
    let cmd = sh(&format!(
        "sleep {orphan} & echo $! > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; echo early; printf partial; sleep 30",
    ))
    .arg(&pid_file)
    .timeout(Duration::from_millis(1500));
    let t = Instant::now();
    let (outcome, lines) = lines_of(&cmd);
    assert_eq!(outcome, Outcome::NoAnswer);
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    assert_eq!(lines, [(Stream::Out, "early".to_owned())]);
    let pid = read_pid(&pid_file);
    let deadline = podstage_testkit::wait::deadline();
    loop {
        match SystemProcs::new().stat(pid) {
            ProcRead::Gone => break,
            ProcRead::Found(s) if matches!(s.state, b'Z' | b'X') => break,
            other => {
                assert!(Instant::now() < deadline, "grandchild lives: {other:?}");
                thread::sleep(Duration::from_millis(20));
            }
        }
    }

    // The caps: the outcome keeps 16 bytes of each stream and says so;
    // every line still goes out, tagged with its stream.
    let cmd = sh("for i in 1 2 3 4 5; do echo line-$i; echo oops-$i >&2; done").max_output(16);
    let (outcome, lines) = lines_of(&cmd);
    let (status, out, err, truncated) = ran(outcome);
    assert_eq!((status, truncated), (0, true));
    assert_eq!(out, "line-1\nline-2\nli");
    assert_eq!(err, "oops-1\noops-2\noo");
    let of = |want: Stream| -> Vec<String> {
        lines
            .iter()
            .filter(|(s, _)| *s == want)
            .map(|(_, l)| l.clone())
            .collect()
    };
    assert_eq!(
        of(Stream::Out),
        (1..=5).map(|i| format!("line-{i}")).collect::<Vec<_>>()
    );
    assert_eq!(
        of(Stream::Err),
        (1..=5).map(|i| format!("oops-{i}")).collect::<Vec<_>>()
    );

    // A missing program: NotFound, no line.
    let (outcome, lines) = lines_of(&Cmd::new("/nonexistent/podstage-no-such-program"));
    assert_eq!(outcome, Outcome::NotFound);
    assert!(lines.is_empty());
}

#[test]
fn test_run_lines_cuts_an_over_long_line_and_ends_an_open_one() {
    // A line of exactly LINE_MAX bytes goes out whole, a longer one cut to
    // LINE_MAX once (across several reads), an empty line as empty, and a
    // last line without a break at the end of the stream.
    let long = LINE_MAX + 70_000;
    let cmd = sh(&format!(
        "head -c {LINE_MAX} /dev/zero | tr '\\0' a; echo; \
         head -c {long} /dev/zero | tr '\\0' b; echo; echo; printf tail"
    ));
    let (outcome, lines) = lines_of(&cmd);
    let (status, out, _, truncated) = ran(outcome);
    assert_eq!((status, truncated), (0, false));
    assert_eq!(
        out.len(),
        LINE_MAX + 1 + long + 1 + 1 + 4,
        "the outcome keeps it all"
    );
    let got: Vec<(Stream, usize, Option<char>)> = lines
        .iter()
        .map(|(s, l)| (*s, l.len(), l.chars().next()))
        .collect();
    assert_eq!(
        got,
        [
            (Stream::Out, LINE_MAX, Some('a')),
            (Stream::Out, LINE_MAX, Some('b')),
            (Stream::Out, 0, None),
            (Stream::Out, 4, Some('t')),
        ]
    );
    assert_eq!(lines[3].1, "tail");
}

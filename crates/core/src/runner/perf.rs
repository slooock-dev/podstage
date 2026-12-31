//! `podstage perf-probe` (F-MON-04): the frame rate of the app the stream
//! shows, into `perf.json` of the share dir's app folder.
//!
//! The streamer's compositor, ferriscope, feeds Steam's performance
//! overlay: with Steam integration it starts `mangoapp` and sends the time
//! between two pictures of the focused window to that program's System V
//! queue. The image's `mangoapp` (`containers/session/mangoapp.sh`) is this
//! probe. The times are the app's own, not the stream's: a game at 40 fps in
//! a 60 fps stream reads 40. An app without Steam integration (the
//! launcher) gets no queue and so no `perf.json`, silently; the monitor
//! shows the stream's rate there.
//!
//! A message names no window. In the second in which the focus moves the
//! figure can hold frames of both windows.
//!
//! The file (session-files contract, `perf.json`): one line, schema 1,
//! `samples` the frames of the last second, `fps` their mean rate with
//! one decimal and absent for 0 samples; written once a second through
//! `perf.json.tmp` and a rename, so a reader never sees half a file and
//! "nothing draws" (samples 0) differs from "no probe" (an old file).

use std::ffi::{CStr, OsStr};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use podstage_proto::session_files::paths::PERF;

use crate::fsx::Folder;
use crate::run::{Cmd, Ctx, Outcome};
use crate::sys::MessageQueue;

use super::FAILED;

/// The queue's key is `ftok` of these, the file relative to the working
/// directory both processes have, as in mangoapp. The file is missing in a
/// session; `ftok` then gives both the same key.
const QUEUE_FILE: &CStr = c"mangoapp";
const QUEUE_ID: i32 = 65;
/// Where a message holds the app's frame time in ns, after its version and
/// pid (`mangoapp_msg_v1`; fields are only added at the end).
const FRAME_TIME_AT: usize = 8;

/// The most messages one look at the queue takes: every process of the
/// container can write to it.
const TAKEN: usize = 512;
/// How often the file is written.
const TICK: Duration = Duration::from_secs(1);
/// How often the queue is looked at.
const POLL: Duration = Duration::from_millis(250);
/// A frame time outside 1 us to 2 s (the first frame after a pause, a
/// clock jump) is dropped: it would wreck the mean.
const FRAME_MIN_NS: u64 = 1_000;
const FRAME_MAX_NS: u64 = 2_000_000_000;
/// What one `xprop` call may take.
const XPROP_TIMEOUT: Duration = Duration::from_secs(5);
/// The root property that names the app whose picture is shown. ferriscope
/// writes it, under the name Steam's gamepad UI knows.
const SHOWN_APP: &str = "GAMESCOPE_FOCUSED_APP_GFX";

/// Writes the file once a second until ferriscope kills the probe with the
/// session. A queue or share dir that cannot be used: a line and
/// [`FAILED`].
pub fn run(ctx: &Ctx, share: &Path) -> i32 {
    let folder = match Folder::open_beneath(share, &[], false) {
        Ok(f) => f,
        Err(e) => {
            say(&format!("cannot open {}: {e}", share.display()));
            return FAILED;
        }
    };
    let queue = match MessageQueue::of_file(QUEUE_FILE, QUEUE_ID) {
        Ok(q) => q,
        Err(e) => {
            say(&format!(
                "ferriscope's queue: {e}; no frame rate in this stream"
            ));
            return FAILED;
        }
    };
    say("reading the frame times ferriscope reports");
    let mut frames: Vec<u64> = Vec::new();
    let mut next = ctx.clock.monotonic() + TICK;
    loop {
        if let Err(e) = drain(&queue, &mut frames) {
            say(&format!("ferriscope's queue: {e}"));
            return FAILED;
        }
        if ctx.clock.monotonic() >= next {
            next = ctx.clock.monotonic() + TICK;
            if let Err(e) = write(ctx, &folder, shown_app(ctx), &frames) {
                say(&format!("cannot write the frame rate: {e}"));
            }
            frames.clear();
        }
        ctx.clock.sleep(POLL);
    }
}

/// Moves the queue's frame times to `frames`, at most [`TAKEN`] messages in
/// one go.
fn drain(queue: &MessageQueue, frames: &mut Vec<u64>) -> io::Result<()> {
    for _ in 0..TAKEN {
        let Some(message) = queue.take()? else { break };
        frames.extend(frame_ns(&message));
    }
    Ok(())
}

/// The app's frame time of one message; None for a short one and for a
/// time that is no frame's ("not measured" is the largest number).
fn frame_ns(message: &[u8]) -> Option<u64> {
    let bytes = message.get(FRAME_TIME_AT..FRAME_TIME_AT + 8)?;
    let ns = u64::from_ne_bytes(bytes.try_into().ok()?);
    (FRAME_MIN_NS..=FRAME_MAX_NS).contains(&ns).then_some(ns)
}

/// How many `frames` there are and their mean rate, None without one.
fn rate(frames: &[u64]) -> (u64, Option<f64>) {
    let sum = frames.iter().sum::<u64>() as f64;
    let n = frames.len() as u64;
    (n, (sum > 0.0).then_some(n as f64 * 1e9 / sum))
}

/// The app id of [`SHOWN_APP`] on the display `DISPLAY` names; 0 for none
/// or no answer.
fn shown_app(ctx: &Ctx) -> u32 {
    let cmd = Cmd::new("xprop")
        .args(["-root", "-notype", SHOWN_APP])
        .timeout(XPROP_TIMEOUT);
    let Outcome::Ran { status: 0, out, .. } = ctx.run.run(&cmd) else {
        return 0;
    };
    out.rsplit_once('=')
        .and_then(|(_, id)| id.trim().parse().ok())
        .unwrap_or(0)
}

/// The file with the figures of `frames`, stamped with the time now.
fn write(ctx: &Ctx, share: &Folder, app_id: u32, frames: &[u64]) -> io::Result<()> {
    let ts = ctx.unix_secs();
    let (samples, fps) = rate(frames);
    let mut line = format!(
        "{{\"schema\":1,\"source\":\"ferriscope\",\"ts\":{ts},\"app_id\":{app_id},\"samples\":{samples}"
    );
    if let Some(fps) = fps {
        line.push_str(&format!(",\"fps\":{fps:.1}"));
    }
    line.push_str("}\n");
    share.write_atomic_sibling(OsStr::new(PERF), 0o644, |f| f.write_all(line.as_bytes()))
}

fn say(message: &str) {
    eprintln!("podstage perf-probe: {message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message as ferriscope packs it, behind the type.
    fn message(frame_ns: u64) -> Vec<u8> {
        let mut m = 1u32.to_ne_bytes().to_vec();
        m.extend(0u32.to_ne_bytes());
        m.extend(frame_ns.to_ne_bytes());
        m.resize(91, 0);
        m
    }

    #[test]
    fn test_a_message_gives_the_apps_frame_time() {
        assert_eq!(frame_ns(&message(16_666_667)), Some(16_666_667));
        assert_eq!(frame_ns(&message(u64::MAX)), None, "not measured");
        assert_eq!(frame_ns(&message(0)), None);
        assert_eq!(frame_ns(&message(3_000_000_000)), None, "a pause");
        assert_eq!(frame_ns(&message(1_000_000)[..12]), None, "cut short");
    }

    #[test]
    fn test_the_rate_is_the_mean_of_the_frame_times() {
        assert_eq!(rate(&[]), (0, None));
        assert_eq!(rate(&[25_000_000; 40]), (40, Some(40.0)));
        // One long and one short frame: 50 ms for two.
        assert_eq!(rate(&[40_000_000, 10_000_000]), (2, Some(40.0)));
    }
}

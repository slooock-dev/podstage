//! Which part a bad stream waits for: the network, this device or the PC.
//! Judged from the figures that come with the stream, over its last seconds,
//! for one line of the open menu. Where they do not tell, there is no line:
//! fewer pictures alone are a slower game, and a long round trip alone costs
//! no picture. The limits marked "guess" have no recorded case; the others
//! hold the recorded ones in `tests/slow.rs`.

use std::collections::VecDeque;

use podstage_sdlui::tr;

/// The seconds looked at, and how many of them have to be bad. Single ones
/// happen on a good link.
const LOOK_BACK: usize = 10;
const BAD: usize = 3;
/// Below this the game stands still, is paused or loads (guess).
const MOVES_FPS: f64 = 15.0;
/// A picture held up this long is seen: three frames at 60 fps (guess).
const LATE_MS: f64 = 50.0;
/// Frames lost after the repair, in percent and at least as many a second:
/// one of sixty is not seen, and the recorded bad seconds lose 5 % and more.
const LOSS_PCT: f64 = 2.0;
const LOSS_FRAMES: f64 = 1.5;
/// The share of the asked rate that is as good as all of it (guess).
const FULL: f64 = 0.9;
/// The share of pictures replaced before they were shown, and for how many
/// of the seconds: a display that cannot follow replaces half of them for
/// good, one whose phase crosses the stream's up to two thirds for three
/// seconds or a quarter for longer.
const REPLACED: f64 = 0.4;
const REPLACED_BAD: usize = 8;

/// What one second of the stream was like; rates are per second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Second {
    /// Frames the host sent: those that came and those that were lost.
    pub sent: f64,
    pub lost: f64,
    pub decoded: f64,
    /// Pictures on the screen; 0 with a hidden window.
    pub shown: f64,
    /// Mean time from a frame's arrival to its picture.
    pub decode_ms: f64,
    /// Mean time from the capture to the send; 0 from a host that does not
    /// say.
    pub host_ms: f64,
    /// The longest a frame was on the way beyond the one before it.
    pub late_ms: f64,
}

/// The part that holds a stream up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Network,
    Device,
    Pc,
}

impl Second {
    /// What this second waited for. The order matters: frames held up on the
    /// way come in a burst that keeps the decoder busy, and frames thrown
    /// away before a slow decoder count as lost.
    fn cause(&self, asked_fps: f64) -> Option<Cause> {
        if self.sent < MOVES_FPS {
            return None;
        }
        // A step that takes longer than the time to the next picture is busy
        // for more than the whole second.
        let busy = |ms: f64, fps: f64| ms * fps >= 1000.0;
        if self.late_ms >= LATE_MS {
            Some(Cause::Network)
        } else if busy(self.decode_ms, self.decoded) {
            Some(Cause::Device)
        } else if self.lost >= LOSS_FRAMES && self.lost * 100.0 >= LOSS_PCT * self.sent {
            Some(Cause::Network)
        } else if busy(self.host_ms, self.sent) && self.sent < FULL * asked_fps {
            Some(Cause::Pc)
        } else {
            None
        }
    }

    fn replaced(&self) -> bool {
        self.sent >= MOVES_FPS
            && self.shown > 0.0
            && self.decoded - self.shown >= REPLACED * self.decoded
    }
}

/// What the last of `seconds` waited for, of a stream asked at `asked_fps`.
pub fn cause(asked_fps: u32, seconds: &[Second]) -> Option<Cause> {
    let last = &seconds[seconds.len().saturating_sub(LOOK_BACK)..];
    let of = |cause| {
        let bad = |s: &&Second| s.cause(f64::from(asked_fps)) == Some(cause);
        last.iter().filter(bad).count()
    };
    let most = [Cause::Network, Cause::Device, Cause::Pc]
        .into_iter()
        .map(|cause| (of(cause), cause))
        // The first of equals.
        .reduce(|a, b| if b.0 > a.0 { b } else { a })
        .filter(|(seconds, _)| *seconds >= BAD)
        .map(|(_, cause)| cause);
    let replaced = last.iter().filter(|s| s.replaced()).count();
    most.or_else(|| (replaced >= REPLACED_BAD).then_some(Cause::Device))
}

/// The last seconds of the running stream.
#[derive(Debug)]
pub struct Slow {
    asked_fps: u32,
    seconds: VecDeque<Second>,
}

impl Slow {
    pub fn new(asked_fps: u32) -> Slow {
        Slow {
            asked_fps,
            seconds: VecDeque::with_capacity(LOOK_BACK),
        }
    }

    /// Takes the second that ended and says what the stream waits for.
    pub fn second(&mut self, second: Second) -> Option<Cause> {
        if self.seconds.len() == LOOK_BACK {
            self.seconds.pop_front();
        }
        self.seconds.push_back(second);
        cause(self.asked_fps, self.seconds.make_contiguous())
    }
}

/// The menu's line: the part and what helps. A running session keeps its
/// mode and its bitrate, so what the stream settings change comes with the
/// next one. `lowers`: the stream lowers its bitrate on a bad network by
/// itself, so that switch is no advice.
pub fn sentence(lang: &str, cause: Cause, lowers: bool) -> String {
    match cause {
        Cause::Network if lowers => tr(
            lang,
            "The network loses or delays pictures. A cable helps.",
            &[],
        ),
        Cause::Network => tr(
            lang,
            "The network loses or delays pictures. A cable helps, or “Lower the picture on a bad network” from the next session on.",
            &[],
        ),
        Cause::Device => tr(
            lang,
            "This device does not keep up. A lower resolution or frame rate helps from the next session on.",
            &[],
        ),
        Cause::Pc => tr(
            lang,
            "The PC does not keep up. Lower the graphics in the game, or the resolution from the next session on.",
            &[],
        ),
    }
}

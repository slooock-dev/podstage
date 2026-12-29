//! The audio buffer between packet arrival and the playback device.
//!
//! What is buffered is how far the sound is behind the stream once the
//! network has caught up: the level before a pull, at its highest over the
//! last second. The target is [`BASE_MS`], or what a long device chunk needs
//! ([`PAUSE_MS`]). Every gap between two packets that this
//! base target does not cover raises the target to the gap plus
//! [`MARGIN_MS`], up to [`MAX_MS`], and keeps it there for [`HOLD`], whether
//! the buffer ran dry or not. A gap the grown buffer covers must count too:
//! without it the target falls under a sustained load while every test of a
//! single stall still passes, and the stalls are heard again.
//!
//! The level follows the target by one splice per [`PERIOD_MS`], its length
//! chosen where the two sides match best; only beyond [`LIMIT_MS`] is sound
//! dropped at once. Where the buffer runs dry the sound fades out and in.

use std::collections::VecDeque;
use std::time::Duration;

/// The target on a clean network.
const BASE_MS: usize = 60;
/// A pause this long is not heard: the base target is never less than a
/// device chunk, this pause and [`SLACK_MS`], which is over [`BASE_MS`] with
/// a chunk above 10 ms.
const PAUSE_MS: usize = 45;
/// The highest target: covers stalls of 200 ms.
const MAX_MS: usize = 225;
/// What a target adds to the stall it covers: one device chunk and jitter.
const MARGIN_MS: usize = 25;
/// Beyond this the oldest sound goes at once: the device does not pull.
const LIMIT_MS: usize = 300;
/// How long a stall keeps the target up.
const HOLD: Duration = Duration::from_secs(20);
/// The target falls by one frame in this many played.
const FALL_DIVISOR: usize = 100;
/// One correction of the level per this much played sound.
const PERIOD_MS: usize = 100;
/// Periods the highest level is taken over; longer than the gap between
/// stalls of a WLAN scan, so a stall does not look like a short buffer.
const PERIODS: usize = 10;
/// The lengths a splice chooses from: what one correction removes or adds.
const STEP_MIN_MS: usize = 2;
const STEP_MAX_MS: usize = 10;
/// Distance from the target that is left alone.
const SLACK_MS: usize = 5;
/// The most a removal takes the level below the target: more, and a pause
/// the target covers is heard.
const UNDER_MS: usize = 1;
/// A splice crossfades this long.
const SPLICE_US: usize = 3_000;
/// The fade into and out of a dry buffer; this much is held back for it.
const EDGE_US: usize = 1_500;
/// Opus' longest packet, the most one push adds.
const PACKET_MAX_MS: usize = 120;

/// Interleaved PCM waiting for the device. All sizes are in frames (one
/// sample of every channel).
pub struct Jitter {
    channels: usize,
    rate: usize,
    buf: VecDeque<i16>,
    target: usize,
    /// False: silence goes out until the target is buffered.
    playing: bool,
    last_push: Option<Duration>,
    /// Target each recent stall asks for, the highest first: `(when, frames)`.
    stalls: VecDeque<(Duration, usize)>,
    /// Highest level before a pull in each of the last periods.
    highs: VecDeque<usize>,
    high: usize,
    /// Frames played in the current period.
    played: usize,
    /// Frames played that have not yet lowered the target.
    fall: usize,
    /// Frames the device takes at a time.
    chunk: usize,
}

impl Jitter {
    pub fn new(rate: u32, channels: usize) -> Jitter {
        let rate = rate.max(1) as usize;
        let channels = channels.max(1);
        // Room for all it ever holds: the device's thread must not allocate,
        // nor wait while the receive thread does.
        let most = rate * (LIMIT_MS + PACKET_MAX_MS + STEP_MAX_MS) / 1000;
        Jitter {
            channels,
            rate,
            buf: VecDeque::with_capacity(most * channels),
            target: rate * BASE_MS / 1000,
            playing: false,
            last_push: None,
            stalls: VecDeque::with_capacity(256),
            highs: VecDeque::with_capacity(PERIODS + 1),
            high: 0,
            played: 0,
            fall: 0,
            chunk: 0,
        }
    }

    fn frames(&self, ms: usize) -> usize {
        self.rate * ms / 1000
    }

    fn micros(&self, us: usize) -> usize {
        self.rate * us / 1_000_000
    }

    fn level(&self) -> usize {
        self.buf.len() / self.channels
    }

    fn duration(&self, frames: usize) -> Duration {
        Duration::from_micros(frames as u64 * 1_000_000 / self.rate as u64)
    }

    pub fn buffered(&self) -> Duration {
        self.duration(self.level())
    }

    pub fn target(&self) -> Duration {
        self.duration(self.target)
    }

    /// The target on a clean network.
    fn base(&self) -> usize {
        self.frames(BASE_MS)
            .max(self.chunk + self.frames(PAUSE_MS + SLACK_MS))
    }

    /// The base target, or what a recent stall asks for.
    fn floor(&self) -> usize {
        self.stalls.front().map_or(0, |s| s.1).max(self.base())
    }

    /// One decoded packet, `now` on any clock that only moves forward.
    pub fn push(&mut self, now: Duration, pcm: &[i16]) {
        while self
            .stalls
            .front()
            .is_some_and(|s| now.saturating_sub(s.0) > HOLD)
        {
            self.stalls.pop_front();
        }
        if let Some(last) = self.last_push {
            let gap = now.saturating_sub(last).as_micros();
            let gap = (gap * self.rate as u128 / 1_000_000) as usize;
            // What the base target covers: it less a chunk and the fade-out
            // held back.
            if gap > self.base() - self.chunk - self.micros(EDGE_US) {
                let need = (gap + self.frames(MARGIN_MS)).min(self.frames(MAX_MS));
                while self.stalls.back().is_some_and(|s| s.1 <= need) {
                    self.stalls.pop_back();
                }
                self.stalls.push_back((now, need));
            }
        }
        self.last_push = Some(now);
        self.buf.extend(pcm);
        if self.level() > self.frames(LIMIT_MS) {
            self.drop_front(self.level() - self.target.max(self.floor()));
        }
    }

    /// Fills `out` for the device, with silence for what is not there.
    pub fn pull(&mut self, out: &mut [i16]) {
        let want = out.len() / self.channels;
        self.chunk = want.min(self.frames(MAX_MS - PAUSE_MS));
        self.target = self.target.max(self.floor());
        let resumes = !self.playing;
        if resumes {
            if self.level() < self.target {
                out.fill(0);
                return;
            }
            self.playing = true;
            self.highs.clear();
            (self.high, self.played) = (0, 0);
        }
        let edge = self.micros(EDGE_US);
        let dry = self.level() < want + edge;
        if dry {
            self.playing = false;
        } else {
            self.correct(want);
        }
        let frames = want.min(self.level());
        let mut queued = self.buf.drain(..frames * self.channels);
        for sample in out.iter_mut() {
            *sample = queued.next().unwrap_or(0);
        }
        drop(queued);
        let sound = &mut out[..frames * self.channels];
        if resumes {
            self.fade_edge(sound.chunks_exact_mut(self.channels), edge);
        }
        if dry {
            self.fade_edge(sound.chunks_exact_mut(self.channels).rev(), edge);
        }
    }

    /// Ramps `frames` up from silence over `edge` of them.
    fn fade_edge<'a>(&self, frames: impl Iterator<Item = &'a mut [i16]>, edge: usize) {
        for (i, frame) in frames.take(edge).enumerate() {
            for s in frame {
                *s = (i64::from(*s) * (i as i64 + 1) / (edge as i64 + 1)) as i16;
            }
        }
    }

    /// Before a pull of `want` frames: lets the target fall and, once per
    /// period, moves the level a step towards it.
    fn correct(&mut self, want: usize) {
        self.high = self.high.max(self.level());
        self.fall += want;
        let fall = self.fall / FALL_DIVISOR;
        self.fall %= FALL_DIVISOR;
        if self.target > self.floor() {
            self.target = self.target.saturating_sub(fall).max(self.floor());
        }
        self.played += want;
        if self.played < self.frames(PERIOD_MS) {
            return;
        }
        self.played = 0;
        self.highs.push_back(std::mem::take(&mut self.high));
        if self.highs.len() < PERIODS {
            return;
        }
        while self.highs.len() > PERIODS {
            self.highs.pop_front();
        }
        let high = self.highs.iter().copied().max().unwrap_or(0);
        let slack = self.frames(SLACK_MS);
        let fade = self.micros(SPLICE_US);
        if high > self.target + slack {
            // The pull must still find its frames and the fade-out's.
            let spare = self.level().saturating_sub(want + self.micros(EDGE_US));
            let most = spare.min(self.level().saturating_sub(fade));
            let fits = high - self.target + self.frames(UNDER_MS);
            if let Some(n) = self.splice_length(most, fits, fade) {
                self.shorten(n, fade);
                self.highs.iter_mut().for_each(|h| *h = h.saturating_sub(n));
            }
        } else if high + slack < self.target
            && let Some(n) = self.splice_length(self.level().saturating_sub(fade), usize::MAX, fade)
        {
            self.lengthen(n, fade);
            self.highs.iter_mut().for_each(|h| *h += n);
        }
    }

    /// The length up to `most` whose sound `fade` long is most like the
    /// front's, by normalised cross-correlation: splicing there keeps a tone
    /// in phase. The longest of equals. A length above `fits` is not taken;
    /// without one below it as good, none: the level moves on and a later
    /// period splices a low tone's whole period. Needs `most + fade` frames.
    fn splice_length(&self, most: usize, fits: usize, fade: usize) -> Option<usize> {
        let at = |i: usize| f64::from(self.buf.get(i).copied().unwrap_or(0));
        let likeness = |n: usize| {
            let (mut product, mut power) = (0.0, 0.0);
            for i in 0..fade * self.channels {
                let there = at(n * self.channels + i);
                product += at(i) * there;
                power += there * there;
            }
            if power > 0.0 {
                product / power.sqrt()
            } else {
                0.0
            }
        };
        // The best of all lengths, and the best of those that fit.
        let mut top = f64::MIN;
        let mut best: Option<(usize, f64)> = None;
        let longest = self.frames(STEP_MAX_MS).min(most);
        for n in (self.frames(STEP_MIN_MS)..=longest).rev() {
            let l = likeness(n);
            top = top.max(l);
            if n <= fits && best.is_none_or(|b| l > b.1) {
                best = Some((n, l));
            }
        }
        best.filter(|b| b.1 >= top - 0.02 * top.abs()).map(|b| b.0)
    }

    fn drop_front(&mut self, frames: usize) {
        let n = (frames * self.channels).min(self.buf.len());
        self.buf.drain(..n);
    }

    /// Sample `i` of a crossfade `fade` frames long, from the sound at
    /// `from` to the sound at `to` (both in samples).
    fn mix(&self, i: usize, fade: usize, from: usize, to: usize) -> i16 {
        let frame = (i / self.channels) as i64;
        let at = |start: usize| i64::from(self.buf.get(start + i).copied().unwrap_or(0));
        let (a, b) = (at(from), at(to));
        (a + (b - a) * frame / fade as i64) as i16
    }

    /// Removes `n` frames at the front: the sound there fades into the sound
    /// `n` later. In place, from the back, so nothing is read after a write.
    fn shorten(&mut self, n: usize, fade: usize) {
        let skip = n * self.channels;
        for i in (0..fade * self.channels).rev() {
            let mixed = self.mix(i, fade, 0, skip);
            if let Some(s) = self.buf.get_mut(skip + i) {
                *s = mixed;
            }
        }
        self.buf.drain(..skip.min(self.buf.len()));
    }

    /// Adds `n` frames: after the first `n` the sound fades back to the
    /// start, which then runs on. In place, within the buffer's capacity.
    fn lengthen(&mut self, n: usize, fade: usize) {
        let add = n * self.channels;
        for _ in 0..add {
            self.buf.push_front(0);
        }
        // The first `n` frames again, in front of themselves.
        for i in 0..add {
            let again = self.buf.get(add + i).copied().unwrap_or(0);
            if let Some(s) = self.buf.get_mut(i) {
                *s = again;
            }
        }
        for i in 0..fade * self.channels {
            let mixed = self.mix(i, fade, 2 * add, add);
            if let Some(s) = self.buf.get_mut(add + i) {
                *s = mixed;
            }
        }
    }
}

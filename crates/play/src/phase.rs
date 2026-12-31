//! Frames in step with the display: from the times at which pictures reached
//! it, the refresh of the display, the wait of each picture for its refresh,
//! and the report from which the host times the next frames (control message
//! 0x5530, the stream library's `phase_lock.rs`). Nothing here reads a clock,
//! a window or the network: `display.rs` brings the times, `link.rs` sends.
//!
//! A report that is wrong costs pictures, a missing one costs nothing: the
//! host then runs on its own clock. So every doubt ends in no report.

use std::collections::VecDeque;

mod display;
mod link;
mod slack;

pub use link::{Link, now_ns};
use slack::{Deadline, Scatter, slack};

/// The control message of a report.
pub const MESSAGE: u16 = 0x5530;
/// A report's body.
pub const BODY: usize = 16;
/// Twice a second, as the host's gains expect.
pub const EVERY_NS: u64 = 500_000_000;

/// How far the stream's frame time may be from whole refreshes: the host's
/// `MAX_MISMATCH`.
const MISMATCH: f64 = 0.02;
/// How far the measured refresh may be from the display's nominal one.
/// Xwayland counts refreshes with a 17 ms timer while its compositor sends
/// it no frame callbacks: 2 % off 60 Hz, and nobody's refresh.
const OFF_NOMINAL: f64 = 0.01;
/// The host refuses a period outside these.
const PERIODS_NS: std::ops::RangeInclusive<f64> = 2e6..=41.7e6;

/// Refresh times the estimate looks at: this many, this old at most.
const TIMES: usize = 256;
const TIMES_NS: u64 = 2_000_000_000;
/// The fewest it takes.
const FEWEST_TIMES: usize = 16;
/// The fewest pictures of a window a report speaks for.
const FEWEST_PICTURES: usize = 8;
/// The latest deadline, in refreshes: beyond it something queues pictures,
/// and earlier ones would only wait longer.
const BEHIND: f64 = 2.0;
/// This many pictures without one shown, over [`STOPPED_NS`], are a display
/// that stopped.
const STOPPED: u32 = 10;
const STOPPED_NS: u64 = 1_000_000_000;

/// A decoded picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    /// In decode order.
    pub number: u64,
    /// When the host took it, on a clock of the stream.
    pub captured_us: u64,
    /// `CLOCK_MONOTONIC`.
    pub decoded_ns: u64,
}

/// What the display says. `frame` counts the presents of [`Phase::presented`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sign {
    /// The frame reached the display at this refresh.
    Shown { frame: u64, at_ns: u64 },
    /// The frame never will.
    Dropped { frame: u64 },
    /// The nominal refresh period.
    Rate(f64),
    /// Its refreshes follow the pictures: a variable rate, or tearing.
    Loose,
}

/// Slack of the pictures of one window: how long before the display's
/// deadline they were decoded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    /// The refreshes these pictures stand for, one or more each.
    pub frames: u16,
    pub period_ns: u32,
    /// What the host steers to its target; negative: late. Its own clients
    /// send the slack of the latest tenth, this one [`Scatter::lead`].
    pub lead_ns: i32,
    /// From the 10th to the 90th percentile.
    pub spread_ns: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    Report(Report),
    /// The host's own clock again.
    Release,
}

impl Message {
    pub fn body(&self) -> [u8; BODY] {
        let mut b = [0; BODY];
        b[0] = 1;
        if let Message::Report(r) = self {
            b[2..4].copy_from_slice(&r.frames.to_le_bytes());
            b[4..8].copy_from_slice(&r.period_ns.to_le_bytes());
            b[8..12].copy_from_slice(&r.lead_ns.to_le_bytes());
            b[12..].copy_from_slice(&r.spread_ns.to_le_bytes());
        }
        b
    }
}

/// Why the host is not told anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The stream's frame time is no whole number of refreshes.
    Rate,
    /// A variable rate, or tearing.
    Loose,
    /// The times fit no refresh.
    Unsteady,
    /// Pictures come and none is shown.
    Stopped,
    /// Pictures wait for more than two refreshes, however early they come.
    Behind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not enough seen yet.
    Waiting,
    /// Reports go out.
    Following,
    Free(Why),
}

/// The refresh of the display: its period and one of its times.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub period_ns: f64,
    origin: u64,
    /// The refresh nearest to `origin`, from it.
    offset_ns: f64,
}

impl Grid {
    /// The refresh behind noisy `times` (ascending): least squares over the
    /// count of refreshes between them. Each time is counted from the one
    /// before, so an error of `nominal_ns` does not add up. `None` when the
    /// times are few, keep no grid or keep another one than the nominal.
    pub fn fit(times: &[u64], nominal_ns: f64) -> Option<Grid> {
        let origin = *times.first()?;
        if times.len() < FEWEST_TIMES || !PERIODS_NS.contains(&nominal_ns) {
            return None;
        }
        let mut points = Vec::with_capacity(times.len());
        let (mut n, mut last) = (0.0, origin);
        for &t in times {
            n += (t.saturating_sub(last) as f64 / nominal_ns).round();
            points.push((n, (t - origin) as f64));
            last = t;
        }
        let near = |(period, offset): (f64, f64)| {
            move |&(n, t): &(f64, f64)| (t - offset - n * period).abs() <= period / 8.0
        };
        let on = near(line(&points)?);
        let kept: Vec<_> = points.iter().copied().filter(on).collect();
        if kept.len() * 5 < points.len() * 4 {
            return None;
        }
        let (period_ns, offset_ns) = line(&kept)?;
        ((period_ns / nominal_ns - 1.0).abs() <= OFF_NOMINAL).then_some(Grid {
            period_ns,
            origin,
            offset_ns,
        })
    }

    /// The refresh nearest to `at_ns`.
    pub fn snap(&self, at_ns: u64) -> u64 {
        let t = at_ns as f64 - self.origin as f64 - self.offset_ns;
        let n = (t / self.period_ns).round();
        (self.origin as f64 + self.offset_ns + n * self.period_ns).max(0.0) as u64
    }
}

/// The least squares line `t = offset + n * period`.
fn line(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    let k = points.len() as f64;
    let (n, t) = points
        .iter()
        .fold((0.0, 0.0), |s, p| (s.0 + p.0 / k, s.1 + p.1 / k));
    let (nn, nt) = points.iter().fold((0.0, 0.0), |s, p| {
        (s.0 + (p.0 - n) * (p.0 - n), s.1 + (p.0 - n) * (p.1 - t))
    });
    (nn > 0.0).then_some((nt / nn, t - n * nt / nn))
}

/// One second for the trace.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Second {
    /// From decoded to shown, each picture, in ns.
    pub waits: Vec<f64>,
    /// Refreshes that showed a picture again although the host had taken the
    /// next one in time for them.
    pub doubled: u32,
    /// Decoded pictures no refresh showed.
    pub skipped: u32,
    pub period_ns: Option<f64>,
    pub report: Option<Report>,
    pub deadline_ns: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
struct Shown {
    stamp: Stamp,
    at_ns: u64,
}

/// The estimate of one stream on one window.
#[derive(Debug)]
pub struct Phase {
    /// The stream's frame time.
    stream_ns: f64,
    nominal_ns: Option<f64>,
    loose: bool,
    /// Refreshes at which a frame was shown.
    times: VecDeque<u64>,
    /// Decoded pictures no window has counted yet.
    decoded: VecDeque<Stamp>,
    /// Presented frames without a sign, with their picture if it was new.
    open: VecDeque<(u64, Option<Stamp>)>,
    window: Vec<Shown>,
    /// The last picture of the window before, for the gap to the next.
    last: Option<Shown>,
    /// Pictures since the last one shown, and since when.
    unseen: u32,
    unseen_since: u64,
    deadline: Deadline,
    scatter: Scatter,
    /// Windows in a row without a grid.
    lost: u32,
    state: State,
    next: u64,
    second: Second,
}

impl Phase {
    pub fn new(stream_ns: f64) -> Phase {
        Phase {
            stream_ns,
            nominal_ns: None,
            loose: false,
            times: VecDeque::new(),
            decoded: VecDeque::new(),
            open: VecDeque::new(),
            window: Vec::new(),
            last: None,
            unseen: 0,
            unseen_since: 0,
            deadline: Deadline::default(),
            scatter: Scatter::default(),
            lost: 0,
            state: State::Waiting,
            next: 0,
            second: Second::default(),
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// What was counted since the last call.
    pub fn second(&mut self) -> Second {
        std::mem::take(&mut self.second)
    }

    /// The decoder has a new picture, shown or not.
    pub fn decoded(&mut self, stamp: Stamp) {
        if self.unseen == 0 {
            self.unseen_since = stamp.decoded_ns;
        }
        self.unseen = self.unseen.saturating_add(1);
        if self.decoded.len() >= TIMES {
            self.decoded.pop_front();
        }
        self.decoded.push_back(stamp);
    }

    /// The `frame`th present went out, with a new picture or with the one
    /// before (the overlay moved).
    pub fn presented(&mut self, frame: u64, picture: Option<Stamp>) {
        // A display that answers late never owes this many.
        if self.open.len() >= 16 {
            self.open.pop_front();
        }
        self.open.push_back((frame, picture));
    }

    pub fn sign(&mut self, sign: Sign) {
        match sign {
            Sign::Shown { frame, at_ns } => {
                if self.times.back().is_none_or(|&t| at_ns > t) {
                    self.times.push_back(at_ns);
                }
                let Some(i) = self.open.iter().position(|&(f, _)| f == frame) else {
                    return;
                };
                if let Some((_, Some(stamp))) = self.open.remove(i) {
                    self.unseen = 0;
                    self.window.push(Shown { stamp, at_ns });
                }
            }
            Sign::Dropped { frame } => self.open.retain(|&(f, _)| f != frame),
            Sign::Rate(ns) => {
                let known = self.nominal_ns.replace(ns);
                if known.is_some_and(|k| (k / ns - 1.0).abs() > OFF_NOMINAL) {
                    self.forget();
                }
            }
            Sign::Loose => self.loose = true,
        }
    }

    /// Another display, rate or pause: what was measured does not hold.
    fn forget(&mut self) {
        self.times.clear();
        self.window.clear();
        self.last = None;
        self.deadline = Deadline::default();
        self.scatter = Scatter::default();
        self.decoded.clear();
    }

    /// Half a second is over: [`Phase::turn`].
    pub fn due(&self, now_ns: u64) -> bool {
        now_ns >= self.next
    }

    /// Ends a window: the message for the host, if any.
    pub fn turn(&mut self, now_ns: u64) -> Option<Message> {
        self.next = now_ns + EVERY_NS;
        let was = self.state;
        let report = match self.look(now_ns) {
            Ok(Some(report)) => {
                self.state = State::Following;
                Some(Message::Report(report))
            }
            // Nothing to say about this window: the host keeps its pace.
            Ok(None) => None,
            Err(why) => {
                self.state = State::Free(why);
                None
            }
        };
        let released = was == State::Following && self.state != State::Following;
        report.or(released.then_some(Message::Release))
    }

    fn look(&mut self, now_ns: u64) -> Result<Option<Report>, Why> {
        let grid = self.grid(now_ns);
        let mut window = std::mem::take(&mut self.window);
        window.sort_by_key(|s| s.stamp.number);
        if let Some(grid) = grid {
            for s in &mut window {
                s.at_ns = grid.snap(s.at_ns);
            }
        }
        self.second.period_ns = grid.map(|g| g.period_ns);
        let period = self.second.period_ns.or(self.nominal_ns);
        self.count(&mut window, period.unwrap_or(self.stream_ns));

        if self.unseen >= STOPPED && now_ns.saturating_sub(self.unseen_since) >= STOPPED_NS {
            self.forget();
            return Err(Why::Stopped);
        }
        if std::mem::take(&mut self.loose) {
            self.forget();
            return Err(Why::Loose);
        }
        let Some(grid) = grid else {
            // Few times are a still picture or the start, not a display
            // without a refresh.
            if self.times.len() < FEWEST_TIMES {
                return Ok(None);
            }
            self.lost += 1;
            if self.lost < 2 {
                return Ok(None);
            }
            self.deadline = Deadline::default();
            return Err(Why::Unsteady);
        };
        self.lost = 0;
        let refreshes = (self.stream_ns / grid.period_ns).round().max(1.0);
        if (refreshes * grid.period_ns / self.stream_ns - 1.0).abs() > MISMATCH {
            return Err(Why::Rate);
        }
        if window.len() < FEWEST_PICTURES {
            return Ok(None);
        }
        let mut waits: Vec<f64> = window
            .iter()
            .map(|s| s.at_ns as f64 - s.stamp.decoded_ns as f64)
            .collect();
        waits.sort_by(f64::total_cmp);
        let all = self.all(&window, grid.period_ns);
        let deadline = self.deadline.learn(&waits, &all, grid.period_ns);
        self.second.deadline_ns = Some(deadline);
        if deadline > BEHIND * grid.period_ns {
            return Err(Why::Behind);
        }
        let report = slack(&all, deadline, grid.period_ns, refreshes, &mut self.scatter);
        self.second.report = report.or(self.second.report);
        Ok(report)
    }

    /// The ascending waits of the shown pictures and of those they replaced,
    /// up to the same refresh: one that missed its own is never shown, and only here
    /// it says so.
    fn all(&mut self, window: &[Shown], period: f64) -> Vec<f64> {
        let mut waits = Vec::with_capacity(self.decoded.len());
        for s in window {
            while let Some(p) = self.decoded.pop_front_if(|p| p.number <= s.stamp.number) {
                // Decoded longer before: nothing was shown meanwhile.
                if s.stamp.decoded_ns as f64 - p.decoded_ns as f64 <= BEHIND * period {
                    waits.push(s.at_ns as f64 - p.decoded_ns as f64);
                }
            }
        }
        waits.sort_by(f64::total_cmp);
        waits
    }

    /// The display's refresh from the times seen last.
    fn grid(&mut self, now_ns: u64) -> Option<Grid> {
        while self.times.len() > TIMES
            || (self.times.front()).is_some_and(|&t| t + TIMES_NS < now_ns)
        {
            self.times.pop_front();
        }
        let nominal = self.nominal_ns?;
        let times = self.times.make_contiguous();
        if let Some(grid) = Grid::fit(times, nominal) {
            return Some(grid);
        }
        // The refresh moved (the device slept): the newest times alone.
        let newest = times.len().checked_sub(FEWEST_TIMES + 8)?;
        let grid = Grid::fit(&times[newest..], nominal)?;
        self.times.drain(..newest);
        Some(grid)
    }

    /// Drops the pictures another one replaced before their refresh, and
    /// counts for the trace.
    fn count(&mut self, window: &mut Vec<Shown>, period: f64) {
        let gap = |a: &Shown, b: &Shown| ((b.at_ns as f64 - a.at_ns as f64) / period).round();
        let shown = std::mem::take(window);
        for (i, s) in shown.iter().enumerate() {
            if shown.get(i + 1).is_some_and(|next| gap(s, next) < 1.0) {
                continue;
            }
            if let Some(last) = self.last {
                let pictures = s.stamp.number.saturating_sub(last.stamp.number);
                self.second.skipped += pictures.saturating_sub(1) as u32;
                let host = s.stamp.captured_us.saturating_sub(last.stamp.captured_us);
                let more = gap(&last, s) - (host as f64 * 1e3 / period).round();
                self.second.doubled += more.max(0.0) as u32;
            }
            self.last = Some(*s);
            let wait = s.at_ns as f64 - s.stamp.decoded_ns as f64;
            self.second.waits.push(wait);
            window.push(*s);
        }
    }
}

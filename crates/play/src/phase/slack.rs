//! What the waits of a window say: the display's deadline, how far the
//! network scatters the pictures, and the lead the host is told.

use std::collections::VecDeque;
use std::f64::consts::TAU;

use super::Report;

/// The slack the host aims at, `MARGIN_NS` in its `phase_lock.rs`.
pub const MARGIN_NS: f64 = 2e6;
/// What all pictures may wait for one that would miss its refresh: 2 ms for
/// one in a hundred.
const WORTH_NS: f64 = 200e6;
/// The windows that weigh it: one holds too few pictures.
const WINDOWS: usize = 10;
/// Below this the pictures of a window have no phase in common (1: all the
/// same, 0: spread over the whole refresh).
const STEADY: f64 = 0.5;
/// What the deadline forgets in a window: half a millisecond a second, as a
/// busy desktop is slow for a moment, but 2.4 ms a minute once the same
/// deadline showed again.
const LEAK_NS: [f64; 2] = [250e3, 20e3];
/// Deadlines this near to each other are the same.
const SAME_NS: f64 = 1e6;
/// One that shows again after this many windows is there to stay.
const PASSING: u32 = 5;
/// What short waits take off it in a window at most: wrong refresh times
/// pretend them, for a moment.
const FALL_NS: f64 = 100e3;

/// The shortest wait from decoded to shown the display path allows: the
/// client's drawing plus how long before a refresh the compositor takes its
/// picture. No API names it, the waits prove it.
#[derive(Debug, Default)]
pub struct Deadline {
    ns: Option<f64>,
    raised: Raised,
    /// The waits less a period.
    missed: Last,
}

impl Deadline {
    /// Learns from one window: the ascending waits of the `shown` pictures,
    /// and of `all`, those they replaced too. A picture shown after a short
    /// wait proves that much is enough. A picture not shown at the refresh
    /// before its own, a period earlier, came too late for that one: the
    /// deadline is earlier than its wait less a period, and nobody knows by
    /// how much: it counts half. Few of them are the client's own delay and
    /// [not worth](WORTH_NS) the wait; what more of those pretend leaks
    /// away. A display path of more than a refresh has a deadline of more
    /// than one; `BEHIND` ends the search where nothing helps.
    pub fn learn(&mut self, shown: &[f64], all: &[f64], period_ns: f64) -> f64 {
        let enough = shown[1.min(shown.len() - 1)];
        self.missed.add(all.iter().map(|w| w - period_ns).collect());
        let guess = (period_ns / 4.0).clamp(1e6, 4e6);
        let mut ns = match self.ns {
            None => guess.min(enough),
            Some(ns) => ns.min(enough.max(ns - FALL_NS)),
        };
        if ns > guess {
            ns = (ns - LEAK_NS[usize::from(self.raised.stays)]).max(guess);
        }
        self.raised.since = self.raised.since.saturating_add(1);
        let missed = self.missed.worth(ns, WORTH_NS / 2.0).min(enough);
        if missed > ns {
            ns = missed;
            if (ns - self.raised.ns).abs() < SAME_NS {
                self.raised.stays |= self.raised.since >= PASSING;
            } else {
                self.raised = Raised {
                    ns,
                    since: 0,
                    stays: false,
                };
            }
            // They have said it: only new ones may say it again.
            self.missed = Last::default();
        }
        self.ns = Some(ns);
        ns
    }
}

/// What late pictures raised the deadline to last.
#[derive(Debug, Default)]
struct Raised {
    ns: f64,
    /// Windows since it was first raised to that.
    since: u32,
    stays: bool,
}

/// One figure of each picture of the last windows.
#[derive(Debug, Default)]
struct Last(VecDeque<Vec<f64>>);

impl Last {
    fn add(&mut self, window: Vec<f64>) {
        if self.0.len() >= WINDOWS {
            self.0.pop_front();
        }
        self.0.push_back(window);
    }

    /// The figure from `floor` on that is worth waiting for, where all
    /// pictures lost cost `price`: each figure above it is one. Windows not
    /// seen yet count as without loss.
    fn worth(&self, floor: f64, price: f64) -> f64 {
        let mut above: Vec<f64> = self.0.iter().flatten().copied().collect();
        let full = above.len() as f64 / self.0.len().max(1) as f64 * WINDOWS as f64;
        above.retain(|v| *v > floor);
        above.sort_by(f64::total_cmp);
        let cost = |v: f64, lost: usize| v + price * lost as f64 / full;
        let mut best = (floor, cost(floor, above.len()));
        for (i, &v) in above.iter().enumerate() {
            let cost = cost(v, above.len() - 1 - i);
            if cost < best.1 {
                best = (v, cost);
            }
        }
        best.0
    }
}

/// How far the pictures lay from the middle of their window: moving the
/// frames changes the middle, not this.
#[derive(Debug, Default)]
pub struct Scatter {
    late: Last,
    early: Last,
}

impl Scatter {
    fn add(&mut self, slack: &[f64], middle: f64) {
        self.late.add(slack.iter().map(|s| middle - s).collect());
        self.early.add(slack.iter().map(|s| s - middle).collect());
    }

    /// The lead that brings a window with the slack `middle` where the
    /// pictures worth it keep the margin. Where they scatter too far for one
    /// refresh, both ends lose the same.
    fn lead(&self, middle: f64, spread: f64, period: f64) -> f64 {
        let (late, early) = (
            self.late.worth(0.0, WORTH_NS),
            self.early.worth(0.0, WORTH_NS),
        );
        let best = (MARGIN_NS + late).min((period + late - early) / 2.0);
        target(spread, period) + wrap(middle - best, period)
    }
}

/// The lead the host steers to, as in its `phase_lock.rs`.
pub fn target(spread: f64, period: f64) -> f64 {
    MARGIN_NS.max(spread / 4.0).min(period / 3.0)
}

/// Of ascending values, none empty.
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

/// `v` brought into half a period around 0.
fn wrap(v: f64, period: f64) -> f64 {
    v - (v / period).round() * period
}

/// The report of a window whose `waits` keep one phase.
pub fn slack(
    waits: &[f64],
    deadline: f64,
    period: f64,
    refreshes: f64,
    scatter: &mut Scatter,
) -> Option<Report> {
    // The mean on the circle of one period, from the host's target: a
    // picture just past its deadline waits almost a period more, and is
    // late by little, not early by much.
    let (sin, cos) = waits.iter().fold((0.0, 0.0), |sum, w| {
        let a = (w - deadline - MARGIN_NS) / period * TAU;
        (sum.0 + a.sin(), sum.1 + a.cos())
    });
    if waits.is_empty() || sin.hypot(cos) < STEADY * waits.len() as f64 {
        return None;
    }
    let mean = MARGIN_NS + sin.atan2(cos) / TAU * period;
    let mut slack: Vec<f64> = waits
        .iter()
        .map(|w| mean + wrap(w - deadline - mean, period))
        .collect();
    slack.sort_by(f64::total_cmp);
    let middle = percentile(&slack, 0.5);
    let spread = percentile(&slack, 0.9) - percentile(&slack, 0.1);
    scatter.add(&slack, middle);
    let lead = scatter.lead(middle, spread, period);
    Some(Report {
        frames: (waits.len() as f64 * refreshes).min(f64::from(u16::MAX)) as u16,
        period_ns: period.round() as u32,
        lead_ns: lead.clamp(1.0 - period, period - 1.0) as i32,
        spread_ns: spread.min(period - 1.0) as u32,
    })
}

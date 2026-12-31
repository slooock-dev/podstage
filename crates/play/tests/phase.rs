//! The report of the display's refresh, against the host's own code: its
//! parser and its lock (`phase_lock.rs` of the vendored stream library) are
//! compiled into this test. A simulated display and host close the loop.

use std::collections::BTreeMap;

use podstage_play::phase::{EVERY_NS, Message, Phase, Report, Second, Sign, Stamp, State, Why};
use podstage_testkit::covers;

/// What `phase_lock.rs` takes from the compositor crate.
extern crate self as ferriscope;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FramePacing {
    pub interval: Option<std::time::Duration>,
    pub shift_ns: i64,
}

/// Hides a module from rustfmt, which would format the vendored file:
/// `rustfmt::skip` does not reach a module in a file of its own.
macro_rules! vendored {
    ($module:item) => {
        $module
    };
}

vendored! {
    #[allow(clippy::all, dead_code)]
    #[path = "../../../vendor/src/moonshine/src/session/stream/control/phase_lock.rs"]
    mod phase_lock;
}

#[path = "phase/grid.rs"]
mod grid;

const MS: f64 = 1e6;
const HZ60: f64 = 1e9 / 60.0;

/// Even noise from 0 to 1, the same in every run.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[test]
fn the_host_reads_a_report_as_it_was_written() {
    covers!("F-PLY-12");
    assert_eq!(
        podstage_play::phase::MESSAGE,
        phase_lock::PHASE_REPORT_MESSAGE
    );
    let report = Report {
        frames: 30,
        period_ns: 16_683_350,
        lead_ns: -1_234_567,
        spread_ns: 2_345_678,
    };
    let read = phase_lock::Report::parse(&Message::Report(report).body()).expect("a report");
    assert_eq!(
        (read.frames, read.period_ns, read.lead_ns, read.spread_ns),
        (30, 16_683_350, -1_234_567, 2_345_678)
    );
    let release = Message::Release.body();
    assert!(phase_lock::Report::is_release(&release));
    assert_eq!(phase_lock::Report::parse(&release), None);
}

#[test]
fn without_a_stream_nothing_is_sent() {
    covers!("F-PLY-12");
    let body = Message::Release.body();
    let sent = podstage_play::ffi::send_extension(podstage_play::phase::MESSAGE, &body, true);
    assert_eq!(sent, None);
}

/// A display that shows the newest frame of those that reached it
/// `takes_ns` before a refresh, the client in front of it, and the host's
/// compositor behind the network. Times are the client's clock.
struct World {
    phase: Phase,
    lock: Option<phase_lock::PhaseLock>,
    noise: Noise,
    /// The display.
    refresh_ns: f64,
    first_ns: f64,
    takes_ns: f64,
    /// Up to this much later the display names a refresh.
    vague_ns: f64,
    /// It names them this much too early.
    early_ns: f64,
    visible: bool,
    /// The host: its rate, its clock against ours, the next callback.
    rate_millihz: u32,
    drift: f64,
    interval_ns: f64,
    next_ns: f64,
    /// Network and decoder add up to this.
    jitter_ns: f64,
    /// Wi-Fi: this share of the pictures comes up to this much later still.
    held: (f64, f64),
    /// The client's own delay: this share of the pictures is presented this
    /// much later.
    hiccup: (f64, f64),
    /// The game's frame takes up to this longer than a callback allows for.
    slow_ns: f64,
    frame: u64,
    /// The frame that waits for its refresh.
    waiting: Option<(u64, u64)>,
    events: BTreeMap<(u64, u64), Step>,
    count: u64,
    sent: Vec<Message>,
    seconds: Vec<Second>,
}

enum Step {
    Callback,
    Decoded(Stamp),
    Shown { frame: u64, at_ns: u64 },
    Turn,
}

impl World {
    fn new(refresh_hz: f64, rate_millihz: u32, locked: bool) -> World {
        let interval_ns = 1e12 / f64::from(rate_millihz);
        let mut world = World {
            phase: Phase::new(interval_ns),
            lock: locked.then(phase_lock::PhaseLock::new),
            noise: Noise(11),
            refresh_ns: 1e9 / refresh_hz,
            first_ns: 1e9,
            takes_ns: 3.5 * MS,
            vague_ns: 0.0,
            early_ns: 0.0,
            visible: true,
            rate_millihz,
            drift: 60e-6,
            interval_ns,
            next_ns: 1e9,
            jitter_ns: 1.5 * MS,
            held: (0.0, 0.0),
            hiccup: (0.0, 0.0),
            slow_ns: 0.0,
            frame: 0,
            waiting: None,
            events: BTreeMap::new(),
            count: 0,
            sent: Vec::new(),
            seconds: Vec::new(),
        };
        world.phase.sign(Sign::Rate(1e9 / refresh_hz));
        world.at(1e9, Step::Callback);
        world.at(1e9, Step::Turn);
        world
    }

    fn at(&mut self, ns: f64, step: Step) {
        self.count += 1;
        self.events.insert((ns as u64, self.count), step);
    }

    fn run(&mut self, until_s: f64) {
        while let Some(entry) = self.events.first_entry() {
            let now = entry.key().0;
            if now as f64 > until_s * 1e9 {
                return;
            }
            let step = entry.remove();
            self.step(now, step);
        }
    }

    fn step(&mut self, now: u64, step: Step) {
        match step {
            Step::Callback => {
                // The game draws, the host encodes, the network carries,
                // the client decodes.
                let drawn = now as f64 + 4.0 * MS + self.noise.next() * self.slow_ns;
                let mut decoded = drawn + 9.0 * MS + self.noise.next() * self.jitter_ns;
                if self.held.0 > 0.0 && self.noise.next() < self.held.0 {
                    decoded += self.noise.next() * self.held.1;
                }
                let stamp = Stamp {
                    number: self.count,
                    captured_us: (drawn / 1e3) as u64,
                    decoded_ns: decoded as u64,
                };
                self.at(decoded, Step::Decoded(stamp));
                self.next_ns += self.interval_ns * (1.0 + self.drift);
                self.at(self.next_ns, Step::Callback);
            }
            Step::Decoded(mut stamp) => {
                self.frame += 1;
                stamp.number = self.frame;
                self.phase.decoded(stamp);
                if !self.visible {
                    return;
                }
                self.phase.presented(self.frame, Some(stamp));
                let mut ready = now as f64 + 0.6 * MS + self.takes_ns;
                if self.hiccup.0 > 0.0 && self.noise.next() < self.hiccup.0 {
                    ready += self.hiccup.1;
                }
                let n = ((ready - self.first_ns) / self.refresh_ns).ceil();
                let at = self.first_ns + n * self.refresh_ns;
                if let Some((before, at_before)) = self.waiting
                    && at_before == at as u64
                {
                    self.phase.sign(Sign::Dropped { frame: before });
                }
                self.waiting = Some((self.frame, at as u64));
                let named = at + self.noise.next() * self.vague_ns;
                let (frame, at_ns) = (self.frame, (named - self.early_ns) as u64);
                self.at(named, Step::Shown { frame, at_ns });
            }
            Step::Shown { frame, at_ns } => self.phase.sign(Sign::Shown { frame, at_ns }),
            Step::Turn => {
                if let Some(message) = self.phase.turn(now) {
                    self.sent.push(message);
                    self.host(message);
                }
                self.seconds.push(self.phase.second());
                self.at(now as f64 + EVERY_NS as f64, Step::Turn);
            }
        }
    }

    /// The host's side of a message, as `extension.rs` handles it.
    fn host(&mut self, message: Message) {
        let Some(lock) = &mut self.lock else { return };
        let base = 1e12 / f64::from(self.rate_millihz);
        let pacing = phase_lock::Report::parse(&message.body())
            .and_then(|report| lock.update(&report, self.rate_millihz));
        // The callback under way keeps its time, the next ones move.
        let Some(pacing) = pacing else {
            self.interval_ns = base;
            return;
        };
        self.interval_ns = pacing.interval.map_or(base, |i| i.as_nanos() as f64);
        self.next_ns += pacing.shift_ns as f64;
        let (key, _) = self
            .events
            .iter()
            .find(|(_, s)| matches!(s, Step::Callback))
            .expect("a callback");
        let key = *key;
        self.events.remove(&key);
        self.at(self.next_ns, Step::Callback);
    }

    /// Median wait in ms, doubled and skipped of the last `n` seconds.
    fn last(&self, n: usize) -> (f64, u32, u32) {
        let last = &self.seconds[self.seconds.len() - 2 * n..];
        let mut waits: Vec<f64> = last.iter().flat_map(|s| s.waits.clone()).collect();
        waits.sort_by(f64::total_cmp);
        assert!(!waits.is_empty(), "nothing shown");
        (
            waits[waits.len() / 2] / MS,
            last.iter().map(|s| s.doubled).sum(),
            last.iter().map(|s| s.skipped).sum(),
        )
    }
}

/// Wherever the two clocks start against each other, the lock brings every
/// picture to a short wait and no refresh is doubled or skipped then.
/// Without it a wait keeps the phase it started with and drifts.
#[test]
fn the_loop_settles_from_every_phase() {
    covers!("F-PLY-12");
    for (hz, rate) in [(59.951, 60_000), (90.0, 90_000), (119.98, 60_000)] {
        let period = 1e9 / hz;
        // The compositor's part, the drawing, the host's margin, half the
        // jitter and what is left of the settling.
        let short = 3.5 + 0.6 + 2.0 + 1.5;
        let mut mean = [0.0; 2];
        for eighth in 0..8 {
            let phase = f64::from(eighth) / 8.0 * period;
            let mut waits = [0.0; 2];
            for locked in [false, true] {
                let mut world = World::new(hz, rate, locked);
                world.first_ns += phase;
                world.run(31.0);
                let (wait, doubled, skipped) = world.last(15);
                waits[usize::from(locked)] = wait;
                mean[usize::from(locked)] += wait / 8.0;
                if locked {
                    assert_eq!(world.phase.state(), State::Following);
                    assert!(wait < short, "{hz} Hz, {eighth}/8: {waits:?} ms");
                    assert_eq!((doubled, skipped), (0, 0), "{hz} Hz, {eighth}/8");
                }
            }
        }
        println!("{hz} Hz, median wait: {mean:.1?} ms free and locked");
    }
}

/// Over Wi-Fi some pictures come milliseconds after the others. One that
/// misses its refresh is replaced by the next and never shown, so the lock
/// has to hear of it from the pictures that were not shown.
#[test]
fn pictures_held_up_by_the_network_still_make_their_refresh() {
    covers!("F-PLY-12");
    for hz in [59.951, 90.0] {
        for eighth in 0..8 {
            let rate = if hz < 60.0 { 60_000 } else { 90_000 };
            let mut world = World::new(hz, rate, true);
            world.first_ns += f64::from(eighth) / 8.0 * 1e9 / hz;
            world.held = (0.2, 5.0 * MS);
            world.run(41.0);
            let (wait, _, skipped) = world.last(20);
            let share = f64::from(skipped) / (20.0 * hz);
            println!("{hz} Hz, {eighth}/8: {wait:.1} ms, {share:.3} skipped");
            assert_eq!(world.phase.state(), State::Following);
            assert!(share < 0.01, "{hz} Hz, {eighth}/8: {share:.3} skipped");
            // The compositor's part, the drawing, the margin, the network.
            assert!(wait < 3.5 + 0.6 + 2.0 + 5.0 + 1.0, "{wait} ms");
        }
    }
}

/// The compositor takes its picture earlier than the first guess, more than
/// a whole refresh earlier, or later: the waits say so.
#[test]
fn the_deadline_is_learnt() {
    covers!("F-PLY-12");
    for takes in [1.0, 6.0, 9.0, 14.0, 22.0] {
        let mut world = World::new(60.0, 60_000, true);
        world.takes_ns = takes * MS;
        world.vague_ns = 0.3 * MS;
        world.run(41.0);
        let (wait, doubled, skipped) = world.last(15);
        // A compositor faster than the guess of a quarter refresh keeps it.
        let short = f64::max(takes + 0.6, HZ60 / 4.0 / MS) + 3.5;
        assert!(wait < short, "taken {takes} ms before: {wait} ms");
        assert_eq!((doubled, skipped), (0, 0), "taken {takes} ms before");
    }
    // Pictures that make it with less than the guess prove a later deadline.
    let mut world = World::new(60.0, 60_000, true);
    world.takes_ns = 1.0 * MS;
    world.first_ns += 16.3 * MS;
    world.run(41.0);
    let (wait, doubled, skipped) = world.last(15);
    assert!(wait < 1.6 + 3.5, "{wait} ms");
    assert_eq!((doubled, skipped), (0, 0));
}

/// A desktop that is slow for a moment takes its pictures earlier. The wait
/// for that ends soon after it.
#[test]
fn a_slow_moment_of_the_display_passes() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(20.0);
    let (before, ..) = world.last(10);
    world.takes_ns = 12.0 * MS;
    world.run(21.5);
    world.takes_ns = 3.5 * MS;
    world.run(55.0);
    let (after, doubled, skipped) = world.last(10);
    println!("{before:.1} ms, after a slow moment {after:.1} ms");
    assert!(after < before + 1.0, "{before} ms, then {after} ms");
    assert_eq!((doubled, skipped), (0, 0));
}

/// A few hiccups a minute are not worth a longer wait for every picture.
#[test]
fn rare_hiccups_do_not_slow_the_rest() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(20.0);
    let (before, ..) = world.last(10);
    world.hiccup = (0.01, 8.0 * MS);
    let mut worst = 0.0_f64;
    for s in 1..=12 {
        world.run(20.0 + 5.0 * f64::from(s));
        worst = worst.max(world.last(5).0);
    }
    println!("{before:.1} ms, with hiccups {worst:.1} ms");
    assert!(worst < before + 2.5, "{before} ms, then {worst} ms");
}

/// A moment of wrong refresh times proves no deadline that the display does
/// not have: the pictures after it still make their refresh.
#[test]
fn a_moment_of_wrong_times_is_no_proof() {
    covers!("F-PLY-12");
    for early in [4.0, 6.0, 8.0] {
        for long in [0.6, 1.6] {
            let mut world = World::new(60.0, 60_000, true);
            world.run(20.0);
            world.early_ns = early * MS;
            world.run(20.0 + long);
            world.early_ns = 0.0;
            world.run(45.0);
            let (wait, doubled, skipped) = world.last(25);
            println!("{early} ms early for {long} s: {wait:.1} ms, {doubled} and {skipped}");
            assert!(doubled + skipped <= 3, "{early} ms early for {long} s");
        }
    }
}

/// A client that was busy for a while looks like a display with an earlier
/// deadline. That is forgotten once it is over.
#[test]
fn a_busy_client_makes_no_lasting_wait() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(20.0);
    let (before, ..) = world.last(10);
    world.hiccup = (0.1, 6.0 * MS);
    world.run(40.0);
    let (busy, _, skipped) = world.last(10);
    // One in ten without the longer wait.
    assert!(skipped <= 30, "{skipped} of 600 skipped, {busy} ms");
    world.hiccup = (0.0, 0.0);
    world.run(240.0);
    let (after, doubled, skipped) = world.last(10);
    println!("{before:.1} ms, busy {busy:.1} ms, after {after:.1} ms");
    assert!(after < before + 0.5, "{before} ms, then {after} ms");
    assert_eq!((doubled, skipped), (0, 0));
}

/// Pictures that queue wait longer the earlier they come: the search for the
/// deadline ends, the host gets its clock back.
#[test]
fn a_display_far_behind_is_let_go() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(6.0);
    assert_eq!(world.phase.state(), State::Following);
    world.takes_ns = 45.0 * MS;
    world.run(61.0);
    assert_eq!(world.phase.state(), State::Free(Why::Behind));
    let releases = world.sent.iter().filter(|m| **m == Message::Release);
    assert_eq!(releases.count(), 1);
}

/// A new rate the display names starts the estimate over; one that does
/// not fit the stream gives the host its clock back, once.
#[test]
fn a_changed_rate_lets_go_and_comes_back() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(6.0);
    assert_eq!(world.phase.state(), State::Following);
    world.refresh_ns = 1e9 / 50.0;
    world.phase.sign(Sign::Rate(world.refresh_ns));
    world.sent.clear();
    world.run(10.0);
    assert_eq!(world.phase.state(), State::Free(Why::Rate));
    assert_eq!(world.sent, [Message::Release]);
    world.refresh_ns = HZ60;
    world.phase.sign(Sign::Rate(HZ60));
    world.sent.clear();
    world.run(13.0);
    assert_eq!(world.phase.state(), State::Following);
    assert!(!world.sent.contains(&Message::Release));
}

/// After a sleep the display's refresh is another one, on a clock that
/// stood still: no report from the mix, a new one soon after.
#[test]
fn a_sleep_of_the_device_starts_over() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(6.0);
    world.first_ns += 0.4 * HZ60;
    world.sent.clear();
    world.run(9.0);
    assert_eq!(world.phase.state(), State::Following);
    assert!(!world.sent.contains(&Message::Release), "{:?}", world.sent);
    world.run(21.0);
    let (wait, doubled, skipped) = world.last(5);
    assert!(wait < 7.6, "{wait} ms");
    assert_eq!((doubled, skipped), (0, 0));
}

#[test]
fn a_display_that_stops_gets_the_host_its_clock_back() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(6.0);
    world.sent.clear();
    world.visible = false;
    world.run(9.0);
    assert_eq!(world.phase.state(), State::Free(Why::Stopped));
    let releases = world.sent.iter().filter(|m| **m == Message::Release);
    assert_eq!(releases.count(), 1);
    assert_eq!(world.sent.last(), Some(&Message::Release));
    world.visible = true;
    world.run(12.0);
    assert_eq!(world.phase.state(), State::Following);
}

/// A still picture is no stopped display: nothing is said, the host keeps
/// its pace.
#[test]
fn a_still_picture_changes_nothing() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(6.0);
    world.sent.clear();
    world.events.retain(|_, s| !matches!(s, Step::Callback));
    world.run(20.0);
    assert_eq!(world.phase.state(), State::Following);
    assert!(!world.sent.contains(&Message::Release), "{:?}", world.sent);
}

/// A variable refresh rate, or tearing: no refresh to follow.
#[test]
fn a_display_without_a_fixed_refresh_is_let_go() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(6.0);
    world.sent.clear();
    world.phase.sign(Sign::Loose);
    world.run(6.6);
    assert_eq!(world.phase.state(), State::Free(Why::Loose));
    assert_eq!(world.sent, [Message::Release]);
}

/// Refresh times that keep no grid end in a release after two windows.
#[test]
fn an_unsteady_refresh_is_let_go() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.run(6.0);
    world.sent.clear();
    world.vague_ns = 16.0 * MS;
    world.run(12.0);
    assert_eq!(world.phase.state(), State::Free(Why::Unsteady));
    assert_eq!(world.sent.last(), Some(&Message::Release));
}

/// A game slower than the stream ends its frames at any time: such windows
/// say nothing, so they pull the host nowhere.
#[test]
fn a_window_without_a_common_phase_is_not_reported() {
    covers!("F-PLY-12");
    let mut world = World::new(60.0, 60_000, true);
    world.slow_ns = HZ60;
    world.run(11.0);
    let reports = world.sent.len();
    assert!(reports <= 2, "{reports} of 20 windows");
}

//! The estimate on the running stream: the window's display, the messages
//! to the host, one log line when they start or stop, and the trace.

use podstage_sdlui::sdl3::video::Window;
use rustix::time::{ClockId, clock_gettime};

use super::display::Display;
use super::{MESSAGE, Message, Phase, Second, Sign, Stamp, State, Why, slack};
use crate::ffi;

/// `1`: a line a second on stderr. `free`: the same, and the host is told
/// nothing, the comparison without the lock.
const TRACE: &str = "PODSTAGE_PLAY_TRACE";

const SECOND_NS: u64 = 1_000_000_000;
/// The log gets one line in this time at most.
const QUIET_NS: u64 = 10 * SECOND_NS;

/// `CLOCK_MONOTONIC`, the clock of the display's times.
pub fn now_ns() -> u64 {
    let t = clock_gettime(ClockId::Monotonic);
    t.tv_sec as u64 * SECOND_NS + t.tv_nsec as u64
}

/// Whether the host is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    Asked,
    /// It does not know the message.
    Refuses,
    /// The trace runs without the lock.
    Free,
}

/// Drop it before the window.
pub struct Link {
    display: Option<Display>,
    phase: Phase,
    host: Host,
    /// Presents so far.
    frame: u64,
    /// Taken from the decoder and not presented.
    picture: Option<Stamp>,
    told: Option<&'static str>,
    told_ns: u64,
    trace: Option<u64>,
}

impl Link {
    /// `frame_ns`: the stream's frame time. Never fails: without refresh
    /// times the host keeps its own clock. With `vsync` it does so too: SDL
    /// then waits for the picture before, so pictures queue, and one that
    /// comes earlier waits longer.
    pub fn open(window: &Window, vsync: bool, frame_ns: f64) -> Link {
        let display = if vsync {
            Err("V-Sync queues the pictures".to_owned())
        } else {
            Display::open(window)
        };
        let display = display
            .inspect_err(|e| eprintln!("podstage-play: frames follow the host's clock: {e}"))
            .ok();
        let trace = std::env::var(TRACE).unwrap_or_default();
        Link {
            display,
            phase: Phase::new(frame_ns),
            host: if trace == "free" {
                Host::Free
            } else {
                Host::Asked
            },
            frame: 0,
            picture: None,
            told: None,
            told_ns: 0,
            trace: (!trace.is_empty() && trace != "0").then_some(0),
        }
    }

    /// A picture came from the decoder.
    pub fn picture(&mut self, stamp: Stamp) {
        self.phase.decoded(stamp);
        self.picture = Some(stamp);
    }

    /// SDL presents next.
    pub fn before(&mut self) {
        self.frame += 1;
        if let Some(d) = &mut self.display {
            d.before(self.frame);
        }
    }

    /// SDL presented what [`Link::before`] announced.
    pub fn after(&mut self) {
        self.phase.presented(self.frame, self.picture.take());
        if let Some(d) = &mut self.display {
            d.after(self.frame, now_ns());
        }
    }

    /// Every turn of the main loop while the stream runs.
    pub fn turn(&mut self, window: &Window) {
        let now = now_ns();
        let Some(display) = &mut self.display else {
            return;
        };
        match display.signs() {
            Ok(signs) => signs.into_iter().for_each(|s| self.phase.sign(s)),
            Err(e) => {
                eprintln!("podstage-play: the display's refresh times ended: {e}");
                self.display = None;
                if self.phase.state() == State::Following {
                    self.send(Message::Release);
                }
                return;
            }
        }
        if self.phase.due(now) {
            if !display.names_rate()
                && let Some(ns) = nominal_ns(window)
            {
                self.phase.sign(Sign::Rate(ns));
            }
            let name = display.name();
            if let Some(message) = self.phase.turn(now) {
                self.send(message);
            }
            self.tell(now);
            self.trace(now, name);
        }
    }

    fn send(&mut self, message: Message) {
        if matches!(self.host, Host::Refuses | Host::Free) {
            return;
        }
        let release = message == Message::Release;
        // One that was not sent is lost like any datagram: the next follows.
        if ffi::send_extension(MESSAGE, &message.body(), release) == Some(false) {
            self.host = Host::Refuses;
        }
    }

    fn words(&self) -> Option<&'static str> {
        match (self.host, self.phase.state()) {
            (Host::Free, _) => Some("the host's clock: the trace asks for it"),
            (Host::Refuses, _) => Some("the host's clock: it takes no refresh times"),
            (_, State::Waiting) => None,
            (_, State::Following) => Some("the display"),
            (_, State::Free(why)) => Some(match why {
                Why::Rate => "the host's clock: the display's rate does not fit the stream's",
                Why::Loose => "the host's clock: the display has no fixed refresh",
                Why::Unsteady => "the host's clock: the display's refresh is not steady",
                Why::Behind => "the host's clock: the display is more than two refreshes behind",
                Why::Stopped => "the host's clock: the display names no shown picture",
            }),
        }
    }

    fn tell(&mut self, now: u64) {
        let words = self.words();
        if words.is_some()
            && words != self.told
            && (self.told.is_none() || now >= self.told_ns + QUIET_NS)
        {
            eprintln!("podstage-play: frames follow {}", words.unwrap_or_default());
            (self.told, self.told_ns) = (words, now);
        }
    }

    fn trace(&mut self, now: u64, display: &str) {
        let Some(next) = self.trace else {
            // The figures pile up until they are taken.
            self.phase.second();
            return;
        };
        if now < next {
            return;
        }
        self.trace = Some(now + SECOND_NS - SECOND_NS / 10);
        let lock = match (self.host, self.phase.state()) {
            (Host::Free, _) => "off",
            (Host::Refuses, _) => "refused",
            (_, State::Waiting) => "waiting",
            (_, State::Following) => "on",
            (_, State::Free(Why::Rate)) => "rate",
            (_, State::Free(Why::Loose)) => "loose",
            (_, State::Free(Why::Unsteady)) => "unsteady",
            (_, State::Free(Why::Stopped)) => "stopped",
            (_, State::Free(Why::Behind)) => "behind",
        };
        eprintln!("{}", trace_line(self.phase.second(), display, lock));
    }
}

/// The nominal refresh of the window's display. X11 events carry none.
fn nominal_ns(window: &Window) -> Option<f64> {
    let mode = window.get_display().ok()?.get_mode().ok()?;
    let (n, d) = (mode.refresh_rate_numerator, mode.refresh_rate_denominator);
    let hz = if n > 0 && d > 0 {
        f64::from(n) / f64::from(d)
    } else {
        f64::from(mode.refresh_rate)
    };
    (hz >= 1.0).then_some(1e9 / hz)
}

/// `-` for what the second did not show.
fn trace_line(mut second: Second, display: &str, lock: &str) -> String {
    let ms = |ns: Option<f64>| ns.map_or("-".to_owned(), |ns| format!("{:.1}", ns / 1e6));
    let waits = &mut second.waits;
    waits.sort_by(f64::total_cmp);
    let wait = |p| (!waits.is_empty()).then(|| slack::percentile(waits, p));
    let report = second.report.unwrap_or_default();
    let of = |v: i64| second.report.is_some().then_some(v as f64);
    let hz = second
        .period_ns
        .map_or("-".to_owned(), |ns| format!("{:.3}", 1e9 / ns));
    format!(
        "podstage-play: trace {display} wait_ms={} p95_ms={} shown={} doubled={} skipped={} \
         hz={hz} lock={lock} lead_ms={} target_ms={:.1} spread_ms={} deadline_ms={}",
        ms(wait(0.5)),
        ms(wait(0.95)),
        waits.len(),
        second.doubled,
        second.skipped,
        ms(of(i64::from(report.lead_ns))),
        second.report.map_or(slack::MARGIN_NS, |r| {
            slack::target(f64::from(r.spread_ns), f64::from(r.period_ns))
        }) / 1e6,
        ms(of(i64::from(report.spread_ns))),
        ms(second.deadline_ns),
    )
}

#[cfg(test)]
mod tests {
    use super::super::Report;
    use super::*;

    #[test]
    fn a_trace_line_names_every_figure() {
        let second = Second {
            waits: vec![9e6, 7e6, 8e6],
            doubled: 1,
            skipped: 2,
            period_ns: Some(1e9 / 59.951),
            report: Some(Report {
                frames: 30,
                period_ns: 16_680_289,
                lead_ns: -400_000,
                spread_ns: 12_000_000,
            }),
            deadline_ns: Some(3.24e6),
        };
        assert_eq!(
            trace_line(second, "x11", "on"),
            "podstage-play: trace x11 wait_ms=8.0 p95_ms=9.0 shown=3 doubled=1 skipped=2 \
             hz=59.951 lock=on lead_ms=-0.4 target_ms=3.0 spread_ms=12.0 deadline_ms=3.2"
        );
        assert_eq!(
            trace_line(Second::default(), "wayland", "waiting"),
            "podstage-play: trace wayland wait_ms=- p95_ms=- shown=0 doubled=0 skipped=0 \
             hz=- lock=waiting lead_ms=- target_ms=2.0 spread_ms=- deadline_ms=-"
        );
    }
}

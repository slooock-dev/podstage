//! The figures of the `stats` line and the overlay, counted over one second.

use std::time::Duration;

use podstage_sdlui::tr;

use crate::events::Event;
use crate::hdr::Color;
use crate::slow::Second;

/// Counts of the running second. Units and decode times come from the
/// library's decoder thread, presented pictures from the main loop.
#[derive(Debug, Default)]
pub struct Counters {
    /// Frame number of the newest unit, across seconds.
    last: Option<i32>,
    received: u32,
    lost: u32,
    decoded: u32,
    decode_us: u64,
    /// The newest unit's time on the way, off by the two clocks' distance,
    /// across seconds.
    way_us: Option<i64>,
    late_us: i64,
    host_us: u64,
}

impl Counters {
    /// A unit arrived. A frame number that skips counts the frames between
    /// as lost; one that goes back (a reordered or restarted stream) counts
    /// nothing.
    pub fn unit(&mut self, number: i32) {
        if let Some(last) = self.last
            && number > last
        {
            self.lost = self.lost.saturating_add((number - last - 1) as u32);
        }
        if self.last.is_none_or(|last| number > last) {
            self.last = Some(number);
        }
        self.received = self.received.saturating_add(1);
    }

    /// The times of the unit that arrived. How much longer it was on the way
    /// than the one before is the network's alone: what the game or the host
    /// took is in both ends.
    pub fn timed(&mut self, arrived_us: u64, captured_us: u64, host_us: u64) {
        let way = arrived_us as i64 - captured_us.saturating_add(host_us) as i64;
        if let Some(before) = self.way_us {
            self.late_us = self.late_us.max(way - before);
        }
        self.way_us = Some(way);
        self.host_us = self.host_us.saturating_add(host_us);
    }

    /// A picture came out `us` after its unit was complete.
    pub fn decoded(&mut self, us: u64) {
        self.decoded = self.decoded.saturating_add(1);
        self.decode_us = self.decode_us.saturating_add(us);
    }

    /// The second that ends now, as [`slow`](crate::slow) judges it; asked
    /// before [`take`](Self::take).
    pub fn second(&self, presented: u32, elapsed: Duration) -> Second {
        let secs = elapsed.as_secs_f64().max(0.001);
        let rate = |n: u32| f64::from(n) / secs;
        let mean = |us: u64, n: u32| us as f64 / f64::from(n.max(1)) / 1000.0;
        Second {
            sent: rate(self.received + self.lost),
            lost: rate(self.lost),
            decoded: rate(self.decoded),
            shown: rate(presented),
            decode_ms: mean(self.decode_us, self.decoded),
            host_ms: mean(self.host_us, self.received),
            late_ms: self.late_us as f64 / 1000.0,
        }
    }

    /// The `stats` event of the second that ends now, `presented` pictures
    /// shown in `elapsed`; counting starts again.
    pub fn take(&mut self, presented: u32, elapsed: Duration, rtt_ms: Option<u32>) -> Event {
        let secs = elapsed.as_secs_f64().max(0.001);
        let decode_ms = if self.decoded == 0 {
            0.0
        } else {
            self.decode_us as f64 / f64::from(self.decoded) / 1000.0
        };
        let frames = self.received + self.lost;
        let loss_pct = if frames == 0 {
            0.0
        } else {
            f64::from(self.lost) * 100.0 / f64::from(frames)
        };
        *self = Counters {
            last: self.last,
            way_us: self.way_us,
            ..Counters::default()
        };
        Event::Stats {
            fps: round(f64::from(presented) / secs, 1),
            decode_ms: round(decode_ms, 2),
            rtt_ms: rtt_ms.unwrap_or(0),
            loss_pct: round(loss_pct, 1),
        }
    }
}

fn round(v: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (v * k).round() / k
}

/// The overlay's line for a `stats` event; empty for any other. `color`: what
/// the picture of an HDR stream holds, named at its end.
pub fn line(lang: &str, stats: &Event, color: Option<Color>) -> String {
    let Event::Stats {
        fps,
        decode_ms,
        rtt_ms,
        loss_pct,
    } = stats
    else {
        return String::new();
    };
    let (fps, decode, rtt, loss) = (
        format!("{fps:.0}"),
        format!("{decode_ms:.1}"),
        rtt_ms.to_string(),
        format!("{loss_pct:.1}"),
    );
    let line = tr(
        lang,
        "{fps} fps, decode {decode} ms, round trip {rtt} ms, loss {loss} %",
        &[
            ("fps", &fps),
            ("decode", &decode),
            ("rtt", &rtt),
            ("loss", &loss),
        ],
    );
    match color {
        Some(Color { pq: true, .. }) => format!("{line}, HDR"),
        Some(Color { ten_bit: true, .. }) => format!("{line}, {}", tr(lang, "10 bit", &[])),
        _ => line,
    }
}

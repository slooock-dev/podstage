//! The figures of the `stats` line and the overlay, counted over one second.

use std::time::Duration;

use podstage_sdlui::tr;

use crate::events::Event;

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

    /// A picture came out `us` after its unit was complete.
    pub fn decoded(&mut self, us: u64) {
        self.decoded = self.decoded.saturating_add(1);
        self.decode_us = self.decode_us.saturating_add(us);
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

/// The overlay's line for a `stats` event; empty for any other.
pub fn line(lang: &str, stats: &Event) -> String {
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
    tr(
        lang,
        "{fps} fps, decode {decode} ms, round trip {rtt} ms, loss {loss} %",
        &[
            ("fps", &fps),
            ("decode", &decode),
            ("rtt", &rtt),
            ("loss", &loss),
        ],
    )
}

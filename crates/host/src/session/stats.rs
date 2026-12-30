//! The figures of `stats.json`: the engine's stream events summed over one
//! second, the link from the engine's status.

use std::time::Duration;

use podstage_proto::host::Codec;
use podstage_proto::session_files::{StatsFile, StreamInfo};

use crate::engine::{Event, Link};

/// The stream events since the last [`Counter::take`], and the totals.
#[derive(Debug, Default)]
pub struct Counter {
    frames: u64,
    bytes: u64,
    total: Duration,
    gpu: Duration,
    gpu_frames: u64,
    frames_total: u64,
    key_frames_total: u64,
    stream: Option<StreamInfo>,
    /// A frame of the current stream went out.
    first_frame: bool,
    /// Video packets sent since the last take.
    packets: u64,
    /// The link's missing packets at the last take.
    missing_before: u64,
    /// The link's lost frames at the last take.
    lost_before: u64,
    /// The current stream's last frame went out whole (to a browser): its
    /// client reports no packet loss.
    whole_frames: bool,
}

impl Counter {
    pub fn new() -> Counter {
        Counter::default()
    }

    pub fn record(&mut self, event: Event) {
        match event {
            Event::Started(info) => {
                self.stream = Some(info);
                self.first_frame = false;
                self.whole_frames = false;
            }
            Event::Frame(frame) => {
                self.frames += 1;
                self.frames_total += 1;
                self.packets = self
                    .packets
                    .saturating_add(u64::try_from(frame.packets).unwrap_or(u64::MAX));
                self.bytes = self
                    .bytes
                    .saturating_add(u64::try_from(frame.bytes).unwrap_or(u64::MAX));
                self.total += frame.total;
                if let Some(gpu) = frame.gpu_encode {
                    self.gpu += gpu;
                    self.gpu_frames += 1;
                }
                if frame.key {
                    self.key_frames_total += 1;
                }
                self.first_frame = true;
                self.whole_frames = frame.packets == 0;
            }
            Event::Stopped => {
                self.stream = None;
                self.first_frame = false;
                self.whole_frames = false;
            }
        }
    }

    /// The stream's codec once its first frame went out.
    pub fn codec(&self) -> Option<Codec> {
        self.stream
            .as_ref()
            .filter(|_| self.first_frame)
            .and_then(|s| s.codec.known())
    }

    /// The figures since the last take, taken at `at` (Unix seconds), with the
    /// engine's `link` (none while no streams run). Loss: the larger of two
    /// shares of this second's video, at most 100 %: the packets the client
    /// reported missing (its FEC status) against the packets sent, and the
    /// frames it reported lost (its reference frame invalidations, or, where it
    /// sends none, the frames it drops for each key frame request) against the
    /// frames sent. Each share alone misses a kind of loss and reads 0 on a link
    /// that has only that kind: a frame of which no packet came sends no FEC
    /// status, and a frame FEC repaired is no lost frame. The larger share
    /// counts a frame both report once. Frames that go out whole (to a browser)
    /// carry no packets and get no report: the loss reads 0 and is marked
    /// unmeasured, which the service shows as not measured instead of 0 %.
    pub fn take(&mut self, at: u64, link: Option<Link>) -> StatsFile {
        let mean = |sum: Duration, n: u64| {
            if n == 0 {
                0.0
            } else {
                sum.as_secs_f64() * 1000.0 / n as f64
            }
        };
        let loss_percent = link.map(|link| {
            // A new stream session counts from 0 again.
            let since = |now: u64, before: u64| now.checked_sub(before).unwrap_or(now);
            let missing = since(link.packets_missing, self.missing_before);
            let lost = since(link.frames_lost, self.lost_before);
            self.missing_before = link.packets_missing;
            self.lost_before = link.frames_lost;
            share(missing, self.packets).max(share(lost, self.frames))
        });
        if link.is_none() {
            self.missing_before = 0;
            self.lost_before = 0;
        }
        let stats = StatsFile {
            at,
            fps: self.frames as f64,
            bitrate_kbps: self.bytes as f64 * 8.0 / 1000.0,
            encode_ms: mean(self.total, self.frames),
            gpu_encode_ms: (self.gpu_frames > 0).then(|| mean(self.gpu, self.gpu_frames)),
            frames_total: self.frames_total,
            key_frames_total: self.key_frames_total,
            round_trip_ms: link
                .and_then(|l| l.round_trip)
                .map(|rtt| rtt.as_secs_f64() * 1000.0),
            loss_percent,
            stream: self.stream.clone(),
            loss_unmeasured: self.whole_frames,
        };
        self.frames = 0;
        self.packets = 0;
        self.bytes = 0;
        self.total = Duration::ZERO;
        self.gpu = Duration::ZERO;
        self.gpu_frames = 0;
        stats
    }
}

/// `part` of `whole` in percent, at most 100; a part of nothing is 100.
fn share(part: u64, whole: u64) -> f64 {
    match (part, whole) {
        (0, _) => 0.0,
        (_, 0) => 100.0,
        (part, whole) => (part as f64 * 100.0 / whole as f64).min(100.0),
    }
}

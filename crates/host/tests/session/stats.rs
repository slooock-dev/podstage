//! The loss figure of `stats.json`: the larger of the shares of the
//! second's video packets the client reported missing and of its frames the
//! client reported lost, and whether the client reports any.

use std::time::Duration;

use podstage_host::engine::{Event, Frame, Link};
use podstage_host::session::stats::Counter;
use podstage_proto::host::Codec;
use podstage_proto::session_files::{Chroma, DynamicRange, StreamInfo};
use podstage_testkit::covers;

fn frame(packets: usize) -> Event {
    Event::Frame(Frame {
        bytes: 40_000,
        total: Duration::from_millis(3),
        gpu_encode: None,
        key: false,
        packets,
    })
}

fn link(packets_missing: u64, frames_lost: u64) -> Option<Link> {
    Some(Link {
        round_trip: Some(Duration::from_millis(4)),
        frames_lost,
        packets_missing,
    })
}

fn info() -> StreamInfo {
    StreamInfo {
        width: 1280,
        height: 800,
        fps: 60,
        bitrate: 20_000_000,
        codec: Codec::Hevc.into(),
        dynamic_range: DynamicRange::Sdr.into(),
        chroma: Chroma::Yuv420.into(),
    }
}

fn second(c: &mut Counter, frames: usize, packets: usize) {
    for _ in 0..frames {
        c.record(frame(packets));
    }
}

#[test]
fn loss_is_the_share_of_video_packets_the_client_reports_missing() {
    covers!("F-HST-10");
    let mut c = Counter::new();
    // 600 packets; the client reported 6 missing.
    second(&mut c, 60, 10);
    assert_eq!(c.take(1, link(6, 0)).loss_percent, Some(1.0));
    // No new report: nothing missing in this second.
    second(&mut c, 60, 10);
    assert_eq!(c.take(2, link(6, 0)).loss_percent, Some(0.0));
    // Reports without a packet sent: at most 100.
    assert_eq!(c.take(3, link(9, 0)).loss_percent, Some(100.0));
    // A new stream session counts from 0 again.
    second(&mut c, 10, 10);
    assert_eq!(c.take(4, link(2, 0)).loss_percent, Some(2.0));
    // Frames to a browser carry no packets and no report.
    second(&mut c, 60, 0);
    assert_eq!(c.take(5, link(2, 0)).loss_percent, Some(0.0));
    // No streams: no figure.
    assert_eq!(c.take(6, None).loss_percent, None);
}

#[test]
fn frames_lost_without_missing_packets_show_as_loss() {
    covers!("F-HST-10");
    let mut c = Counter::new();
    // 60 frames; the client invalidated 3 and reported no packet missing:
    // a frame of which no packet came sends no FEC status.
    second(&mut c, 60, 10);
    assert_eq!(c.take(1, link(0, 3)).loss_percent, Some(5.0));
    // No new report: nothing lost in this second.
    second(&mut c, 60, 10);
    assert_eq!(c.take(2, link(0, 3)).loss_percent, Some(0.0));
    // Both reports in one second: the larger share, so a frame both
    // count is not counted twice. 6 of 600 packets and 6 of 60 frames.
    second(&mut c, 60, 10);
    assert_eq!(c.take(3, link(6, 9)).loss_percent, Some(10.0));
    // 30 of 600 packets and 1 of 60 frames.
    second(&mut c, 60, 10);
    assert_eq!(c.take(4, link(36, 10)).loss_percent, Some(5.0));
    // Lost frames without a frame sent: at most 100.
    assert_eq!(c.take(5, link(36, 11)).loss_percent, Some(100.0));
    // A new stream session counts from 0 again.
    second(&mut c, 40, 10);
    assert_eq!(c.take(6, link(0, 2)).loss_percent, Some(5.0));
    // No streams: no figure, and the next stream counts from 0.
    assert_eq!(c.take(7, None).loss_percent, None);
    second(&mut c, 60, 10);
    assert_eq!(c.take(8, link(0, 3)).loss_percent, Some(5.0));
}

#[test]
fn loss_of_frames_sent_whole_is_not_measured() {
    covers!("F-HST-10");
    let mut c = Counter::new();
    // Packetized frames: the client reports its loss.
    second(&mut c, 60, 10);
    assert!(!c.take(1, link(0, 0)).loss_unmeasured);
    // Frames a browser gets whole: no packet can be reported missing.
    second(&mut c, 60, 0);
    let stats = c.take(2, link(0, 0));
    assert!(stats.loss_unmeasured);
    assert_eq!(stats.loss_percent, Some(0.0));
    // A second without frames keeps the stream's kind.
    assert!(c.take(3, link(0, 0)).loss_unmeasured);
    // A new stream starts measured until its frames say otherwise.
    c.record(Event::Started(info()));
    assert!(!c.take(4, link(0, 0)).loss_unmeasured);
    second(&mut c, 60, 0);
    c.record(Event::Stopped);
    assert!(!c.take(5, None).loss_unmeasured);
}

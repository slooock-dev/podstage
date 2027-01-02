//! What the client tells the host of the picture's packets: nothing of its
//! own accord, when each came where the host may lower the bitrate. The host
//! is the one of `support/host.rs`.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use podstage_play::arrivals::Arrivals;
use podstage_play::conn::{Connection, Session, StreamOptions};
use podstage_play::video::Ffmpeg;
use podstage_testkit::covers;

#[path = "support/host.rs"]
mod host;
mod support;

use host::{AUDIO, CONTROL, FakeHost, Packet, VIDEO, announced, picture};

/// The handshake of a stream without the switch, the host's ports by name.
const HANDSHAKE: &str = include_str!("fixtures/handshake.txt");
/// The control messages of a stream without the switch: the periodic ping,
/// input, a key frame asked, the start. The last one tells of a frame with a
/// packet missing, which a busy machine can cause.
const MESSAGES: [u16; 5] = [0x0200, 0x0206, 0x0302, 0x0307, 0x5502];
/// The arrival report.
const REPORT: u16 = 0x5547;
const WAIT: Duration = podstage_testkit::wait::LIVENESS;
/// Between two frames.
const FRAME: Duration = Duration::from_millis(5);
/// The library has one stream per process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

/// What a stream brought the host.
struct Heard {
    handshake: String,
    messages: Vec<(u16, Vec<u8>)>,
}

/// Streams from `host` with `options`, each frame one packet and its spare,
/// until `enough` of the messages and the number of frames. The ids of a
/// sealed stream wrap early.
fn stream(
    host: &FakeHost,
    options: StreamOptions,
    enough: impl Fn(&[(u16, Vec<u8>)], u32) -> bool,
) -> Heard {
    let session = Arc::new(Session::new(Box::new(|| {}), false, Ffmpeg::default()));
    let connection = Connection::start(host.config(options), session.clone()).expect("a thread");
    let handshake = host.handshake();
    let sealed = announced(&handshake, "x-ss-general.encryptionEnabled") as u32 & VIDEO != 0;
    let size = announced(&handshake, "x-nv-video[0].packetSize");
    let (_, client) = host.video.recv_from(&mut [0; 64]).expect("a ping");
    let deadline = Instant::now() + WAIT;
    while session.news().connected.is_none() {
        assert!(Instant::now() < deadline, "no stream");
        thread::sleep(FRAME);
    }
    let key = sealed.then(|| host.key());
    let mut messages = Vec::new();
    let mut frame = 0;
    while !enough(&messages, frame) {
        assert!(Instant::now() < deadline, "{} messages", messages.len());
        let sequence = (2 * frame) as u16;
        frame += 1;
        for spare in [false, true] {
            let sequence = sequence + u16::from(spare);
            let packet = Packet {
                frame,
                sequence,
                counter: 0xFFF0 + u64::from(sequence),
                spare,
            };
            let data = packet.datagram(&picture(0xaa), size, key.as_ref());
            host.video.send_to(&data, client).expect("sent");
        }
        if let Some(key) = &key {
            // One that does not open counts for nothing, or whoever sends
            // it could steer the bitrate.
            let ahead = Packet {
                frame,
                sequence,
                counter: 0xFFF0 + u64::from(sequence) + 300,
                spare: false,
            };
            let mut data = ahead.datagram(&picture(0xaa), size, Some(key));
            *data.last_mut().expect("a byte") ^= 1;
            host.video.send_to(&data, client).expect("sent");
        }
        thread::sleep(FRAME);
        messages.extend(host.messages.try_iter());
    }
    connection.close();
    Heard {
        handshake: handshake.concat().replace('\r', ""),
        messages,
    }
}

/// Without the switch a stream is the one of a client that has none: the
/// same handshake byte for byte, and no message of another type while the
/// picture comes.
#[test]
fn test_without_the_switch_the_client_sends_what_it_always_sent() {
    covers!("F-PLY-17");
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let host = FakeHost::start(CONTROL | VIDEO | AUDIO, Some(true));
    let heard = stream(&host, StreamOptions::default(), |_, frames| frames == 100);
    assert_eq!(heard.handshake, HANDSHAKE);
    assert!(!heard.messages.is_empty());
    for (kind, _) in &heard.messages {
        assert!(MESSAGES.contains(kind), "{kind:#06x}");
    }
}

/// With the switch the host hears of every packet once, the spare ones of
/// complete frames included: left out, they would read as lost and the host
/// would lower the bitrate of a clean network, silently. All else stays as
/// it is, the bitrate asked included.
#[test]
fn test_with_the_switch_the_host_hears_of_every_packet() {
    covers!("F-PLY-17");
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let reports = |messages: &[(u16, Vec<u8>)]| -> Vec<Vec<u8>> {
        let of = messages.iter().filter(|(kind, _)| *kind == REPORT);
        of.map(|(_, body)| body.clone()).collect()
    };
    for offered in [CONTROL | VIDEO | AUDIO, CONTROL | AUDIO] {
        let sealed = offered & VIDEO != 0;
        let host = FakeHost::start(offered, Some(sealed));
        let options = StreamOptions {
            adaptive_bitrate: true,
            ..Default::default()
        };
        let heard = stream(&host, options, |messages, _| reports(messages).len() >= 4);
        let first: u16 = if sealed { 0xFFF0 } else { 0 };
        let mut next = None;
        for (n, report) in reports(&heard.messages).iter().enumerate() {
            let count = u16_at(report, 2);
            let base = u16_at(report, 4);
            assert_eq!(base, next.unwrap_or(first), "sealed {sealed}, report {n}");
            assert!(
                !times(report).contains(&LOST),
                "sealed {sealed}: {report:?}"
            );
            next = Some(base.wrapping_add(count));
        }
        if sealed {
            assert_eq!(heard.handshake, HANDSHAKE);
        }
    }
}

const LOST: u16 = 0xFFFF;
const TOO_LATE: u16 = 0xFFFE;
const SKIPPED: u8 = 1;

fn u16_at(report: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([report[at], report[at + 1]])
}

/// When each packet of a report came, in units of 4 us from its first.
fn times(report: &[u8]) -> Vec<u16> {
    report[20..].chunks(2).map(|c| u16_at(c, 0)).collect()
}

/// A lost packet, one out of order, the wrap of the ids and one that came
/// after its report, as the bytes `podstage-host`'s test reads with the
/// stream library's own parser.
#[test]
fn test_the_reports_are_the_bytes_the_host_reads() {
    covers!("F-PLY-17");
    let mut a = Arrivals::default();
    let came = [
        (0xFFFE, 1_000_000),
        (1, 1_000_400),
        (0xFFFF, 1_000_800),
        (2, 1_050_000),
        // The report above called it lost.
        (0, 1_051_000),
        (3, 1_060_000),
        (4, 1_101_000),
    ];
    let reports: Vec<String> = came
        .iter()
        .filter_map(|&(id, at)| a.packet(id, at))
        .map(|report| report.iter().map(|b| format!("{b:02x}")).collect())
        .collect();
    let want: Vec<&str> = include_str!("fixtures/arrivals.txt").lines().collect();
    assert_eq!(reports, want);
}

/// A report holds at most 480 packets, and a jump in the ids ends it.
#[test]
fn test_a_burst_and_a_jump_end_a_report() {
    covers!("F-PLY-17");
    let mut a = Arrivals::default();
    for id in 0..480 {
        assert_eq!(a.packet(id, 1_000), None);
    }
    let r = a.packet(481, 1_001).expect("a full report");
    assert_eq!((r[1], u16_at(&r, 2)), (0, 480));
    // 480 is missing: the next report starts with it.
    let r = a.packet(5_000, 300_000).expect("a report before the jump");
    assert_eq!((u16_at(&r, 4), times(&r)), (480, vec![LOST, 0]));
    let r = a.packet(5_001, 700_000).expect("a report");
    assert_eq!((r[1], u16_at(&r, 4)), (SKIPPED, 5_000));
    assert_eq!(times(&r), [0, TOO_LATE]);
    // A jump right after a report: nothing was collected, and the host
    // refuses a report of nothing.
    assert_eq!(a.packet(9_000, 700_010), None);
    let r = a.packet(9_001, 800_000).expect("a report");
    assert_eq!((r[1], u16_at(&r, 2), u16_at(&r, 4)), (SKIPPED, 2, 9_000));
    assert_eq!(r[8..12], 3u32.to_le_bytes());
}

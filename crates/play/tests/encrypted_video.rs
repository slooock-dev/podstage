//! The encrypted picture through moonlight-common-c: taken where the host
//! offers it, plain from an older host, and no stream where the ticket
//! promises it and the offer does not arrive. The host is a handshake, a
//! control stream and a video socket on loopback; its packets have the
//! layout of the stream library's packetizer.

use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use aes_gcm::Aes128Gcm;
use podstage_play::conn::{Connection, Session, StreamOptions};
use podstage_play::events::{End, Exit, Reason};
use podstage_play::ffi::{self, Callbacks, OpusConfig, Unit};
use podstage_play::video::Ffmpeg;
use podstage_testkit::covers;

#[path = "support/host.rs"]
mod host;
mod support;

use host::{AUDIO, CONTROL, FIRST, FakeHost, HOST_TENTHS, Packet, VIDEO, announced, picture};

const WAIT: Duration = podstage_testkit::wait::LIVENESS;
/// What sealing adds in front of a packet: iv(12), frame number(4), tag(16).
const PREFIX: usize = 32;
/// The library has one stream per process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

/// Passes on the pictures and the host's time for each.
struct Receiver(mpsc::Sender<(Vec<u8>, u64)>);

impl Callbacks for Receiver {
    fn peak(&self, _: u32) {}
    fn video_setup(&self, _: i32, _: i32, _: i32, _: i32) -> bool {
        true
    }
    fn video_submit(&self, unit: Unit) -> bool {
        let _ = self.0.send((unit.data, unit.host_us));
        true
    }
    fn video_cleanup(&self) {}
    fn audio_init(&self, _: &OpusConfig) -> bool {
        true
    }
    fn audio_sample(&self, _: Option<&[u8]>) {}
    fn audio_cleanup(&self) {}
    fn unsealed(&self) {}
    fn stage_failed(&self, _: &str, _: i32) {}
    fn started(&self) {}
    fn terminated(&self, _: i32) {}
    fn rumble(&self, _: u16, _: u16, _: u16) {}
    fn motion(&self, _: u16, _: u8, _: u16) {}
    fn extension(&self, _: u16, _: &[u8]) {}
    fn arrived(&self, _: u16, _: u64) {}
}

/// How a stream that must not run ends, before the client asks for the
/// picture.
fn refused(host: &FakeHost) -> End {
    let session = Arc::new(Session::new(Box::new(|| {}), false, Ffmpeg::default()));
    let config = host.config(StreamOptions::default());
    let connection = Connection::start(config, session.clone()).expect("a thread");
    let deadline = Instant::now() + WAIT;
    let end = loop {
        let news = session.news();
        assert!(news.connected.is_none(), "the stream runs");
        if let Some(end) = news.end {
            break end;
        }
        assert!(Instant::now() < deadline, "neither stream nor end");
        thread::sleep(Duration::from_millis(5));
    };
    connection.close();
    host.video.set_nonblocking(true).expect("nonblocking");
    let asked = host.video.recv_from(&mut [0; 64]);
    assert!(asked.is_err(), "the client asked for the picture");
    end
}

/// Streams from `host` what `packets` makes of the key and the announced
/// size, and gives the announced ciphers, the size and the first picture.
fn stream(
    host: &FakeHost,
    packets: impl Fn(&Aes128Gcm, usize) -> Vec<Vec<u8>>,
) -> (u32, usize, Vec<u8>) {
    let (shown, shows) = mpsc::channel();
    let config = host.config(StreamOptions::default());
    ffi::start(&config, Arc::new(Receiver(shown))).expect("the stream");
    let handshake = host.handshake();
    let enabled = announced(&handshake, "x-ss-general.encryptionEnabled") as u32;
    let size = announced(&handshake, "x-nv-video[0].packetSize");
    let (_, client) = host.video.recv_from(&mut [0; 64]).expect("a ping");
    for packet in packets(&host.key(), size) {
        host.video.send_to(&packet, client).expect("sent");
    }
    let (picture, host_us) = shows.recv_timeout(WAIT).expect("a picture");
    assert_eq!(host_us, u64::from(HOST_TENTHS) * 100);
    ffi::stop().expect("the stream ran");
    (enabled, size, picture)
}

/// The sealed picture arrives; a changed packet and a plain one do not take
/// its place. The datagram keeps its size: the prefix comes off the payload.
#[test]
fn test_the_picture_comes_sealed_where_the_host_offers_it() {
    covers!("F-PLY-15");
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let host = FakeHost::start(CONTROL | VIDEO | AUDIO, Some(true));
    let (enabled, size, shown) = stream(&host, |key, size| {
        let mut changed = FIRST.datagram(&picture(0xaa), size, Some(key));
        *changed.last_mut().expect("a byte") ^= 1;
        let plain = FIRST.datagram(&picture(0xbb), size, None);
        let second = Packet {
            counter: 1,
            ..FIRST
        };
        let good = second.datagram(&picture(0xcc), size, Some(key));
        assert_eq!(good.len(), 1392 + 16);
        vec![changed, plain, good]
    });
    assert_eq!((enabled, size), (CONTROL | VIDEO | AUDIO, 1392 - PREFIX));
    // The packet's zero padding is trimmed to the announced length.
    assert_eq!(shown[..picture(0xcc).len()], picture(0xcc));
}

/// A host from before the cipher (0.13) offers none for the picture and its
/// ticket says nothing: the stream is the one of before.
#[test]
fn test_a_host_without_the_cipher_streams_plain() {
    covers!("F-PLY-15");
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    for sealed in [None, Some(false)] {
        let host = FakeHost::start(CONTROL | AUDIO, sealed);
        let (enabled, size, shown) = stream(&host, |_, size| {
            vec![FIRST.datagram(&picture(0xdd), size, None)]
        });
        assert_eq!((enabled, size), (CONTROL | AUDIO, 1392), "{sealed:?}");
        assert_eq!(shown[..picture(0xdd).len()], picture(0xdd), "{sealed:?}");
    }
}

/// The ticket says sealed and a cipher is missing in the offer the client
/// reads: somebody struck it on the way. The stream ends with an end of its
/// own before the client asks for a picture or sends an input.
#[test]
fn test_a_struck_offer_ends_the_stream() {
    covers!("F-PLY-15");
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    for offered in [CONTROL | AUDIO, CONTROL | VIDEO, VIDEO | AUDIO, 0] {
        let end = refused(&FakeHost::start(offered, Some(true)));
        let ended = (end.reason, end.exit);
        assert_eq!(ended, (Reason::Error, Exit::Unsealed), "offer {offered}");
    }
}

/// The host refuses an ANNOUNCE that asks for less than this client takes:
/// somebody changed it on the way, and the client says the same as for a
/// struck offer. Another refusal names its code.
#[test]
fn test_a_request_changed_on_the_way_ends_as_a_struck_offer() {
    covers!("F-PLY-15");
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    for (status, exit) in [
        ("406 Not Acceptable", Exit::Unsealed),
        ("500 Internal Server Error", Exit::Connect),
    ] {
        let host = FakeHost::answering(CONTROL | VIDEO | AUDIO, Some(true), status);
        let end = refused(&host);
        assert_eq!((end.reason, end.exit), (Reason::Error, exit), "{status}");
    }
}

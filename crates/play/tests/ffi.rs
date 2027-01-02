//! The bounds the ffi module keeps itself: Opus decodes only into room for
//! a whole frame, and start and stop of the one stream run in the library's
//! order. No GPU, no display; the host is a local listener.

use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use podstage_play::conn::StreamConfig;
use podstage_play::ffi::{self, Callbacks, Opus, OpusConfig, Unit};
use podstage_play::ticket;
use podstage_sdlui::sdl3;
use podstage_testkit::covers;

const FIXTURE: &str = include_str!("fixtures/ticket.json");
const WAIT: Duration = podstage_testkit::wait::LIVENESS;

const STEREO: OpusConfig = OpusConfig {
    rate: 48_000,
    channels: 2,
    streams: 1,
    coupled: 1,
    samples_per_frame: 240,
    mapping: [0, 1, 0, 0, 0, 0, 0, 0],
};

/// The device's thread asks for whole frames, and no more once the sink is
/// gone.
#[test]
fn the_sink_asks_for_sound_until_it_is_dropped() {
    covers!("F-PLY-11");
    sdl3::hint::set("SDL_AUDIO_DRIVER", "dummy");
    let sdl = sdl3::init().expect("sdl");
    let _audio = sdl.audio().expect("audio");
    let (tx, rx) = mpsc::channel();
    let sink = ffi::Sink::open(48_000, 2, move |out| {
        out.fill(0);
        let _ = tx.send(out.len());
    })
    .expect("sink");
    for _ in 0..3 {
        let samples = rx.recv_timeout(WAIT).expect("the device pulls");
        assert!(samples > 0 && samples.is_multiple_of(2), "{samples}");
    }
    drop(sink);
    // The sender goes with the callback's state: what is queued drains and
    // the channel ends.
    let deadline = Instant::now() + WAIT;
    while rx.recv_timeout(WAIT).is_ok() {
        assert!(Instant::now() < deadline, "the callback runs on");
    }
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn opus_refuses_a_short_buffer() {
    covers!("F-PLY-03");
    let mut opus = Opus::new(&STEREO).expect("decoder");
    assert_eq!(opus.buffer_len(), 480);
    let mut short = vec![0i16; 479];
    let e = opus.decode(None, &mut short).expect_err("a short buffer");
    assert!(e.contains("479") && e.contains("480"), "{e}");
    assert!(short.iter().all(|&s| s == 0), "nothing written");
    let mut room = vec![0i16; 480];
    assert_eq!(
        opus.decode(None, &mut room),
        Ok(240),
        "a lost packet is concealed"
    );

    for bad in [
        OpusConfig {
            channels: 9,
            ..STEREO
        },
        OpusConfig {
            channels: 0,
            ..STEREO
        },
        OpusConfig {
            samples_per_frame: 0,
            ..STEREO
        },
        OpusConfig {
            samples_per_frame: 5761,
            ..STEREO
        },
    ] {
        assert!(Opus::new(&bad).is_err(), "{bad:?}");
    }
}

/// A receiver that takes nothing.
struct Nothing;

impl Callbacks for Nothing {
    fn peak(&self, _: u32) {}
    fn video_setup(&self, _: i32, _: i32, _: i32, _: i32) -> bool {
        false
    }
    fn video_submit(&self, _: Unit) -> bool {
        false
    }
    fn video_cleanup(&self) {}
    fn audio_init(&self, _: &OpusConfig) -> bool {
        false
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

/// The only test here that starts a stream: the slot is process-wide.
#[test]
fn start_and_stop_keep_their_order() {
    covers!("F-PLY-03");
    let e = ffi::stop().expect_err("nothing started");
    assert!(e.contains("idle"), "{e}");

    // Takes RTSP connections; answers none and closes them once `hang_up`.
    let host = TcpListener::bind("127.0.0.1:0").expect("listener");
    let port = host.local_addr().expect("addr").port();
    let hang_up = Arc::new(AtomicBool::new(false));
    let (accepted, got) = mpsc::channel();
    let h = hang_up.clone();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for conn in host.incoming().flatten() {
            if h.load(Ordering::Acquire) {
                held.clear();
                continue;
            }
            held.push(conn);
            let _ = accepted.send(());
        }
    });
    let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    v["address"] = "127.0.0.1".into();
    v["rtsp_port"] = port.into();
    let cfg = StreamConfig::from_ticket(&ticket::parse(v.to_string().as_bytes()).expect("ticket"));

    let c = cfg.clone();
    let first = std::thread::spawn(move || ffi::start(&c, Arc::new(Nothing)));
    got.recv_timeout(WAIT).expect("the RTSP connection");
    let e = ffi::start(&cfg, Arc::new(Nothing)).expect_err("a second start");
    assert!(e.contains("starting"), "{e}");
    let e = ffi::stop().expect_err("a stop while the start runs");
    assert!(e.contains("starting"), "{e}");

    hang_up.store(true, Ordering::Release);
    // Wakes the accept loop; the held connection closes with it.
    let _ = std::net::TcpStream::connect(("127.0.0.1", port));
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(first.join());
    });
    let failed = rx
        .recv_timeout(WAIT)
        .expect("the start returns")
        .expect("no panic");
    assert!(failed.is_err(), "the host hung up");
    assert!(
        ffi::stop().is_err(),
        "a failed start leaves nothing to stop"
    );
}

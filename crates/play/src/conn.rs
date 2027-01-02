//! The connection: its settings from the ticket, the state the library's
//! threads share with the main loop, and the thread that connects.

use std::fmt;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use podstage_proto::host::beside::{TO_CLIENT, ToClient, read};
use podstage_proto::stream::AudioLayout;

use crate::arrivals::{self, Arrivals};
use crate::audio::Player;
use crate::cursor;
use crate::events::{Codec, End, Event};
use crate::ffi::{self, Callbacks, OpusConfig, Picture, Unit, consts};
use crate::hdr::{self, Color};
use crate::phase::{self, Stamp};
use crate::slow::Second;
use crate::stats::Counters;
use crate::ticket::{NativeTicket, REDACTED};
use crate::video::{Chain, Ffmpeg, Open, Step, automatic};

pub use podstage_proto::api::default_bitrate_kbps;

/// UDP payload on a LAN, and across the internet (Moonlight's values).
const PACKET_LOCAL: u32 = 1392;
const PACKET_REMOTE: u32 = 1024;
/// A running handshake that does not stop this long after the interrupt is
/// left to the process exit (an RTSP read waits up to 15 s).
const GRACE: Duration = Duration::from_secs(2);
/// The host's answer (RTSP) to an ANNOUNCE that asks for less encryption
/// than this client takes: something on the way changed it.
const WEAKENED: i32 = 406;

/// Messages of the session's cursor that wait for the main loop, at most: a
/// host that floods the client fills no more. The main loop takes them ten
/// times a second or more.
const CURSORS: usize = 64;
/// The same for what it says about a device beside another; it says it once a
/// second.
const TOLD: usize = 16;

/// Everything `LiStartConnection` needs, from the ticket. Its `Debug`
/// leaves key and IV out.
#[derive(Clone, PartialEq, Eq)]
pub struct StreamConfig {
    /// The one address of every stream.
    pub address: String,
    /// `rtsp://address:port`, v6 in brackets: the library takes the RTSP
    /// port from here.
    pub rtsp_url: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The display rate the launch carries, hundredths of a frame per second.
    pub refresh_x100: u32,
    /// What the host gives the stream at most.
    pub bitrate_kbps: u32,
    /// The host hears of each packet's arrival and may go below
    /// `bitrate_kbps` on a bad network.
    pub adaptive_bitrate: bool,
    pub packet_size: u32,
    /// Internet rather than LAN: smaller packets, and the host knows.
    pub remote: bool,
    /// `MAKE_AUDIO_CONFIGURATION(channels, mask)`.
    pub audio_config: i32,
    /// `VIDEO_FORMAT_*` the client decodes.
    pub video_formats: i32,
    /// The host's `SCM_*` mask.
    pub codecs: u32,
    pub key: [u8; 16],
    /// The key id big-endian, then zeros.
    pub iv: [u8; 16],
    /// The ticket's: a handshake without all three ciphers ends the start.
    pub sealed: bool,
}

/// What the command line changes of the ticket's stream; each `None` keeps
/// the stream without it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamOptions {
    /// kbit/s, within [`podstage_proto::api::BITRATE_KBPS`]; none: the
    /// default for the ticket's mode.
    pub bitrate_kbps: Option<u32>,
    /// The host may lower the bitrate on a bad network.
    pub adaptive_bitrate: bool,
    /// The one codec asked; none: the automatic choice below.
    pub codec: Option<Codec>,
    /// 2, 6 or 8 with Moonlight's channel mask; none: the ticket's.
    pub audio_channels: Option<u8>,
}

impl StreamOptions {
    /// Without a chosen codec: the one [`automatic`] finds, if any.
    pub fn automatic<O: Open>(mut self, decoders: &O, host: u32) -> StreamOptions {
        self.codec = self.codec.or_else(|| automatic(decoders, host));
        self
    }
}

impl StreamConfig {
    /// The time of one frame at the rate the launch asks for.
    pub fn frame_ns(&self) -> f64 {
        1e11 / f64::from(self.refresh_x100.max(1))
    }

    pub fn from_ticket(t: &NativeTicket) -> StreamConfig {
        StreamConfig::from_ticket_with(t, &StreamOptions::default(), &Codec::ALL)
    }

    /// The ticket's stream with `options`, asking only codecs `decoders`
    /// (those this device decodes, for an HDR ticket at 10 bit) names. A
    /// chosen codec the ticket's host mask or `decoders` lacks falls back to
    /// the automatic choice: asked alone, the connect would fail.
    pub fn from_ticket_with(
        t: &NativeTicket,
        options: &StreamOptions,
        decoders: &[Codec],
    ) -> StreamConfig {
        let address = t.address.to_string();
        let rtsp_url = match t.address {
            IpAddr::V4(_) => format!("rtsp://{address}:{}", t.rtsp_port),
            IpAddr::V6(_) => format!("rtsp://[{address}]:{}", t.rtsp_port),
        };
        let remote = !is_local(t.address);
        let mut iv = [0; 16];
        iv[..4].copy_from_slice(&t.keys.key_id.to_be_bytes());
        // 4:2:0 only, and 8 bit but for HDR. The library prefers AV1 over
        // HEVC over H.264, and AV1 decodes in software only where FFmpeg has
        // libdav1d: offered automatically only where H.264 and HEVC are not
        // common.
        let decodes = |codec: Codec| decoders.contains(&codec);
        let (mut video_formats, mut preferred) = (0, 0);
        if decodes(Codec::H264) {
            video_formats |= consts::VIDEO_H264;
            preferred |= consts::SCM_MASK_H264;
        }
        if decodes(Codec::Hevc) {
            video_formats |= consts::VIDEO_H265;
            preferred |= consts::SCM_MASK_HEVC;
        }
        if decodes(Codec::Av1) && t.codecs & preferred == 0 && t.codecs & consts::SCM_AV1_MAIN8 != 0
        {
            video_formats |= consts::VIDEO_AV1_MAIN8;
        }
        let chosen = options.codec.map(|codec| {
            let (host, format) = match codec {
                Codec::H264 => (consts::SCM_H264, consts::VIDEO_H264),
                Codec::Hevc => (consts::SCM_HEVC, consts::VIDEO_H265),
                Codec::Av1 => (consts::SCM_AV1_MAIN8, consts::VIDEO_AV1_MAIN8),
            };
            (codec, host, format)
        });
        match chosen {
            _ if t.hdr => video_formats = hdr::formats(options.codec, decoders, t.codecs),
            Some((codec, ..)) if !decodes(codec) => {
                eprintln!(
                    "podstage-play: no software decoder of this build decodes the chosen codec"
                );
            }
            Some((_, host, format)) if t.codecs & host != 0 => video_formats = format,
            Some(_) => eprintln!("podstage-play: the host does not encode the chosen codec"),
            None => {}
        }
        let (channels, mask) = match options.audio_channels {
            Some(n) => (n, AudioLayout::of_channels(n).mask()),
            None => (t.audio.channels, t.audio.mask),
        };
        let bitrate_kbps = options
            .bitrate_kbps
            .unwrap_or_else(|| default_bitrate_kbps(t.mode.width, t.mode.height, t.mode.fps));
        StreamConfig {
            address,
            rtsp_url,
            width: t.mode.width,
            height: t.mode.height,
            fps: t.mode.fps,
            refresh_x100: t.fps_millihz.map_or(t.mode.fps * 100, |m| (m + 5) / 10),
            bitrate_kbps,
            adaptive_bitrate: options.adaptive_bitrate,
            packet_size: if remote { PACKET_REMOTE } else { PACKET_LOCAL },
            remote,
            audio_config: ((mask as i32) << 16) | (i32::from(channels) << 8) | 0xCA,
            video_formats,
            codecs: t.codecs,
            key: t.keys.key,
            iv,
            sealed: t.sealed,
        }
    }
}

impl fmt::Debug for StreamConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamConfig")
            .field("address", &self.address)
            .field("rtsp_url", &self.rtsp_url)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("fps", &self.fps)
            .field("refresh_x100", &self.refresh_x100)
            .field("bitrate_kbps", &self.bitrate_kbps)
            .field("adaptive_bitrate", &self.adaptive_bitrate)
            .field("packet_size", &self.packet_size)
            .field("remote", &self.remote)
            .field("audio_config", &self.audio_config)
            .field("video_formats", &self.video_formats)
            .field("codecs", &self.codecs)
            .field("key", &REDACTED)
            .field("iv", &REDACTED)
            .field("sealed", &self.sealed)
            .finish()
    }
}

/// Loopback, private, link-local and unique local addresses.
fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_local(IpAddr::V4(v4)),
            None => {
                let first = v6.segments()[0];
                v6.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
            }
        },
    }
}

/// What changed since the main loop last looked.
#[derive(Default)]
pub struct News {
    /// The stream runs: the `connected` event.
    pub connected: Option<Event>,
    pub end: Option<End>,
    /// Pad index, low and high motor.
    pub rumble: Vec<(u16, u16, u16)>,
    /// Pad index, a `LI_MOTION_TYPE_*`, how often a second the host wants
    /// it; 0 for no more.
    pub motion: Vec<(u16, u8, u16)>,
    /// Of the session's cursor, at most [`CURSORS`].
    pub cursor: Vec<cursor::Message>,
    /// A message of the cursor did not read.
    pub cursor_unread: bool,
    /// The brightest of the PQ pictures from now on ([`hdr::peak`]).
    pub peak: Option<u32>,
    /// About a device beside another, in the host's order, at most
    /// [`TOLD`].
    pub told: Vec<ToClient>,
}

#[derive(Default)]
struct Notes {
    setup: Option<Event>,
    news: News,
}

/// The size to cut each picture to ([`Picture::cut`]), for AV1.
type Cut = Option<(u32, u32)>;

/// The state the library's threads share with the main loop. A panic in a
/// holder of one of its locks does not poison the others' view: every lock
/// takes the data as it is.
pub struct Session {
    wake: Box<dyn Fn() + Send + Sync>,
    /// A wake is on its way; later ones are dropped until the main loop
    /// looks again.
    pending: AtomicBool,
    /// SDL's audio runs.
    sound: bool,
    /// The decoders a stream opens, on the presenter's devices.
    decoders: Ffmpeg,
    notes: Mutex<Notes>,
    video: Mutex<Option<(Chain<Ffmpeg>, Cut)>>,
    picture: Mutex<Option<(Picture, Stamp)>>,
    /// Pictures decoded so far.
    pictures: AtomicU64,
    audio: Mutex<Option<Player>>,
    counters: Mutex<Counters>,
    arrivals: Mutex<Arrivals>,
    /// What the newest picture of an HDR stream holds.
    color: Mutex<Option<Color>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    /// `wake` makes the main loop look; it runs on the library's threads.
    pub fn new(wake: Box<dyn Fn() + Send + Sync>, sound: bool, decoders: Ffmpeg) -> Session {
        Session {
            wake,
            pending: AtomicBool::new(false),
            sound,
            decoders,
            notes: Mutex::default(),
            video: Mutex::default(),
            picture: Mutex::default(),
            pictures: AtomicU64::new(0),
            audio: Mutex::default(),
            counters: Mutex::default(),
            arrivals: Mutex::default(),
            color: Mutex::default(),
        }
    }

    fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }

    /// The main loop looks now: the next change wakes it again.
    pub fn rearm(&self) {
        self.pending.store(false, Ordering::Release);
    }

    /// The first end stands.
    fn end(&self, end: End) {
        lock(&self.notes).news.end.get_or_insert(end);
        self.wake();
    }

    pub fn news(&self) -> News {
        std::mem::take(&mut lock(&self.notes).news)
    }

    /// The newest decoded picture; older ones were dropped.
    pub fn picture(&self) -> Option<(Picture, Stamp)> {
        lock(&self.picture).take()
    }

    /// What the newest picture of an HDR stream holds; `None` for an SDR
    /// stream.
    pub fn color(&self) -> Option<Color> {
        *lock(&self.color)
    }

    fn colored(&self, color: Color) {
        if lock(&self.color).replace(color) != Some(color) {
            eprintln!("podstage-play: the pictures are {color:?} now");
        }
    }

    /// Nothing decodes the stream.
    fn undecoded(&self, detail: String) {
        self.end(if self.decoders.hdr {
            End::hdr(detail)
        } else {
            End::decode(detail)
        });
    }

    /// The second that ends now and its `stats` event.
    pub fn stats(&self, presented: u32, elapsed: Duration) -> (Second, Event) {
        let mut counters = lock(&self.counters);
        let second = counters.second(presented, elapsed);
        (second, counters.take(presented, elapsed, ffi::rtt_ms()))
    }
}

impl Callbacks for Session {
    fn video_setup(&self, format: i32, width: i32, height: i32, fps: i32) -> bool {
        let codec = if format & consts::VIDEO_MASK_AV1 != 0 {
            Codec::Av1
        } else if format & consts::VIDEO_MASK_H265 != 0 {
            Codec::Hevc
        } else {
            Codec::H264
        };
        let Some(chain) = Chain::new(self.decoders.share(), codec) else {
            self.undecoded(format!("no decoder opens the {codec:?} stream"));
            return false;
        };
        eprintln!("podstage-play: {codec:?} on {:?}", chain.kind());
        let (width, height) = (width.max(0) as u32, height.max(0) as u32);
        let cut = (codec == Codec::Av1).then_some((width, height));
        *lock(&self.video) = Some((chain, cut));
        lock(&self.notes).setup = Some(Event::Connected {
            codec,
            width,
            height,
            fps: fps.max(0) as u32,
        });
        true
    }

    fn video_submit(&self, mut unit: Unit) -> bool {
        {
            let mut counters = lock(&self.counters);
            counters.unit(unit.number);
            counters.timed(unit.enqueued_us, unit.captured_us, unit.host_us);
        }
        let (step, cut) = match lock(&self.video).as_mut() {
            Some((chain, cut)) => (chain.submit(&mut unit.data, unit.idr), *cut),
            None => return true,
        };
        match step {
            Step::Picture(mut p) => {
                if let Some((width, height)) = cut {
                    p.cut(width, height);
                }
                if self.decoders.hdr {
                    self.colored(p.color());
                }
                let took = ffi::now_us().saturating_sub(unit.enqueued_us);
                lock(&self.counters).decoded(took);
                let stamp = Stamp {
                    number: self.pictures.fetch_add(1, Ordering::Relaxed),
                    captured_us: unit.captured_us,
                    decoded_ns: phase::now_ns(),
                };
                *lock(&self.picture) = Some((p, stamp));
                self.wake();
                true
            }
            Step::Nothing => true,
            Step::NeedIdr => false,
            Step::Exhausted(detail) => {
                self.undecoded(detail);
                false
            }
        }
    }

    fn video_cleanup(&self) {
        *lock(&self.video) = None;
    }

    fn audio_init(&self, opus: &OpusConfig) -> bool {
        match Player::new(opus, self.sound) {
            Ok(p) => {
                *lock(&self.audio) = Some(p);
                true
            }
            Err(e) => {
                eprintln!("podstage-play: {e}");
                false
            }
        }
    }

    fn audio_sample(&self, packet: Option<&[u8]>) {
        if let Some(p) = lock(&self.audio).as_mut() {
            p.play(packet);
        }
    }

    fn audio_cleanup(&self) {
        *lock(&self.audio) = None;
    }

    fn unsealed(&self) {
        self.end(End::unsealed());
    }

    fn stage_failed(&self, stage: &str, code: i32) {
        self.end(if code == WEAKENED {
            End::unsealed()
        } else {
            End::connect(format!("stage {stage} failed ({code})"))
        });
    }

    fn started(&self) {
        let mut n = lock(&self.notes);
        n.news.connected = n.setup.take();
        drop(n);
        self.wake();
    }

    fn terminated(&self, code: i32) {
        self.end(if code == consts::GRACEFUL {
            End::host("the host ended the stream")
        } else {
            End::connect(format!("the connection broke ({code})"))
        });
    }

    fn rumble(&self, pad: u16, low: u16, high: u16) {
        lock(&self.notes).news.rumble.push((pad, low, high));
        self.wake();
    }

    fn motion(&self, pad: u16, kind: u8, rate_hz: u16) {
        lock(&self.notes).news.motion.push((pad, kind, rate_hz));
        self.wake();
    }

    fn peak(&self, nits: u32) {
        lock(&self.notes).news.peak = Some(nits);
        self.wake();
    }

    fn extension(&self, kind: u16, body: &[u8]) {
        if kind == TO_CLIENT {
            let told = &mut lock(&self.notes).news.told;
            if let Some(message) = read(body).filter(|_| told.len() < TOLD) {
                told.push(message);
                self.wake();
            }
            return;
        }
        if !matches!(kind, cursor::LOOK | cursor::STATE) {
            return;
        }
        let message = cursor::read(kind, body);
        let news = &mut lock(&self.notes).news;
        match message {
            None => news.cursor_unread = true,
            Some(message) => {
                // Only the last of several states in a row counts.
                if matches!(message, cursor::Message::State(_))
                    && matches!(news.cursor.last(), Some(cursor::Message::State(_)))
                {
                    news.cursor.pop();
                }
                if news.cursor.len() < CURSORS {
                    news.cursor.push(message);
                }
            }
        }
        self.wake();
    }

    fn arrived(&self, id: u16, at_us: u64) {
        let report = lock(&self.arrivals).packet(id, at_us);
        if let Some(report) = report {
            // Sent once: the reports are numbered, and the host goes on
            // after one that is missing.
            ffi::send_extension(arrivals::REPORT, &report, false);
        }
    }
}

/// The thread that runs the handshake, and the stream after it.
pub struct Connection {
    /// Ends with true when the handshake succeeded.
    thread: Option<JoinHandle<bool>>,
}

impl Connection {
    pub fn start(cfg: StreamConfig, session: Arc<Session>) -> Result<Connection, String> {
        let thread = thread::Builder::new()
            .name("connect".to_owned())
            .spawn(move || match ffi::start(&cfg, session.clone()) {
                Ok(()) => true,
                Err(e) => {
                    session.end(End::connect(e));
                    false
                }
            })
            .map_err(|e| format!("cannot start the connection: {e}"))?;
        Ok(Connection {
            thread: Some(thread),
        })
    }

    /// Ends the stream. A handshake still running is interrupted and given
    /// [`GRACE`], then left to the process exit.
    pub fn close(mut self) {
        let Some(t) = self.thread.take() else { return };
        if !t.is_finished() {
            ffi::interrupt();
            let deadline = Instant::now() + GRACE;
            while !t.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
        }
        if !t.is_finished() {
            eprintln!("podstage-play: the handshake did not stop; the exit ends it");
            ffi::forget();
            return;
        }
        if let Ok(true) = t.join()
            && let Err(e) = ffi::stop()
        {
            eprintln!("podstage-play: {e}");
        }
    }
}

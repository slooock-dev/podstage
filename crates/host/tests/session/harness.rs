//! A streamer over a fake engine, in a thread of its own, and a client of
//! its `host.sock`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use moonshine_ui::stream::{ClientEvent, StreamLink, StreamParams, VideoCodec};
use podstage_host::engine::{
    BrowserStart, Engine, Event, Failed, Frame, Launch, Link, Phase, Resume, RtspStep, Status,
};
use podstage_host::session::gate::{LanRange, RtspGate};
use podstage_host::session::state::HOLD;
use podstage_host::session::{Options, Point, Probe, serve};
use podstage_proto::host::{Capabilities, Codec, ProbeProblem, StreamState};
use podstage_proto::session_files::{Chroma, DynamicRange, SessionFile, StatsFile, StreamInfo};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot};

pub const RTSP: u16 = 48210;
/// The streamer's clock at its start: Unix time 1800000000.
pub const START: u64 = 1_800_000_000;
pub const TICK: Duration = Duration::from_millis(40);
pub const WAIT: Duration = podstage_testkit::wait::LIVENESS;

/// The refreshes of a streamer's tick, one per tick after its look at the
/// engine and the clock.
pub struct Refreshes(std::sync::mpsc::Receiver<()>);

impl Refreshes {
    /// Returns after two refreshes from now. The first may come from a
    /// tick that looked before the call; the second looked after it, so
    /// the state has seen every change made before, the clock's included.
    pub fn two(&self) {
        while self.0.try_recv().is_ok() {}
        for _ in 0..2 {
            self.0.recv_timeout(WAIT).expect("a refresh of the tick");
        }
    }
}

/// What the fake engine was asked and what it reports. It refuses what
/// the stream library refuses, so a test cannot pass on an engine more
/// lenient than the real one.
#[derive(Debug, Default)]
pub struct Book {
    pub status: Option<Status>,
    pub launches: Vec<Launch>,
    pub resumes: Vec<Resume>,
    pub cancels: usize,
    pub closed: bool,
    pub fail_launch: Option<Failed>,
    /// While set, a launch does not return.
    pub launch_held: bool,
    /// The engine calls in their order: `launch`, `launched` (the launch
    /// returned), `resume`, `cancel`, `browser`.
    pub calls: Vec<&'static str>,
    /// Each browser stream started or joined.
    pub browsers: Vec<BrowserStart>,
    /// The command ends of the browser links handed out, kept open.
    pub commands: Vec<mpsc::Receiver<ClientEvent>>,
}

pub struct FakeEngine {
    pub book: Mutex<Book>,
    events: broadcast::Sender<Event>,
    /// Why its probe found no codec; it then names codecs 0.
    no_codec: Option<ProbeProblem>,
}

impl FakeEngine {
    pub fn new() -> FakeEngine {
        FakeEngine {
            book: Mutex::new(Book::default()),
            events: broadcast::channel(64).0,
            no_codec: None,
        }
    }

    /// An engine whose probe found no codec, for `problem`.
    pub fn without_codec(problem: ProbeProblem) -> FakeEngine {
        FakeEngine {
            no_codec: Some(problem),
            ..FakeEngine::new()
        }
    }

    pub fn book(&self) -> std::sync::MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The streams run; the client last pinged `idle` ago.
    pub fn active(&self, idle: Duration) {
        self.book().status = Some(Status {
            phase: Phase::Active,
            client_idle: Some(idle),
            link: Some(Link {
                round_trip: Some(Duration::from_millis(4)),
                frames_lost: 0,
                packets_missing: 0,
            }),
        });
    }

    pub fn started(&self) {
        let _ = self.events.send(Event::Started(StreamInfo {
            width: 1280,
            height: 800,
            fps: 60,
            bitrate: 20_000_000,
            codec: Codec::Hevc.into(),
            dynamic_range: DynamicRange::Sdr.into(),
            chroma: Chroma::Yuv420.into(),
        }));
    }

    pub fn frame(&self) {
        let _ = self.events.send(Event::Frame(Frame {
            bytes: 40_000,
            total: Duration::from_millis(3),
            gpu_encode: None,
            key: false,
            packets: 30,
        }));
    }
}

impl Engine for FakeEngine {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            codecs: if self.no_codec.is_some() { 0 } else { 0x0101 },
            hdr: false,
            pyrowave: false,
            fps_millihz: false,
        }
    }

    fn no_codec(&self) -> Option<ProbeProblem> {
        self.no_codec.clone()
    }

    async fn launch(&self, launch: Launch) -> Result<(), Failed> {
        {
            let mut book = self.book();
            book.calls.push("launch");
            book.launches.push(launch);
            if book.status.is_some() {
                return Err(Failed {
                    status: 500,
                    text: "Session already initialized".to_owned(),
                });
            }
            if let Some(failed) = book.fail_launch.clone() {
                return Err(failed);
            }
        }
        // The library holds no session while the compositor and the app
        // start: no status, and a cancel finds nothing to stop.
        while self.book().launch_held {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut book = self.book();
        book.calls.push("launched");
        book.status = Some(Status {
            phase: Phase::Launched,
            client_idle: None,
            link: None,
        });
        Ok(())
    }

    /// New keys for a launched or an active session only, as the library
    /// with its launched-resume patch.
    async fn resume(&self, resume: Resume) -> Result<(), Failed> {
        let mut book = self.book();
        book.calls.push("resume");
        book.resumes.push(resume);
        match book.status.map(|s| s.phase) {
            Some(Phase::Launched | Phase::Active) => Ok(()),
            _ => Err(Failed {
                status: 400,
                text: "Failed to update session keys".to_owned(),
            }),
        }
    }

    /// A new session without one, as the library's `stream_to_browser`;
    /// it joins only a session a browser streamed last.
    async fn browser(&self, start: BrowserStart) -> Result<StreamLink, String> {
        let mut book = self.book();
        book.calls.push("browser");
        let last = book.calls.iter().rev().skip(1);
        let mut last = last.filter(|c| matches!(**c, "launched" | "resume" | "browser"));
        if book.status.is_some() && last.next() != Some(&"browser") {
            return Err("Another device streams now. Stop that stream first.".to_owned());
        }
        book.browsers.push(start.clone());
        book.status = Some(Status {
            phase: Phase::Active,
            client_idle: Some(Duration::ZERO),
            link: None,
        });
        let (commands, receiver) = mpsc::channel(16);
        book.commands.push(receiver);
        Ok(StreamLink {
            params: StreamParams {
                codec: VideoCodec::H264,
                hdr: false,
                width: start.mode.width,
                height: start.mode.height,
                fps: start.mode.fps,
                bitrate_kbps: 20_000,
                fec_percent: 20,
                audio_channels: 2,
                audio_streams: 1,
                audio_coupled_streams: 1,
                audio_mapping: vec![0, 1],
                audio_sample_rate: 48_000,
            },
            video: Box::pin(futures_util::stream::pending()),
            audio: Box::pin(futures_util::stream::pending()),
            events: Box::pin(futures_util::stream::pending()),
            commands,
        })
    }

    async fn cancel(&self) -> Result<(), String> {
        let mut book = self.book();
        book.calls.push("cancel");
        book.cancels += 1;
        book.status = None;
        Ok(())
    }

    async fn status(&self) -> Option<Status> {
        self.book().status
    }

    fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    async fn close(&self) {
        let mut book = self.book();
        book.closed = true;
        book.status = None;
    }

    async fn ended(&self) -> String {
        std::future::pending().await
    }
}

/// `session.json` with neutral values; `timeout` is `stream_timeout_s`.
pub fn session_file(share: &Path, timeout: u64) -> SessionFile {
    let text = serde_json::json!({
        "session": "stream-a",
        "started": 1_700_000_000u64,
        "address": "0.0.0.0",
        "ports": { "rtsp": RTSP, "video": 48208, "control": 48209, "audio": 48211 },
        "stream_timeout_s": timeout,
        "hdr": false,
        "surface": "bigpicture",
        "app": { "title": "Steam Big Picture", "command": ["/usr/local/bin/podstage-session-app"], "steam_integration": true },
        "share_dir": share.display().to_string(),
        "map_guest_addr": "169.254.1.2",
    });
    serde_json::from_value(text).expect("session file")
}

/// A UDP port on loopback nobody holds now.
fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .and_then(|s| s.local_addr())
        .expect("a free UDP port")
        .port()
}

pub struct Harness {
    pub dir: tempfile::TempDir,
    /// The streamer's `session.json`.
    pub file: SessionFile,
    pub engine: Arc<FakeEngine>,
    pub gate: Arc<RtspGate>,
    end: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<Result<(), String>>>,
    /// The streamer's clock in Unix seconds; only [`Harness::advance`]
    /// moves it.
    clock: Arc<AtomicU64>,
}

impl Harness {
    pub fn start(timeout: u64) -> Harness {
        Harness::start_in(tempfile::tempdir().expect("temp dir"), timeout)
    }

    /// A streamer whose share dir is `dir`, as the test prepared it.
    pub fn start_in(dir: tempfile::TempDir, timeout: u64) -> Harness {
        Harness::start_holding(dir, timeout, HOLD)
    }

    /// A streamer whose launches and resumes hold the session for `hold`.
    pub fn start_holding(dir: tempfile::TempDir, timeout: u64, hold: Duration) -> Harness {
        let file = session_file(dir.path(), timeout);
        Harness::start_with(dir, file, hold, None)
    }

    /// [`Harness::start_holding`] that reports each refresh of the tick on
    /// the receiver; [`Refreshes::two`] awaits a tick that saw a change.
    pub fn start_refreshing(timeout: u64, hold: Duration) -> (Harness, Refreshes) {
        let dir = tempfile::tempdir().expect("temp dir");
        let (refreshed, refreshes) = std::sync::mpsc::channel();
        let refreshed = Mutex::new(refreshed);
        let probe: Probe = Arc::new(move |point| {
            if let Point::Refresh(_) = point {
                let sender = refreshed.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = sender.send(());
            }
        });
        let file = session_file(dir.path(), timeout);
        let h = Harness::start_with(dir, file, hold, Some(probe));
        (h, Refreshes(refreshes))
    }

    /// A streamer that reports on the receiver each `cancel` it has counted
    /// and not yet run.
    pub fn start_cancelling(timeout: u64) -> (Harness, std::sync::mpsc::Receiver<()>) {
        let (arrived, arrivals) = std::sync::mpsc::channel();
        let arrived = Mutex::new(arrived);
        let probe: Probe = Arc::new(move |point| {
            if let Point::Cancelling = point {
                let sender = arrived.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = sender.send(());
            }
        });
        (Harness::start_probed(timeout, probe), arrivals)
    }

    /// A streamer that calls `probe` at its probe points.
    pub fn start_probed(timeout: u64, probe: Probe) -> Harness {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = session_file(dir.path(), timeout);
        Harness::start_with(dir, file, HOLD, Some(probe))
    }

    /// A streamer whose engine's probe found no codec, for `problem`.
    pub fn start_without_codec(problem: ProbeProblem) -> Harness {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = session_file(dir.path(), 60);
        let engine = FakeEngine::without_codec(problem);
        Harness::start_engine(dir, file, HOLD, None, engine, None)
    }

    /// A streamer with a browser port on loopback that admits pages of
    /// `origin`.
    pub fn start_browser(origin: &str) -> Harness {
        Harness::start_browser_holding(tempfile::tempdir().expect("temp dir"), origin, HOLD)
    }

    /// The same, whose tickets, launches and resumes hold the session for
    /// `hold`.
    pub fn start_browser_holding(dir: tempfile::TempDir, origin: &str, hold: Duration) -> Harness {
        let mut file = session_file(dir.path(), 60);
        file.address = Some("127.0.0.1".to_owned());
        file.ports.browser = Some(free_udp_port());
        file.browser_origins = vec![origin.to_owned()];
        Harness::start_with(dir, file, hold, None)
    }

    /// A streamer of a session on the LAN between the sessions, `lan` its
    /// address there, with the browser port of [`Harness::start_browser`].
    pub fn start_on_lan(lan: &str, origin: &str) -> Harness {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut file = session_file(dir.path(), 60);
        file.address = Some("127.0.0.1".to_owned());
        file.ports.browser = Some(free_udp_port());
        file.browser_origins = vec![origin.to_owned()];
        let lan = Some(LanRange::parse(lan).expect("a range"));
        Harness::start_engine(dir, file, HOLD, None, FakeEngine::new(), lan)
    }

    fn start_with(
        dir: tempfile::TempDir,
        file: SessionFile,
        hold: Duration,
        probe: Option<Probe>,
    ) -> Harness {
        Harness::start_engine(dir, file, hold, probe, FakeEngine::new(), None)
    }

    fn start_engine(
        dir: tempfile::TempDir,
        file: SessionFile,
        hold: Duration,
        probe: Option<Probe>,
        engine: FakeEngine,
        lan: Option<LanRange>,
    ) -> Harness {
        let engine = Arc::new(engine);
        let gate = Arc::new(RtspGate::new());
        let (end, ended) = oneshot::channel::<()>();
        let clock = Arc::new(AtomicU64::new(START));
        let read = clock.clone();
        let opts = Options {
            file: file.clone(),
            share: dir.path().to_path_buf(),
            tick: TICK,
            build: "test-build".to_owned(),
            hold,
            probe,
            lan,
            clock: Arc::new(move || read.load(Ordering::SeqCst)),
        };
        let (e, g) = (engine.clone(), gate.clone());
        let thread = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            runtime.block_on(serve(e, g, opts, async {
                let _ = ended.await;
            }))
        });
        let harness = Harness {
            dir,
            file,
            engine,
            gate,
            end: Some(end),
            thread: Some(thread),
            clock,
        };
        harness.until("the socket is bound", |h| h.socket().exists());
        harness
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.path().join("host.sock")
    }

    /// Moves the streamer's clock by `d` (whole seconds): a hold of the
    /// test ends only here.
    pub fn advance(&self, d: Duration) {
        self.clock.fetch_add(d.as_secs(), Ordering::SeqCst);
    }

    pub fn connect(&self) -> Client {
        let stream = UnixStream::connect(self.socket()).expect("connect host.sock");
        stream.set_read_timeout(Some(WAIT)).expect("read timeout");
        Client {
            reader: BufReader::new(stream.try_clone().expect("clone")),
            writer: stream,
        }
    }

    /// A client past `hello`.
    pub fn greeted(&self) -> Client {
        let mut client = self.connect();
        let answer = client.ask(r#"{"type":"hello","id":1,"contract":3,"peer":"service"}"#);
        assert_eq!(answer["ok"], true, "{answer}");
        client
    }

    pub fn stream(&self) -> Option<StreamState> {
        let text = std::fs::read_to_string(self.dir.path().join("stream.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn stats(&self) -> Option<StatsFile> {
        let text = std::fs::read_to_string(self.dir.path().join("stats.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Waits until `stream.json` names `phase`.
    pub fn until_phase(&self, phase: &str) -> StreamState {
        self.until(&format!("stream.json says {phase}"), |h| {
            h.stream()
                .is_some_and(|s| serde_json::to_value(&s.state).is_ok_and(|v| v == phase))
        });
        self.stream().expect("stream.json")
    }

    pub fn until(&self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Prepares a launch from `device`; the answer.
    pub fn prepare(&self, client: &mut Client, id: u64, device: &str) -> Value {
        client.ask(&prepare_line(id, device, None))
    }

    /// Frames flow to a client that pinged just now, until the stream says
    /// streaming.
    pub fn stream_to_client(&self) {
        self.engine.active(Duration::ZERO);
        self.engine.started();
        self.until("stream.json says streaming", |h| {
            h.engine.frame();
            h.stream()
                .is_some_and(|s| serde_json::to_value(&s.state).is_ok_and(|v| v == "streaming"))
        });
    }

    pub fn admit(&self, peer: [u8; 4], step: RtspStep) -> bool {
        self.gate.admit(std::net::IpAddr::from(peer), &step)
    }

    /// Ends the streamer as SIGTERM does; its result.
    pub fn finish(mut self) -> Result<(), String> {
        if let Some(end) = self.end.take() {
            let _ = end.send(());
        }
        self.join()
    }

    /// Waits for the streamer to end by itself (`stop`).
    pub fn join(&mut self) -> Result<(), String> {
        let thread = self.thread.take().expect("streamer thread");
        let deadline = Instant::now() + WAIT;
        while !thread.is_finished() {
            assert!(Instant::now() < deadline, "the streamer did not end");
            thread::sleep(Duration::from_millis(10));
        }
        thread.join().expect("streamer thread panicked")
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(end) = self.end.take() {
            let _ = end.send(());
        }
    }
}

/// A `prepare` line; `app` replaces the session's app.
pub fn prepare_line(id: u64, device: &str, app: Option<Value>) -> String {
    let mut line = serde_json::json!({
        "type": "prepare",
        "id": id,
        "device": device,
        "app_id": 1,
        "mode": { "width": 1280, "height": 800, "fps": 60 },
        "keys": { "key": "000102030405060708090a0b0c0d0e0f", "key_id": 7 },
        "audio": { "channels": 2, "mask": 3 },
        "hdr": false,
        "peer": "192.0.2.60",
    });
    if let Some(app) = app {
        line["app"] = app;
    }
    line.to_string()
}

pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    pub fn send(&mut self, line: &str) {
        self.writer.write_all(line.as_bytes()).expect("send");
        self.writer.write_all(b"\n").expect("send");
    }

    /// Sends `line` as far as the streamer takes it: one that closes the
    /// connection midway leaves the rest unsent.
    pub fn send_lossy(&mut self, line: &str) {
        let _ = self.writer.write_all(line.as_bytes());
        let _ = self.writer.write_all(b"\n");
    }

    /// The next line; `None` at the end of the connection, also when the
    /// streamer closed it with bytes of ours unread (a reset).
    pub fn line(&mut self) -> Option<Value> {
        let mut buf = String::new();
        match self.reader.read_line(&mut buf) {
            Ok(0) => None,
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => None,
            Ok(_) => Some(serde_json::from_str(&buf).expect("a JSON line")),
            Err(e) => panic!("no line: {e}"),
        }
    }

    pub fn ask(&mut self, line: &str) -> Value {
        self.send(line);
        self.line().expect("an answer")
    }
}

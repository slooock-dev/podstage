//! The engine of the streamer's tests: it remembers what it was asked and
//! answers as the test says.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use moonshine_ui::stream::{ClientEvent, StreamLink, StreamParams, VideoCodec};
use podstage_host::engine::{
    BrowserStart, Engine, Event, Failed, Frame, Join, Joined, Launch, Link, Phase, Resume, Status,
};
use podstage_proto::host::beside::{Over, ToClient, ToHost, body, read};
use podstage_proto::host::{Capabilities, Codec, ProbeProblem, Sends};
use podstage_proto::session_files::{Chroma, DynamicRange, StreamInfo};
use tokio::sync::{broadcast, mpsc};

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
    /// returned), `resume`, `cancel`, `browser`, `join`, `part`.
    pub calls: Vec<&'static str>,
    /// Each device that joined beside the one that plays, and those there
    /// now.
    pub joins: Vec<Join>,
    pub joined: Vec<Joined>,
    /// What the client that plays was told, in order.
    pub told: Vec<ToClient>,
    /// What its player says to each question at once; None waits for
    /// [`FakeEngine::says`].
    pub answer: Option<bool>,
    /// It is not connected: nothing reaches it.
    pub deaf: bool,
    /// While set, telling it something does not return.
    pub tell_held: bool,
    /// Each device whose stream beside the one that plays was ended, and why.
    pub parted: Vec<(String, Option<Over>)>,
    /// Each browser stream started or joined.
    pub browsers: Vec<BrowserStart>,
    /// The command ends of the browser links handed out, kept open.
    pub commands: Vec<mpsc::Receiver<ClientEvent>>,
}

pub struct FakeEngine {
    pub book: Mutex<Book>,
    events: broadcast::Sender<Event>,
    says: broadcast::Sender<Vec<u8>>,
    /// Why its probe found no codec; it then names codecs 0.
    no_codec: Option<ProbeProblem>,
}

impl FakeEngine {
    pub fn new() -> FakeEngine {
        FakeEngine {
            book: Mutex::new(Book::default()),
            events: broadcast::channel(64).0,
            says: broadcast::channel(64).0,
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

    /// The client that plays says `message`.
    pub fn says(&self, message: ToHost) {
        let _ = self.says.send(body(&message));
    }

    /// The questions the player was asked: each id, name and what the device
    /// would send.
    pub fn questions(&self) -> Vec<(u64, String, Sends)> {
        let told = self.book().told.clone().into_iter();
        told.filter_map(|m| match m {
            ToClient::Ask { id, name, sends } => Some((id, name, sends)),
            _ => None,
        })
        .collect()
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
            own_guide: false,
            sealed: true,
            beside: true,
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

    async fn tell(&self, body: Vec<u8>) -> bool {
        let message: ToClient = read(&body).expect("a message the client knows");
        let answer = {
            let mut book = self.book();
            if book.deaf || !book.status.is_some_and(|s| s.phase == Phase::Active) {
                return false;
            }
            book.told.push(message.clone());
            book.answer
        };
        if let (ToClient::Ask { id, .. }, Some(allow)) = (message, answer) {
            self.says(ToHost::Answer { id, allow });
        }
        while self.book().tell_held {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        true
    }

    fn heard(&self) -> broadcast::Receiver<Vec<u8>> {
        self.says.subscribe()
    }

    /// Beside running streams only, and no second handshake at a time, as
    /// the library with its guest-beside patch.
    async fn join(&self, join: Join) -> Result<(), String> {
        let mut book = self.book();
        book.calls.push("join");
        let active = book.status.is_some_and(|s| s.phase == Phase::Active);
        let busy = (book.joined.iter()).any(|j| !j.connected && j.device != join.device);
        if !active || busy {
            return Err("the stream takes no second device now".to_owned());
        }
        book.joined.retain(|j| j.device != join.device);
        book.joined.push(Joined {
            device: join.device.clone(),
            connected: false,
        });
        book.joins.push(join);
        Ok(())
    }

    async fn joined(&self) -> Vec<Joined> {
        self.book().joined.clone()
    }

    async fn part(&self, device: &str, farewell: Vec<u8>) {
        let why = match read(&farewell) {
            Some(ToClient::Over(why)) => Some(why),
            _ => None,
        };
        let mut book = self.book();
        book.calls.push("part");
        book.joined.retain(|j| j.device != device);
        book.parted.push((device.to_owned(), why));
    }

    async fn cancel(&self) -> Result<(), String> {
        let mut book = self.book();
        book.joined.clear();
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

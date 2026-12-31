//! The session machinery of the stream library behind one trait, so the
//! streamer ([`crate::session`]) decides and the engine only executes: it
//! starts and ends the compositor and the app, takes new keys, reports
//! what runs and streams, and asks the streamer's gate about every RTSP
//! request. [`Moonshine`] is the real engine; the tests drive a fake one.

mod browser;
mod library;
mod preview;
pub mod probe;

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_shutdown::ShutdownManager;
use moonshine::ShutdownReason;
use moonshine::clients::Permissions;
use moonshine::config::Config;
use moonshine::gpu::GpuContext;
use moonshine::healthcheck::{PortCheck, probe_capabilities, run_healthcheck};
use moonshine::rtsp::RtspServer;
use moonshine::session::SessionKeyData;
use moonshine::session::manager::{SessionManager, SessionPhase, SessionSettings};
use moonshine::session::stream::audio::AudioChannels;
use moonshine::session::stream::video::{
    StreamEvent, VideoChromaSampling, VideoDynamicRange, VideoFormat,
};
use moonshine::webserver::{LaunchRequest, ResumeRequest, SessionBackend};
use moonshine_ui::stream::{StreamLink, StreamRequest};
use podstage_proto::host::{AppCommand, Audio, Capabilities, Codec, Mode, ProbeProblem};
use podstage_proto::session_files::{Chroma, DynamicRange, SessionFile, StreamInfo};
use tokio::sync::broadcast;

use crate::session::gate::RtspGate;

pub use library::{APP_HOME, AppEnv, MOUSE_KEYBOARD, SESSION_BUS, input_limit};
use library::{WSI_LAYER, application, library_config, manager_settings, start_line};

/// Where the engine is with its stream session; none at all is `None` in
/// [`Engine::status`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Created; compositor and app not started yet.
    Initialized,
    /// Compositor and app run; the client has not started the streams.
    Launched,
    /// The streams run.
    Active,
}

/// A look at the stream session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    /// Time since the client last pinged the control stream, while the
    /// streams run.
    pub client_idle: Option<Duration>,
    /// The client's link, while the streams run.
    pub link: Option<Link>,
}

/// The client's link as the control stream measured it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Link {
    /// None until an acknowledgement measured one, and while no client is
    /// connected.
    pub round_trip: Option<Duration>,
    /// Video frames the client reported lost since the streams started
    /// (its reference frame invalidations, each frame once, or, where it
    /// sends none, the frames it drops for each key frame request).
    pub frames_lost: u64,
    /// Video packets the client reported missing since the streams started
    /// (its frame FEC status: every packet of a dropped block, the gaps of
    /// a recovered one).
    pub packets_missing: u64,
}

/// One encoded and sent video frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub bytes: usize,
    /// Capture to sent.
    pub total: Duration,
    /// The GPU's encode time, where the video queue has timestamps.
    pub gpu_encode: Option<Duration>,
    pub key: bool,
    /// Packets sent for it, parity included; 0 for a frame a browser gets
    /// whole.
    pub packets: usize,
}

/// A video stream's start, frames and end, in that order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Started(StreamInfo),
    Frame(Frame),
    Stopped,
}

/// The input stream's AES key and its id, checked by the streamer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    pub key: [u8; 16],
    pub key_id: i64,
}

/// A launch: the app, the client's mode, keys and audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub app: AppCommand,
    pub app_id: i32,
    pub mode: Mode,
    pub keys: Keys,
    pub audio: Audio,
    pub hdr: bool,
    /// The client's identity, as the service named it.
    pub device: Option<String>,
}

/// New keys for the running stream session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resume {
    pub keys: Keys,
    pub audio: Audio,
    pub hdr: bool,
    pub device: Option<String>,
}

/// A browser stream to start or join: the page's request, with the
/// prepared launch's app, app id and mode in place of the page's.
#[derive(Debug, Clone)]
pub struct BrowserStart {
    pub page: StreamRequest,
    pub app: AppCommand,
    pub app_id: i32,
    pub mode: Mode,
}

/// A launch or resume the engine could not do: the HTTP status the head
/// maps it to and the text the client shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub status: u16,
    pub text: String,
}

/// One RTSP request, as the gate judges it. A SETUP names its stream
/// (`video`, `audio`, `control`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RtspStep {
    Options,
    Describe,
    Setup(String),
    Announce,
    Play,
    Other,
}

/// The stream library's session machinery. Every method answers for the
/// one stream session of this container.
pub trait Engine: Send + Sync + 'static {
    /// What this machine encodes, probed once at the start.
    fn capabilities(&self) -> Capabilities;
    /// Why that probe found no codec; None while it found one.
    fn no_codec(&self) -> Option<ProbeProblem>;
    /// Starts compositor and app at the client's mode; answers once the app
    /// runs, or with why it did not start.
    fn launch(&self, launch: Launch) -> impl Future<Output = Result<(), Failed>> + Send;
    /// Hands new keys to the running stream session.
    fn resume(&self, resume: Resume) -> impl Future<Output = Result<(), Failed>> + Send;
    /// Ends the stream session and its app; done also when none ran.
    fn cancel(&self) -> impl Future<Output = Result<(), String>> + Send;
    /// Streams to a browser: starts compositor and app without a stream
    /// session, or attaches the browser to the session a browser streamed
    /// last; why not, as the text the page shows.
    fn browser(
        &self,
        start: BrowserStart,
    ) -> impl Future<Output = Result<StreamLink, String>> + Send;
    fn status(&self) -> impl Future<Output = Option<Status>> + Send;
    /// Every stream event from now on.
    fn events(&self) -> broadcast::Receiver<Event>;
    /// Ends the stream session, the app and the engine itself, at exit.
    fn close(&self) -> impl Future<Output = ()> + Send;
    /// Resolves when the engine stopped by itself (its RTSP port could not
    /// be bound, a task of it died), with the reason. Nothing streams after
    /// that, so the streamer exits with an error.
    fn ended(&self) -> impl Future<Output = String> + Send;
}

/// The stream library, set up for one session: its session manager named
/// by the sid (the pad tag `moonshine/<sid>/`, the CUSE node
/// `moonshine-uinput-<sid>`, the PulseAudio folder) and its RTSP server
/// behind the streamer's gate. No GameStream HTTP, no mDNS: the head
/// serves those for every session.
pub struct Moonshine {
    manager: SessionManager,
    capabilities: Capabilities,
    no_codec: Option<ProbeProblem>,
    /// Parity shards per 100 data shards of the video.
    fec: u8,
    /// The session D-Bus address and the sandbox HOME every app gets
    /// ([`application`]).
    app: AppEnv,
    events: broadcast::Sender<Event>,
    shutdown: ShutdownManager<ShutdownReason>,
    _rtsp: RtspServer,
    _gpu: GpuContext,
}

impl Moonshine {
    /// Probes the GPU and bwrap, then starts the session manager and the
    /// RTSP server; `app` what the streamer was started with for its apps,
    /// `input` the most a client may send ([`input_limit`]). An error names
    /// what is missing; nothing streams then.
    pub async fn start(
        file: &SessionFile,
        gate: Arc<RtspGate>,
        app: AppEnv,
        input: u32,
    ) -> Result<Moonshine, String> {
        let config = library_config(file)?;
        let layer = std::path::Path::new(WSI_LAYER).exists();
        tracing::info!("{}", start_line(&file.app, layer));
        let gpu = GpuContext::new();
        tokio::task::spawn_blocking(moonshine::sandbox::check)
            .await
            .map_err(|e| format!("sandbox check: {e}"))??;
        let (probed, no_codec) = tokio::task::spawn_blocking({
            let config = config.clone();
            let gpu = gpu.clone();
            move || {
                probe::settle(probe_capabilities(Some(&config), &gpu), || {
                    run_healthcheck(Some(&config), &gpu, PortCheck::Skip)
                })
            }
        })
        .await
        .map_err(|e| format!("capability probe: {e}"))?;
        if !probed.dma_buf_supported {
            tracing::warn!(
                gpu = probed.gpu_name,
                "the probe found no DMA-BUF import: capture may fail"
            );
        }
        let capabilities = Capabilities {
            codecs: probed.supported_codecs,
            hdr: probed.hdr_supported && config.compositor.hdr,
            pyrowave: probed.pyrowave_supported,
            fps_millihz: true,
        };
        tracing::info!(?capabilities, gpu = probed.gpu_name, "capabilities probed");
        if let Some(problem) = &no_codec {
            tracing::error!(
                cause = ?problem.cause,
                detail = problem.detail,
                "the probe found no codec: nothing can stream, the start fails"
            );
        }

        if input & (Permissions::MOUSE | Permissions::KEYBOARD) == 0 {
            tracing::info!(
                "{MOUSE_KEYBOARD}=disabled: the clients' mouse and keyboard are dropped"
            );
        }

        let mut settings = manager_settings(&config, input);
        let home = app.home.as_ref().map(PathBuf::from);
        if let (Some((thumbnails, pictures)), Some(home)) = (preview::pictures(file), home) {
            tracing::info!(
                "preview: one picture every {} s",
                thumbnails.every.as_secs()
            );
            settings.thumbnails = Some(thumbnails);
            tokio::spawn(preview::keep(pictures, home));
        }
        let shutdown = ShutdownManager::<ShutdownReason>::new();
        let (manager, rtsp) = library(
            &config,
            settings,
            file.session.as_str(),
            capabilities.codecs,
            &gpu,
            &shutdown,
            gate,
        )
        .await?;
        let (events, _) = broadcast::channel(256);
        tokio::spawn(forward(manager.clone(), events.clone()));
        Ok(Moonshine {
            manager,
            capabilities,
            no_codec,
            fec: config.stream.video.fec_percentage,
            app,
            events,
            shutdown,
            _rtsp: rtsp,
            _gpu: gpu,
        })
    }
}

/// The library's session manager and its RTSP server. The gate on this
/// manager comes before any launch or browser stream can reach it: a
/// manager no gated server holds binds no client's streams to an address,
/// and the backend refuses only Moonlight launches on it, not a browser
/// stream. The input limit of `settings` lies within `Permissions::INPUT`
/// ([`input_limit`]); a wider one leaves the clipboard to the browser.
async fn library(
    config: &Config,
    settings: SessionSettings,
    session: &str,
    codecs: u32,
    gpu: &GpuContext,
    shutdown: &ShutdownManager<ShutdownReason>,
    gate: Arc<RtspGate>,
) -> Result<(SessionManager, RtspServer), String> {
    let manager = SessionManager::new(
        settings,
        config.address.clone(),
        session,
        gpu.clone(),
        shutdown.clone(),
    )
    .map_err(|()| "the session manager did not start".to_owned())?;
    let rtsp = RtspServer::with_gate(
        config.address.clone(),
        config.stream.port,
        config.stream.video.clone(),
        config.stream.audio.clone(),
        config.stream.control.clone(),
        manager.clone(),
        codecs,
        gpu.clone(),
        shutdown.clone(),
        Some(Arc::new(Gatekeeper(gate))),
    );
    Ok((manager, rtsp))
}

/// The library's stream events as the engine's.
async fn forward(manager: SessionManager, events: broadcast::Sender<Event>) {
    let (current, mut rx) = manager.join_stats();
    if let Some(info) = current {
        let _ = events.send(Event::Started(stream_info(&info)));
    }
    loop {
        let event = match rx.recv().await {
            Ok(StreamEvent::Started(info)) => Event::Started(stream_info(&info)),
            Ok(StreamEvent::Frame(f)) => Event::Frame(Frame {
                bytes: f.encoded_bytes,
                total: f.total,
                gpu_encode: f.gpu_encode,
                key: f.is_key_frame,
                packets: f.packets,
            }),
            Ok(StreamEvent::Stopped) => Event::Stopped,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let _ = events.send(event);
    }
}

fn stream_info(info: &moonshine::session::stream::video::StreamInfo) -> StreamInfo {
    StreamInfo {
        width: info.width,
        height: info.height,
        fps: info.fps,
        bitrate: u64::try_from(info.bitrate).unwrap_or(u64::MAX),
        codec: match info.video_format {
            VideoFormat::H264 => Codec::H264,
            VideoFormat::Hevc => Codec::Hevc,
            VideoFormat::Av1 => Codec::Av1,
            VideoFormat::PyroWave => Codec::Pyrowave,
        }
        .into(),
        dynamic_range: match info.dynamic_range {
            VideoDynamicRange::Sdr => DynamicRange::Sdr,
            VideoDynamicRange::Hdr => DynamicRange::Hdr,
        }
        .into(),
        chroma: match info.chroma_sampling_type {
            VideoChromaSampling::Yuv420 => Chroma::Yuv420,
            VideoChromaSampling::Yuv444 => Chroma::Yuv444,
        }
        .into(),
    }
}

/// The library's keys of a launch or resume, with stream IDs of their own:
/// the head's are never used. A gated manager binds them to no address
/// until the client's RTSP SETUP.
fn library_keys(keys: &Keys) -> SessionKeyData {
    SessionKeyData::new(keys.key.to_vec(), keys.key_id)
}

fn channels(audio: &Audio) -> AudioChannels {
    AudioChannels::from_wire_or_stereo(audio.channels)
}

impl Engine for Moonshine {
    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn no_codec(&self) -> Option<ProbeProblem> {
        self.no_codec.clone()
    }

    async fn launch(&self, launch: Launch) -> Result<(), Failed> {
        tracing::info!(
            "launching at {}x{}, {} mHz",
            launch.mode.width,
            launch.mode.height,
            launch.mode.millihz()
        );
        let request = LaunchRequest {
            application: application(launch.app, &self.app),
            application_id: launch.app_id,
            width: launch.mode.width,
            height: launch.mode.height,
            refresh_rate: launch.mode.fps,
            refresh_rate_millihz: launch.mode.millihz(),
            keys: library_keys(&launch.keys),
            audio_channels: channels(&launch.audio),
            audio_channel_mask: launch.audio.mask,
            hdr: launch.hdr,
            client: launch.device,
            // The streamer's own RTSP gate judges the client's address.
            peer: None,
        };
        SessionBackend::launch(&self.manager, request)
            .await
            .map(|_| ())
            .map_err(|(status, text)| Failed { status, text })
    }

    async fn resume(&self, resume: Resume) -> Result<(), Failed> {
        let request = ResumeRequest {
            keys: library_keys(&resume.keys),
            audio_channels: Some(channels(&resume.audio)),
            hdr: Some(resume.hdr),
            client: resume.device,
            peer: None,
        };
        SessionBackend::resume(&self.manager, request)
            .await
            .map(|_| ())
            .map_err(|(status, text)| Failed { status, text })
    }

    async fn cancel(&self) -> Result<(), String> {
        SessionBackend::cancel(&self.manager, None).await
    }

    async fn browser(&self, start: BrowserStart) -> Result<StreamLink, String> {
        let app = application(start.app.clone(), &self.app);
        browser::stream(&self.manager, self.capabilities, self.fec, app, start).await
    }

    async fn status(&self) -> Option<Status> {
        let status = self.manager.status().await?;
        Some(Status {
            phase: match status.phase {
                SessionPhase::Initialized => Phase::Initialized,
                SessionPhase::Launched => Phase::Launched,
                SessionPhase::Active => Phase::Active,
            },
            client_idle: status.client_idle,
            link: status.link.map(|link| Link {
                round_trip: link.round_trip,
                frames_lost: link.frames_lost,
                packets_missing: link.packets_missing,
            }),
        })
    }

    fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// The stream session ends first: `stop_session` waits until the app
    /// and the streams are gone. The library's own shutdown then stops the
    /// RTSP server; its completion is not awaited, since the session
    /// manager this engine holds delays it until the process ends.
    async fn close(&self) {
        if self.manager.stop_session().await.is_err() {
            tracing::warn!("the stream session did not end in time");
        }
        let _ = self.shutdown.trigger_shutdown(ShutdownReason::AppQuit);
    }

    fn ended(&self) -> impl Future<Output = String> + Send {
        let signal = self.shutdown.wait_shutdown_triggered();
        async move { format!("{:?}", signal.await) }
    }
}

/// The library's RTSP hook, answered by the streamer's gate.
struct Gatekeeper(Arc<RtspGate>);

impl moonshine::rtsp::RtspGate for Gatekeeper {
    fn admit(&self, peer: SocketAddr, step: &moonshine::rtsp::RtspStep) -> bool {
        use moonshine::rtsp::RtspStep as Lib;
        let step = match step {
            Lib::Options => RtspStep::Options,
            Lib::Describe => RtspStep::Describe,
            Lib::Setup(stream) => RtspStep::Setup(stream.clone()),
            Lib::Announce => RtspStep::Announce,
            Lib::Play => RtspStep::Play,
            Lib::Other => RtspStep::Other,
        };
        self.0.admit(canonical(peer), &step)
    }
}

/// An IPv4 peer of a dual-stack socket as plain IPv4, so one client has
/// one address on every socket.
pub fn canonical(peer: SocketAddr) -> IpAddr {
    peer.ip().to_canonical()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::gate::Sources;
    use moonshine::rtsp::{RtspGate as _, RtspStep as Lib};

    /// The streamer's manager binds every client's streams to the address
    /// of its admitted RTSP SETUP: it is built only through the gated RTSP
    /// server. An ungated manager streams to any address that pings, and
    /// a browser stream on it is not refused, silently.
    #[tokio::test]
    async fn the_streamer_s_manager_is_gated() {
        podstage_testkit::covers!("F-HST-09");
        let file: SessionFile = serde_json::from_value(serde_json::json!({
            "session": "stream-b",
            "started": 1_700_000_000u64,
            "address": "127.0.0.1",
            "ports": { "rtsp": 0, "video": 48108, "control": 48109, "audio": 48111 },
            "hdr": false,
            "surface": "bigpicture",
            "app": { "title": "Steam Big Picture", "command": ["/usr/local/bin/podstage-session-app"], "steam_integration": true },
            "share_dir": "/run/podstage",
        }))
        .expect("session file");
        let config = library_config(&file).expect("config");
        let shutdown = ShutdownManager::<ShutdownReason>::new();
        let gate = Arc::new(RtspGate::new());
        let (manager, _rtsp) = library(
            &config,
            manager_settings(&config, input_limit(None)),
            file.session.as_str(),
            0,
            &GpuContext::new(),
            &shutdown,
            gate,
        )
        .await
        .expect("library");
        assert!(manager.gated());
        let _ = shutdown.trigger_shutdown(ShutdownReason::AppQuit);
    }

    /// The library's RTSP hook asks the streamer's gate about each step
    /// as the step it is: a step mapped to another would refuse the
    /// client's handshake, or admit one the gate refuses.
    #[test]
    fn the_library_hook_asks_the_gate_about_each_step_as_it_is() {
        podstage_testkit::covers!("F-HST-09");
        let gate = Arc::new(RtspGate::new());
        let client = IpAddr::from([192, 0, 2, 60]);
        gate.arm(Sources::Client(client));
        let keeper = Gatekeeper(gate);
        let from = |text: &str| -> SocketAddr { text.parse().expect("address") };
        let (at, mapped) = (from("192.0.2.60:40000"), from("[::ffff:192.0.2.60]:40001"));
        assert!(!keeper.admit(from("192.0.2.61:40000"), &Lib::Options));
        assert!(keeper.admit(at, &Lib::Options));
        assert!(keeper.admit(at, &Lib::Describe));
        assert!(!keeper.admit(at, &Lib::Other));
        // An IPv4-mapped peer is the same client.
        assert!(keeper.admit(mapped, &Lib::Setup("video".into())));
        assert!(
            !keeper.admit(at, &Lib::Setup("video".into())),
            "set up twice"
        );
        assert!(keeper.admit(at, &Lib::Setup("audio".into())));
        assert!(keeper.admit(at, &Lib::Announce));
        assert!(!keeper.admit(at, &Lib::Other));
        assert!(keeper.admit(at, &Lib::Play));
        assert!(!keeper.admit(at, &Lib::Options), "one handshake per arm");
    }
}

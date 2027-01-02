//! `podstage-host session`: the streamer of one session. It serves the
//! host contract's session messages on `host.sock` in the share dir,
//! decides launch, resume and refusal for each `prepare`, admits RTSP only
//! for a prepared launch, ends a stream session whose client stayed away
//! for `stream_timeout_s`, and rewrites `stream.json` and `stats.json`
//! once a second, and serves the browser stream ([`browser`]). The engine
//! ([`crate::engine`]) executes.
//!
//! The entrypoint execs the streamer, so the entrypoint's other children
//! (the saves watcher) become the streamer's children. The streamer never
//! waits for any child (no `waitpid(-1)`) and signals no process group:
//! either would end or reap the watcher, and saves sync would stop for the
//! session silently.

mod answers;
pub mod beside;
mod browser;
pub mod config;
mod files;
pub mod gate;
mod marks;
pub mod peer;
pub mod socket;
pub mod state;
pub mod stats;

use std::future::Future;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use moonshine_ui::stream::WebTransport;
use podstage_proto::host::{
    Capabilities, DoneAnswer, HelloAnswer, HostCode, Over, Peer, PrepareAnswer, PrepareRequest,
    StreamState,
};
use podstage_proto::session_files::SessionFile;
use tokio::sync::{Notify, broadcast, watch};

use crate::engine::{Engine, Event, Launch, Resume};
use crate::session::answers::{answer, cancelled, checked, launch_failed, refuse};
use crate::session::gate::{LanRange, RtspGate, Sources};
use crate::session::marks::{Pending, UnderWay};
use crate::session::state::{Admission, Prepared, Seen, Tracker, grace_over};
use crate::session::stats::Counter;

/// How often the state files are rewritten and the engine looked at.
pub const TICK: Duration = Duration::from_secs(1);

/// What [`serve`] runs on.
pub struct Options {
    pub file: SessionFile,
    /// Where `host.sock`, `stream.json` and `stats.json` live.
    pub share: PathBuf,
    pub tick: Duration,
    /// `HelloAnswer.build`.
    pub build: String,
    /// [`state::HOLD`] outside tests.
    pub hold: Duration,
    /// None outside tests ([`Probe`]).
    pub probe: Option<Probe>,
    /// The LAN between the sessions, for a session on it.
    pub lan: Option<LanRange>,
    /// The wall clock outside tests. A test steps its own: a hold then
    /// ends when the test says, not after real time a loaded machine may
    /// overrun before the test's next step.
    pub clock: Clock,
}

/// Unix seconds, read for every hold, `since` and stats stamp.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// A test's look into the streamer at the [`Point`]s; it may block there.
pub type Probe = Arc<dyn Fn(Point<'_>) + Send + Sync>;

/// Where the streamer calls a [`Probe`].
pub enum Point<'a> {
    /// `stream.json` was written with this state, inside the hold of the
    /// caller that changed it (the tick's hold of `busy` included).
    Written(&'a StreamState),
    /// A `prepare` found `busy` held and no engine call under way: it
    /// waits for the tick or a `cancel`.
    Waits,
    /// The tick's refresh of the files took this look at the state and is
    /// about to write it to `stream.json`.
    Refresh(&'a StreamState),
    /// A `cancel` is counted and not yet run: a launch or resume that
    /// returns from here on is answered as cancelled.
    Cancelling,
}

/// `session [--config PATH]`, `app` what the apps get from the streamer's
/// environment (their session bus and the sandbox HOME), `input` the most
/// a client may send ([`crate::engine::input_limit`]), `lan` the LAN
/// between the sessions when this one is on it. The sandbox HOME is
/// checked first: without it nothing starts.
pub fn run(
    args: &[String],
    app: crate::engine::AppEnv,
    input: u32,
    lan: Option<LanRange>,
    build: String,
) -> Result<(), String> {
    app.check()?;
    let path = config::parse_args(args)?;
    let file = config::read(&path)?;
    let share = PathBuf::from(&file.share_dir);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the async runtime: {e}"))?;
    runtime.block_on(async move {
        // Installed before the engine starts, so a SIGTERM during its start
        // ends the streamer through the same path.
        let ended = terminated()?;
        let gate = Arc::new(RtspGate::new());
        let engine =
            Arc::new(crate::engine::Moonshine::start(&file, gate.clone(), app, input).await?);
        let opts = Options {
            file,
            share,
            tick: TICK,
            build,
            hold: state::HOLD,
            probe: None,
            lan,
            clock: Arc::new(|| podstage_core::sys::unix_secs(SystemTime::now())),
        };
        serve(engine, gate, opts, ended).await
    })
}

/// Resolves at SIGTERM or SIGINT.
fn terminated() -> Result<impl Future<Output = ()>, String> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term =
        signal(SignalKind::terminate()).map_err(|e| format!("cannot catch SIGTERM: {e}"))?;
    let mut int =
        signal(SignalKind::interrupt()).map_err(|e| format!("cannot catch SIGINT: {e}"))?;
    Ok(async move {
        tokio::select! {
            _ = term.recv() => tracing::info!("SIGTERM: the streamer ends"),
            _ = int.recv() => tracing::info!("SIGINT: the streamer ends"),
        }
    })
}

/// Serves `host.sock` until `end` resolves or a `stop` was answered, then
/// ends the stream session and the app through the engine, writes the
/// idle state and removes the socket.
pub async fn serve<E: Engine>(
    engine: Arc<E>,
    gate: Arc<RtspGate>,
    opts: Options,
    end: impl Future<Output = ()>,
) -> Result<(), String> {
    let path = opts.share.join(podstage_proto::host::SOCKET);
    let listener = socket::Listener::bind(&path)?;
    let (events, heard) = (engine.events(), engine.heard());
    let streamer = Arc::new(Streamer::new(engine, gate, opts));
    streamer.write_files(None);
    let recorder = tokio::spawn(record(streamer.clone(), events));
    let hearer = tokio::spawn(beside::hear(streamer.clone(), heard));
    let pages = browser::start(&streamer).await;
    let mut tick = tokio::time::interval(streamer.tick);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tokio::pin!(end);
    let mut failure = None;
    loop {
        tokio::select! {
            () = &mut end => break,
            () = streamer.stop.notified() => break,
            reason = streamer.engine.ended() => {
                failure = Some(format!("the stream library stopped ({reason})"));
                break;
            }
            accepted = listener.accept() => match accepted {
                Ok(conn) => {
                    tokio::spawn(socket::connection(streamer.clone(), conn));
                }
                Err(e) => {
                    tracing::warn!("accept on {}: {e}", path.display());
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            _ = tick.tick() => streamer.tick().await,
        }
    }
    recorder.abort();
    hearer.abort();
    pages.stop();
    streamer.gate.close();
    streamer.empty(Over::Ended).await;
    streamer.engine.close().await;
    streamer.change(Tracker::clear);
    streamer.write_files(None);
    listener.remove();
    failure.map_or(Ok(()), Err)
}

/// The engine's stream events into the counter.
async fn record<E: Engine>(streamer: Arc<Streamer<E>>, mut events: broadcast::Receiver<Event>) {
    loop {
        match events.recv().await {
            Ok(event) => streamer.counter().record(event),
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

/// The streamer's state, shared by the connections and the tick.
pub struct Streamer<E> {
    engine: Arc<E>,
    gate: Arc<RtspGate>,
    file: SessionFile,
    share: PathBuf,
    build: String,
    tick: Duration,
    grace: Option<Duration>,
    /// [`Options::lan`].
    lan: Option<LanRange>,
    capabilities: Capabilities,
    /// `HelloAnswer.addresses`, read once at the start ([`own_addresses`]).
    addresses: Vec<Ipv4Addr>,
    tracker: Mutex<Tracker>,
    counter: Mutex<Counter>,
    /// Held by a `prepare` while the engine launches or resumes, by a
    /// `cancel` while the engine stops, and by the tick while it judges the
    /// engine's state and writes `stream.json`: the tick does not read a
    /// half-done launch as idle, and a `prepare` waits for the tick.
    busy: tokio::sync::Mutex<()>,
    /// Set under `busy` while the engine launches, resumes or stops a
    /// session ([`UnderWay`]): a `prepare` meanwhile is `in_use` at once.
    /// The tick's own hold never refuses one: a client reacts to the
    /// `stream.json` the tick just wrote while the tick still syncs it,
    /// and its launch failed `in_use`, silently but for Moonlight's
    /// failed launch.
    under_way: AtomicBool,
    /// `cancel`s waiting for `busy` or running under it, each with the
    /// device it names (None: any). A launch or resume of a device one
    /// covers that returns while it is pending is answered as failed and
    /// left to that cancel: the library holds no session while it
    /// launches, so a cancel then stops nothing, and without the wait the
    /// app would come up after the cancel was answered.
    cancels: Mutex<Vec<Option<String>>>,
    states: watch::Sender<StreamState>,
    /// Held by each writer of `stream.json` from its look at the state to
    /// its write: a change of the state and the tick's refresh. Without it
    /// the refresh can write the state it read before a change, after that
    /// change wrote the newer one; `stream.json` then says idle while a
    /// launch holds the session, until the next tick, and a reader that
    /// launches meanwhile is refused `in_use`.
    writes: Mutex<()>,
    /// The browser stream's server, once it listens.
    browser: OnceLock<Arc<WebTransport>>,
    /// A `stop` was answered.
    stop: Notify,
    probe: Option<Probe>,
    clock: Clock,
    /// [`state::HOLD`] in seconds, or the test's.
    hold_s: u64,
    /// The device beside the one that plays ([`beside`]).
    guests: Mutex<beside::Guests>,
}

impl<E: Engine> Streamer<E> {
    fn new(engine: Arc<E>, gate: Arc<RtspGate>, opts: Options) -> Streamer<E> {
        let tracker = Tracker::new((opts.clock)(), opts.hold);
        let states = watch::channel(tracker.state().clone()).0;
        Streamer {
            capabilities: engine.capabilities(),
            addresses: own_addresses(opts.lan),
            lan: opts.lan,
            grace: config::grace(&opts.file),
            engine,
            gate,
            share: opts.share,
            build: opts.build,
            tick: opts.tick,
            file: opts.file,
            tracker: Mutex::new(tracker),
            counter: Mutex::new(Counter::new()),
            busy: tokio::sync::Mutex::new(()),
            under_way: AtomicBool::new(false),
            cancels: Mutex::new(Vec::new()),
            states,
            writes: Mutex::new(()),
            browser: OnceLock::new(),
            stop: Notify::new(),
            probe: opts.probe,
            clock: opts.clock,
            hold_s: opts.hold.as_secs(),
            guests: Mutex::default(),
        }
    }

    /// Unix seconds by [`Options::clock`].
    fn now(&self) -> u64 {
        (self.clock)()
    }

    fn tracker(&self) -> MutexGuard<'_, Tracker> {
        self.tracker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A `cancel` that covers `device` waits for its launch or resume
    /// under way.
    fn cancelled(&self, device: Option<&str>) -> bool {
        lock(&self.cancels)
            .iter()
            .any(|c| c.is_none() || c.as_deref() == device)
    }

    /// Whether a `cancel` naming `device` covers the stream session now:
    /// one without a device any, one with a device only a session that
    /// device launched or resumed last.
    fn covers(&self, device: Option<&str>) -> bool {
        device
            .is_none_or(|d| self.tracker().prepared().and_then(|p| p.device.as_deref()) == Some(d))
    }

    fn counter(&self) -> MutexGuard<'_, Counter> {
        self.counter.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn state(&self) -> StreamState {
        self.tracker().state().clone()
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<StreamState> {
        self.states.subscribe()
    }

    /// Ends the serve loop after the `stop` answer went out.
    pub(crate) fn stopped(&self) {
        self.stop.notify_one();
    }

    pub(crate) fn hello(&self, id: u64) -> HelloAnswer {
        HelloAnswer {
            id,
            ok: true,
            contract: podstage_proto::host::CONTRACT,
            build: self.build.clone(),
            session: self.file.session.clone(),
            capabilities: self.capabilities,
            addresses: self.addresses.clone(),
            probe: self.engine.no_codec(),
        }
    }

    /// `prepare` (0.11 design 6.4): launch with no stream session, resume
    /// for the device that holds it or for any after its client went,
    /// `in_use` otherwise. The answer line.
    pub(crate) async fn prepare(&self, req: PrepareRequest) -> serde_json::Result<String> {
        let id = req.id;
        let peer = req.peer;
        let device = req.device.clone();
        let keys = match checked(&req) {
            Ok(keys) => keys,
            Err(text) => return refuse(id, HostCode::BadRequest, text),
        };
        if self.under_way.load(Ordering::Acquire) {
            return refuse(id, HostCode::InUse, "a launch of this session is under way");
        }
        if let Some(beside) = req.beside.clone() {
            return self.join(req, keys, beside).await;
        }
        let _busy = match self.busy.try_lock() {
            Ok(busy) => busy,
            Err(_) => {
                if let Some(probe) = &self.probe {
                    probe(Point::Waits);
                }
                self.busy.lock().await
            }
        };
        let _under_way = UnderWay::set(&self.under_way);
        let phase = self.engine.status().await.map(|s| s.phase);
        let admission = self
            .tracker()
            .admit(req.device.as_deref(), phase, self.now());
        match admission {
            Admission::InUse(text) => refuse(id, HostCode::InUse, text),
            Admission::Launch => {
                let prepared = Prepared {
                    device: req.device.clone(),
                    app_id: req.app_id,
                    mode: req.mode.clone(),
                    lets_in: req.lets_in,
                    hdr: req.hdr,
                };
                self.gate.close();
                self.empty(Over::Ended).await;
                self.change(|t, now| t.take(prepared, now));
                let launch = Launch {
                    app: req.app.unwrap_or_else(|| self.file.app.clone()),
                    app_id: req.app_id,
                    mode: req.mode,
                    keys,
                    audio: req.audio,
                    hdr: req.hdr,
                    device: req.device,
                    own_guide: req.own_guide,
                    sealed: req.sealed,
                };
                match self.engine.launch(launch).await {
                    Ok(()) if self.cancelled(device.as_deref()) => cancelled(id),
                    Ok(()) => {
                        self.tracker().hold(self.now());
                        self.gate.arm(self.sources(peer));
                        tracing::info!(app_id = req.app_id, "launched");
                        answer(&PrepareAnswer::new(id, self.file.ports.rtsp, false))
                    }
                    Err(failed) => {
                        self.change(Tracker::clear);
                        launch_failed(id, failed)
                    }
                }
            }
            Admission::Resume => {
                if let Some(text) = self.tracker().other_range(req.hdr) {
                    return refuse(id, HostCode::OtherRange, text);
                }
                self.resumes(device.as_deref(), req.lets_in).await;
                let resume = Resume {
                    keys,
                    audio: req.audio,
                    hdr: req.hdr,
                    device: req.device.clone(),
                    own_guide: req.own_guide,
                    sealed: req.sealed,
                };
                if let Err(failed) = self.engine.resume(resume).await {
                    return launch_failed(id, failed);
                }
                // The running app and mode stay; the device is the new one.
                // Taken also when a cancel ended the resume: a cancel naming
                // this device then finds the session as its own.
                let running = self.tracker().prepared().cloned();
                let prepared = Prepared {
                    device: req.device,
                    app_id: running.as_ref().map_or(req.app_id, |p| p.app_id),
                    mode: running.map_or(req.mode, |p| p.mode),
                    lets_in: req.lets_in,
                    hdr: req.hdr,
                };
                self.change(|t, now| t.take(prepared, now));
                if self.cancelled(device.as_deref()) {
                    return cancelled(id);
                }
                self.tracker().hold(self.now());
                self.gate.arm(self.sources(peer));
                self.comes_back();
                tracing::info!("resumed");
                answer(&PrepareAnswer::new(id, self.file.ports.rtsp, true))
            }
        }
    }

    /// The sources of the handshake a prepare naming `peer` admits: the
    /// map-guest address of `session.json` for a client on the host that
    /// came through a host address, loopback and the session's interface
    /// addresses read now for one that came through loopback. A list that
    /// does not read leaves loopback, with this log line.
    fn sources(&self, peer: Peer) -> Sources {
        Sources::of(peer, self.file.map_guest_addr, self.lan, || {
            podstage_core::sys::interface_addresses().unwrap_or_else(|e| {
                tracing::warn!("the session's interface addresses do not read: {e}");
                Vec::new()
            })
        })
    }

    /// `cancel`: ends the stream session and its app; done also when none
    /// ran. A launch or resume under way finishes first, its `prepare` is
    /// answered `launch_failed`, then the session stops: `done` means no
    /// session runs. With `device`, all of that for that device's launch,
    /// resume or stream session only: another device's runs on and its
    /// RTSP gate stays armed, so a cancel for a device whose prepare failed
    /// never ends a stream someone else holds. A device beside the one that
    /// plays loses its own stream alone.
    pub(crate) async fn cancel(
        &self,
        id: u64,
        device: Option<String>,
    ) -> serde_json::Result<String> {
        let device = device.as_deref();
        let pending = Pending::count(&self.cancels, device);
        if self.covers(device) {
            self.gate.close();
        }
        if let Some(probe) = &self.probe {
            probe(Point::Cancelling);
        }
        let busy = self.busy.lock().await;
        let under_way = UnderWay::set(&self.under_way);
        let result = if self.covers(device) {
            self.gate.close();
            self.empty(Over::Left).await;
            let result = self.engine.cancel().await;
            self.change(Tracker::clear);
            result
        } else {
            self.change(|t, now| t.forget_browser(device, now));
            if let Some(device) = device {
                self.part(device).await;
            }
            Ok(())
        };
        // Uncounted before `busy` is free: the next launch is not ended by
        // this cancel.
        drop(pending);
        drop(under_way);
        drop(busy);
        match result {
            Ok(()) => answer(&DoneAnswer::new(id)),
            Err(text) => refuse(id, HostCode::Internal, text),
        }
    }

    /// One look at the engine: the stream state, the grace, the files.
    async fn tick(&self) {
        let status = self.engine.status().await;
        if let Ok(_busy) = self.busy.try_lock() {
            let seen = Seen {
                phase: status.map(|s| s.phase),
                client_idle: status.and_then(|s| s.client_idle),
                codec: self.counter().codec(),
            };
            if grace_over(&seen, self.grace) {
                tracing::info!(
                    "the client stayed away for {} s: the stream session ends",
                    self.grace.map_or(0, |g| g.as_secs())
                );
                self.gate.close();
                // Over before `stream.json` says idle: a client that reacts
                // to it launches.
                let under_way = UnderWay::set(&self.under_way);
                self.empty(Over::Left).await;
                if let Err(e) = self.engine.cancel().await {
                    tracing::warn!("ending the stream session after the grace: {e}");
                }
                drop(under_way);
                self.change(Tracker::clear);
            } else {
                // Closed only with the stream state: a look that finds no
                // session while a launch is prepared may fall into the
                // library's own gap (`Tracker::observe`).
                let mut ended = false;
                self.change(|t, now| {
                    let changed = t.observe(seen, now);
                    ended = seen.phase.is_none() && t.prepared().is_none();
                    changed
                });
                if ended {
                    self.gate.close();
                }
                self.tend_guest().await;
            }
        }
        self.write_files(status.and_then(|s| s.link));
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The session's IPv4 addresses but loopback and the one on `lan`, the LAN
/// between the sessions, each once, in `getifaddrs` order: the host addresses pasta copied into the session's namespace
/// when the container started, which stay as they were while the session
/// runs. The service names one in a ticket for a client on the host, so
/// that client's stream arrives through pasta's tap path from the
/// map-guest address. A list that does not read is empty, with this log
/// line, and such a ticket stays on loopback.
fn own_addresses(lan: Option<LanRange>) -> Vec<Ipv4Addr> {
    match podstage_core::sys::interface_ipv4() {
        Ok(pairs) => {
            let mut out: Vec<Ipv4Addr> = Vec::new();
            for (_, address) in pairs {
                let on_lan = lan.is_some_and(|lan| lan.contains(address.into()));
                if !on_lan && !out.contains(&address) {
                    out.push(address);
                }
            }
            out
        }
        Err(e) => {
            tracing::warn!("the session's IPv4 addresses do not read: {e}");
            Vec::new()
        }
    }
}

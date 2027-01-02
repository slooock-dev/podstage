//! Shared by the tray tests: a service whose `State` the test writes, the
//! tray's logic driven on its own thread with the outputs recorded, and
//! stand-ins on the routes the tray calls.
//!
//! The state is built only when the cache is stale and someone reads it:
//! the world's clock stands still, so a test moves it past
//! `STATE_CACHE_MS` ([`Scene::next`]) before each read it wants to be new.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use podstage_core::error::Error;
use podstage_core::run::Caller;
use podstage_proto::api::limits::STATE_CACHE_MS;
use podstage_proto::api::{
    CallerKind, DeviceRight, HostInfo, PlaySandbox, PlayStatus, PreviewState, SessionEntry,
    SessionLimits, SessionStatus, State, Surface,
};
use podstage_proto::{ApiError, Blocker, Code, Sid};
use podstage_service::jobs::Spec;
use podstage_service::routes::{Answer, Refusal, Reply, Req, ReqBody};
use podstage_service::tray::menu::Event;
use podstage_service::tray::model::TrayModel;
use podstage_service::tray::notices::Notice;
use podstage_service::tray::run::{Checked, Doctor};
use podstage_service::tray::{Outputs, drive};
use podstage_service::{Running, ServeOpts, Shared};
use podstage_testkit::World;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::local_session::LAN_OFF;
use super::start_with;

pub use podstage_testkit::sid;

/// What the tray's logic sent out; each model with the `config_rev` of
/// its state, which [`Scene::set`] stamps.
#[derive(Default)]
pub struct Seen {
    pub models: Vec<(u64, TrayModel)>,
    pub notices: Vec<Notice>,
}

#[derive(Clone, Default)]
pub struct Recorder(pub Arc<Mutex<Seen>>);

impl Outputs for Recorder {
    fn model(&mut self, state: &State, model: &TrayModel) {
        self.0
            .lock()
            .unwrap()
            .models
            .push((state.config_rev, model.clone()));
    }

    fn notice(&mut self, notice: Notice) {
        self.0.lock().unwrap().notices.push(notice);
    }
}

pub fn session(name: &str, status: SessionStatus) -> SessionEntry {
    SessionEntry {
        sandbox: Some(sid(name)),
        container: format!("podstage-{name}"),
        foreign: false,
        status,
        kind: None,
        login: false,
        origin: None,
        since: None,
        surface: None,
        steam: None,
        resolution: None,
        game: None,
        perf: None,
        preview: PreviewState::Off,
        desktop_steam: false,
        desktop_games: Vec::new(),
        refused: Vec::new(),
        saves_elsewhere: Vec::new(),
        stream: None,
        quality: None,
        first_frame: None,
        launch: None,
        mouse_keyboard: Some(true),
        lan: None,
    }
}

pub fn sandbox(name: &str, status: PlayStatus) -> PlaySandbox {
    PlaySandbox {
        name: sid(name),
        steam: true,
        surface: Surface::Bigpicture,
        resolution: "1280x800".to_owned(),
        dynamic_resolution: false,
        status,
        blockers: Vec::new(),
        allowed: true,
        steam_login: false,
    }
}

pub fn blocker() -> Blocker {
    Blocker {
        code: Code::SavePending,
        detail: "a save waits for its upload".to_owned(),
        answers: Vec::new(),
        choices: None,
    }
}

/// A state with these sandboxes and sessions and no job.
pub fn state(sandboxes: Vec<PlaySandbox>, sessions: Vec<SessionEntry>) -> State {
    State {
        limits: SessionLimits {
            max_sessions: 2,
            running: u32::try_from(sessions.len()).unwrap(),
        },
        sessions,
        sandboxes,
        jobs: Vec::new(),
        config_rev: 0,
        host: HostInfo {
            library: true,
            name: "podstage".to_owned(),
            fps_millihz: false,
            own_guide: false,
            sealed: false,
            load: None,
            up: false,
            port: 47989,
            mouse_keyboard: true,
            beside: false,
            steam_orders: false,
            stream_game: false,
            hdr: false,
        },
        old_config_present: false,
        offers: None,
        wake: None,
        steam: None,
        hint: false,
        caller: CallerKind::Local,
        right: DeviceRight::Manage,
    }
}

/// The file whose presence lets the stand-in stop jobs end.
pub fn stop_release(shared: &Shared) -> PathBuf {
    shared.ctx.paths.data_dir.join("stop-release")
}

fn body_sid(req: &Req) -> Result<Sid, Refusal> {
    let ReqBody::Json(map) = &req.body else {
        return Err(Refusal::new(Code::BadRequest, "no body"));
    };
    map.get("sandbox")
        .and_then(Value::as_str)
        .and_then(|s| Sid::parse(s).ok())
        .ok_or_else(|| Refusal::new(Code::BadRequest, "no sandbox"))
}

/// `play.start`: a start job that ends at once. `stream-b` fails with an
/// error, `stream-c` is blocked, any other is done.
pub fn start_stand_in(shared: &Shared, req: Req) -> Answer {
    let sid = body_sid(&req)?;
    let spec = Spec::for_route(&req.route, Some(sid.clone()))?;
    let id = shared.jobs.start(
        spec,
        || Ok(()),
        move |_| match sid.as_str() {
            "stream-b" => Err(Error::new(
                Code::ImageMissing,
                "the runtime image is missing",
            )),
            "stream-c" => Err(Error::new(Code::Blocked, "a gate holds").blockers(vec![blocker()])),
            _ => Ok(json!({})),
        },
    )?;
    Reply::started(id)
}

/// `play.stop`: a stop job that runs until [`stop_release`] exists.
pub fn stop_stand_in(shared: &Shared, req: Req) -> Answer {
    let sid = body_sid(&req)?;
    let spec = Spec::for_route(&req.route, Some(sid))?;
    let release = stop_release(shared);
    let id = shared.jobs.start(
        spec,
        || Ok(()),
        move |_| {
            let until = podstage_testkit::wait::deadline();
            while !release.exists() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(json!({}))
        },
    )?;
    Reply::started(id)
}

/// `settings.quit`: refused while a session or a job runs, else stops the
/// service.
pub fn quit_stand_in(shared: &Shared, _req: Req) -> Answer {
    let state = shared
        .snapshot
        .for_reader(&shared.ctx, &shared.jobs, Some(&Caller::Local))?;
    if !state.sessions.is_empty() {
        return Err(ApiError::new(Code::SessionRunning, "a session runs").into());
    }
    shared.request_stop();
    Reply::ok(&json!({}))
}

/// `auth.request`: `tablet` asks for access from 192.168.1.50.
pub fn ask_stand_in(shared: &Shared, _req: Req) -> Answer {
    podstage_core::auth::requests::ask(&shared.ctx, "tablet", "192.168.1.50")?;
    Reply::ok(&json!({}))
}

/// A service with the tray's logic on a thread of its own.
pub struct Scene {
    pub world: World,
    pub svc: Option<Running>,
    pub state: Arc<Mutex<State>>,
    pub builds: Arc<AtomicUsize>,
    pub seen: Recorder,
    pub events: Option<mpsc::Sender<Event>>,
    /// How often the tray ran its doctor.
    pub doctor_runs: Arc<AtomicUsize>,
    driver: Option<JoinHandle<()>>,
}

impl Scene {
    /// The tray in `lang` over `first`, its first model recorded.
    pub fn new(lang: &str, first: State) -> Scene {
        Scene::with(lang, first, LAN_OFF, Checked::default())
    }

    /// [`Scene::new`] with `config` and a doctor that finds `checked`.
    pub fn with(lang: &str, first: State, config: &str, checked: Checked) -> Scene {
        let world = World::new();
        world.config(config);
        world.run().on("systemd-run", ["--user"]).ok("");
        let state = Arc::new(Mutex::new(first));
        let builds = Arc::new(AtomicUsize::new(0));
        let (s, b) = (state.clone(), builds.clone());
        let svc = start_with(
            &world,
            ServeOpts {
                tcp: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
                state: Arc::new(move |_, jobs, _| {
                    b.fetch_add(1, Ordering::SeqCst);
                    let mut now = s.lock().unwrap().clone();
                    now.jobs = jobs;
                    Ok(now)
                }),
                stand_ins: vec![
                    ("play.start", start_stand_in as _),
                    ("play.stop", stop_stand_in as _),
                    ("settings.quit", quit_stand_in as _),
                    ("auth.request", ask_stand_in as _),
                ],
                ..ServeOpts::default()
            },
        );
        let seen = Recorder::default();
        let (tx, rx) = mpsc::channel(16);
        let (shared, out, lang) = (svc.shared().clone(), seen.clone(), lang.to_owned());
        let doctor_runs = Arc::new(AtomicUsize::new(0));
        let runs = doctor_runs.clone();
        let doctor: Doctor = Arc::new(move |_| {
            runs.fetch_add(1, Ordering::SeqCst);
            checked.clone()
        });
        let driver = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(drive(shared, lang, doctor, out, rx));
        });
        let scene = Scene {
            world,
            svc: Some(svc),
            state,
            builds,
            seen,
            events: Some(tx),
            doctor_runs,
            driver: Some(driver),
        };
        // The first read, then the read after the doctor's count.
        scene.wait_models(2);
        assert_eq!(scene.doctor_runs.load(Ordering::SeqCst), 1);
        scene
    }

    pub fn shared(&self) -> &Arc<Shared> {
        self.svc.as_ref().unwrap().shared()
    }

    pub fn models(&self) -> usize {
        self.seen.0.lock().unwrap().models.len()
    }

    pub fn model(&self) -> TrayModel {
        self.seen
            .0
            .lock()
            .unwrap()
            .models
            .last()
            .cloned()
            .unwrap()
            .1
    }

    /// The stamp of the last model's state.
    fn applied(&self) -> u64 {
        self.seen.0.lock().unwrap().models.last().map_or(0, |m| m.0)
    }

    pub fn notices(&self) -> Vec<Notice> {
        self.seen.0.lock().unwrap().notices.clone()
    }

    pub fn wait_models(&self, n: usize) {
        wait("the tray's model", || self.models() >= n);
    }

    /// Writes the state the next build returns, stamped with a new
    /// `config_rev`, and moves the clock past the cache.
    pub fn set(&self, mut state: State) {
        let mut current = self.state.lock().unwrap();
        state.config_rev = current.config_rev + 1;
        *current = state;
        drop(current);
        self.world
            .advance(Duration::from_millis(STATE_CACHE_MS + 1));
    }

    /// Sets `state`, opens the menu (the tray reads it) and waits until
    /// the tray applied it.
    pub fn next(&self, state: State) {
        self.set(state);
        let stamp = self.state.lock().unwrap().config_rev;
        self.send(Event::Shown);
        wait("the tray's model of the state", || self.applied() == stamp);
    }

    pub fn send(&self, event: Event) {
        self.events.as_ref().unwrap().blocking_send(event).unwrap();
    }

    /// Clicks the entry `key` and waits until the tray read the state
    /// after it.
    pub fn click(&self, key: &str) {
        let n = self.models();
        self.world
            .advance(Duration::from_millis(STATE_CACHE_MS + 1));
        self.send(Event::Click(key.to_owned()));
        self.wait_models(n + 1);
    }

    /// The URLs the browser was started with.
    pub fn opened(&self) -> Vec<String> {
        self.world
            .run()
            .calls()
            .iter()
            .filter(|c| c.program == "systemd-run")
            .filter_map(|c| c.args.last().map(|a| a.to_string_lossy().into_owned()))
            .collect()
    }

    /// Waits until the tray's thread ended.
    pub fn join(&mut self) {
        if let Some(d) = self.driver.take() {
            let until = podstage_testkit::wait::deadline();
            while !d.is_finished() {
                assert!(Instant::now() < until, "the tray did not end");
                std::thread::sleep(Duration::from_millis(10));
            }
            d.join().unwrap();
        }
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        self.events.take();
        if let Some(svc) = self.svc.take() {
            let _ = svc.stop();
        }
        if !std::thread::panicking() {
            self.join();
        }
    }
}

pub fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let until = podstage_testkit::wait::deadline();
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

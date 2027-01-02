//! The hold on automatic sleep while a device streams: the desktop's own
//! inhibit interface on the session bus, else a logind `idle` block
//! inhibitor. The desktops are fakes on a private `dbus-daemon`; logind is a
//! fake on a peer-to-peer connection, its inhibitor the write end of a
//! pipe: the read end sees the end of file once every copy of it is closed.

use std::collections::BTreeMap;
use std::io::{PipeReader, Read};
use std::os::fd::OwnedFd;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use podstage_proto::api::SessionStream;
use podstage_proto::host::StreamPhase;
use podstage_service::server::{AwakeOpts, Bus};
use podstage_service::tray::events::Streams;
use podstage_service::{Running, ServeOpts};
use podstage_testkit::wait::until;
use podstage_testkit::{World, covers, logs, sid};
use zbus::Connection;
use zbus::connection::Builder;

use crate::common::{Request, bus, local, opts, start_with};

/// Longer than the service takes to act on a change: what did not happen
/// by then does not happen.
const SETTLE: Duration = Duration::from_millis(300);

/// One inhibitor the fake handed out.
struct Taken {
    args: [String; 4],
    /// True once every copy of the write end is closed.
    released: Arc<AtomicBool>,
}

impl Taken {
    fn released(&self) -> bool {
        self.released.load(Ordering::SeqCst)
    }
}

#[derive(Default, Clone)]
struct Logind {
    calls: Arc<Mutex<Vec<Taken>>>,
    /// What a refusal says; None hands out an inhibitor.
    refuse: Arc<Mutex<Option<String>>>,
}

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Logind {
    fn inhibit(
        &self,
        what: String,
        who: String,
        why: String,
        mode: String,
    ) -> zbus::fdo::Result<zbus::OwnedFd> {
        let released = Arc::new(AtomicBool::new(false));
        self.calls.lock().unwrap().push(Taken {
            args: [what, who, why, mode],
            released: released.clone(),
        });
        if let Some(why) = self.refuse.lock().unwrap().clone() {
            return Err(zbus::fdo::Error::AccessDenied(why));
        }
        let (mut read, write): (PipeReader, _) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            let _ = read.read_to_end(&mut Vec::new());
            released.store(true, Ordering::SeqCst);
        });
        Ok(zbus::OwnedFd::from(OwnedFd::from(write)))
    }
}

impl Logind {
    fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn released(&self, call: usize) -> bool {
        self.calls.lock().unwrap()[call].released()
    }

    fn args(&self, call: usize) -> [String; 4] {
        self.calls.lock().unwrap()[call].args.clone()
    }

    /// The service's end of a connection to the fake, which answers on a
    /// thread of its own until the process ends.
    fn start(&self) -> Connection {
        let logind = self.clone();
        answering(move |b| b.serve_at("/org/freedesktop/login1", logind))
    }
}

/// The client end of [`bus::pair`], both ends driven by a thread.
fn answering(
    serve: impl FnOnce(Builder<'static>) -> Builder<'static> + Send + 'static,
) -> Connection {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (_server, client) = bus::pair(serve).await;
            send.send(client).unwrap();
            std::future::pending::<()>().await;
        });
    });
    receive.recv().unwrap()
}

const NO_BUS: &str = "unix:path=/nonexistent/podstage-awake-test";

/// A service without a session bus: logind is asked.
fn serve(world: &World, system: Bus) -> Running {
    serve_on(world, Bus::Address(NO_BUS.to_owned()), system)
}

fn serve_on(world: &World, session: Bus, system: Bus) -> Running {
    let awake = Some(AwakeOpts {
        session,
        system,
        lang: "en".to_owned(),
    });
    start_with(world, ServeOpts { awake, ..opts() })
}

/// What the companion's tick reads: the streams of these sessions.
fn streams(svc: &Running, of: &[(&str, StreamPhase)]) {
    let streams: Streams = of
        .iter()
        .map(|(name, phase)| {
            let stream = SessionStream {
                state: (*phase).into(),
                device: None,
                since: 100,
                mode: None,
                codec: None,
                beside: None,
                can_join: false,
                hdr: false,
            };
            (sid(name), stream)
        })
        .collect::<BTreeMap<_, _>>();
    svc.shared().companion.set_streams(streams);
}

#[test]
fn test_the_first_stream_holds_sleep_off_and_the_last_end_lets_go() {
    covers!("F-HST-32");
    use StreamPhase::{Grace, Idle, Starting, Streaming};
    let logind = Logind::default();
    let client = logind.start();
    let w = World::new();
    let svc = serve(&w, Bus::Ready(client));

    // A running session no device receives frames from holds nothing.
    streams(&svc, &[("stream-a", Idle), ("stream-b", Starting)]);
    std::thread::sleep(SETTLE);
    streams(&svc, &[("stream-a", Grace)]);
    std::thread::sleep(SETTLE);
    assert_eq!(logind.calls(), 0);

    streams(&svc, &[("stream-a", Streaming)]);
    until("an inhibitor", || logind.calls() == 1);
    let [what, who, why, mode] = logind.args(0);
    assert_eq!(
        [what.as_str(), who.as_str(), why.as_str(), mode.as_str()],
        ["idle", "podstage", "A device is streaming", "block"]
    );

    streams(&svc, &[("stream-a", Streaming), ("stream-b", Streaming)]);
    std::thread::sleep(SETTLE);
    streams(&svc, &[("stream-b", Streaming)]);
    std::thread::sleep(SETTLE);
    assert_eq!(logind.calls(), 1);
    assert!(!logind.released(0));

    streams(&svc, &[("stream-b", Grace)]);
    until("the release", || logind.released(0));

    streams(&svc, &[("stream-b", Streaming)]);
    until("the next inhibitor", || logind.calls() == 2);
    assert!(!logind.released(1));
}

#[test]
fn test_a_service_stop_lets_go_of_sleep() {
    covers!("F-HST-32");
    let logind = Logind::default();
    let client = logind.start();
    let w = World::new();
    let svc = serve(&w, Bus::Ready(client));
    streams(&svc, &[("stream-a", StreamPhase::Streaming)]);
    until("an inhibitor", || logind.calls() == 1);
    std::thread::sleep(SETTLE);
    assert!(!logind.released(0));
    svc.stop().unwrap();
    until("the release", || logind.released(0));
}

/// Kills the child when the test ends, a failed one included.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn test_a_program_started_meanwhile_does_not_keep_sleep_held_off() {
    covers!("F-HST-32");
    let logind = Logind::default();
    let client = logind.start();
    let w = World::new();
    let svc = serve(&w, Bus::Ready(client));
    streams(&svc, &[("stream-a", StreamPhase::Streaming)]);
    until("an inhibitor", || logind.calls() == 1);
    std::thread::sleep(SETTLE);
    let _child = Reaped(Command::new("sleep").arg("60").spawn().unwrap());
    streams(&svc, &[]);
    until("the release", || logind.released(0));
}

fn lines_with(part: &str) -> usize {
    logs::lines().iter().filter(|l| l.contains(part)).count()
}

#[test]
fn test_a_refusal_is_logged_once_and_the_next_stream_tries_again() {
    covers!("F-HST-32");
    logs::capture();
    let cause = "refused by the awake test's logind";
    let logind = Logind::default();
    *logind.refuse.lock().unwrap() = Some(cause.to_owned());
    let client = logind.start();
    let w = World::new();
    let svc = serve(&w, Bus::Ready(client));
    let a = ("stream-a", StreamPhase::Streaming);
    let b = ("stream-b", StreamPhase::Streaming);
    streams(&svc, &[a]);
    until("the first try", || logind.calls() == 1);
    std::thread::sleep(SETTLE);
    streams(&svc, &[a, b]);
    until("the try at the next start", || logind.calls() == 2);
    std::thread::sleep(SETTLE);
    // A stream that ends is no start.
    streams(&svc, &[b]);
    std::thread::sleep(SETTLE);
    assert_eq!(logind.calls(), 2);
    assert_eq!(lines_with(cause), 1);
    assert_eq!(local(&svc, &Request::get("/api/v1/state")).status, 200);

    *logind.refuse.lock().unwrap() = None;
    streams(&svc, &[a, b]);
    until("an inhibitor", || logind.calls() == 3);
    std::thread::sleep(SETTLE);
    assert!(!logind.released(2));
}

#[test]
fn test_a_missing_logind_or_bus_leaves_the_service_serving() {
    covers!("F-HST-32");
    logs::capture();
    // A peer that answers nothing, as a bus without logind; then no bus.
    let silent = answering(|b| b);
    for bus in [Bus::Ready(silent), Bus::Address(NO_BUS.to_owned())] {
        let w = World::new();
        let before = lines_with("automatic sleep is not held off");
        let svc = serve(&w, bus);
        streams(&svc, &[("stream-a", StreamPhase::Streaming)]);
        until("the line", || {
            lines_with("automatic sleep is not held off") > before
        });
        streams(&svc, &[]);
        assert_eq!(local(&svc, &Request::get("/api/v1/state")).status, 200);
        svc.stop().unwrap();
    }
}

const KDE: &str = "org.freedesktop.PowerManagement.Inhibit";
const KDE_PATH: &str = "/org/freedesktop/PowerManagement/Inhibit";
const GNOME: &str = "org.gnome.SessionManager";
const GNOME_PATH: &str = "/org/gnome/SessionManager";

/// What the fake desktops were asked, in order.
#[derive(Clone, Default)]
struct Asked {
    log: Arc<Mutex<Vec<String>>>,
    refuse: Arc<Mutex<Option<String>>>,
}

impl Asked {
    fn take(&self, call: String) -> zbus::fdo::Result<u32> {
        let mut log = self.log.lock().unwrap();
        log.push(call);
        match self.refuse.lock().unwrap().clone() {
            Some(why) => Err(zbus::fdo::Error::AccessDenied(why)),
            // The cookie: the number of this call.
            None => Ok(u32::try_from(log.len()).unwrap()),
        }
    }

    fn all(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn count(&self) -> usize {
        self.log.lock().unwrap().len()
    }
}

struct PowerDevil(Asked);

#[zbus::interface(name = "org.freedesktop.PowerManagement.Inhibit")]
impl PowerDevil {
    fn inhibit(&self, application: String, reason: String) -> zbus::fdo::Result<u32> {
        self.0.take(format!("Inhibit {application}|{reason}"))
    }

    fn un_inhibit(&self, cookie: u32) {
        self.0
            .log
            .lock()
            .unwrap()
            .push(format!("UnInhibit {cookie}"));
    }
}

struct GnomeSession(Asked);

#[zbus::interface(name = "org.gnome.SessionManager")]
impl GnomeSession {
    fn inhibit(
        &self,
        app: String,
        window: u32,
        reason: String,
        flags: u32,
    ) -> zbus::fdo::Result<u32> {
        self.0
            .take(format!("Inhibit {app}|{window}|{reason}|{flags}"))
    }

    fn uninhibit(&self, cookie: u32) {
        self.0
            .log
            .lock()
            .unwrap()
            .push(format!("Uninhibit {cookie}"));
    }
}

/// A private session bus, gone with the test.
struct SessionBus {
    daemon: Child,
    address: String,
    _dir: tempfile::TempDir,
}

impl Drop for SessionBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

impl SessionBus {
    fn start() -> SessionBus {
        let dir = tempfile::tempdir().unwrap();
        let (daemon, address) = bus::daemon(dir.path());
        SessionBus {
            daemon,
            address,
            _dir: dir,
        }
    }

    fn bus(&self) -> Bus {
        Bus::Address(self.address.clone())
    }

    /// A desktop on this bus, answering on a thread of its own until it is
    /// dropped; its connection closes then, and its name has no owner.
    fn desktop(&self, name: &'static str, asked: &Asked) -> Desktop {
        let (address, asked) = (self.address.clone(), asked.clone());
        let (ready, waits) = mpsc::channel();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let builder = Builder::address(address.as_str());
                let builder = if name == KDE {
                    builder.serve_at(KDE_PATH, PowerDevil(asked))
                } else {
                    builder.serve_at(GNOME_PATH, GnomeSession(asked))
                };
                let _conn = builder.name(name).build().await.unwrap();
                ready.send(()).unwrap();
                let _ = stopped.await;
            });
        });
        waits.recv().unwrap();
        Desktop {
            stop: Some(stop),
            thread: Some(thread),
        }
    }
}

struct Desktop {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        drop(self.stop.take());
        let _ = self.thread.take().map(std::thread::JoinHandle::join);
    }
}

const A: (&str, StreamPhase) = ("stream-a", StreamPhase::Streaming);
const B: (&str, StreamPhase) = ("stream-b", StreamPhase::Streaming);

#[test]
fn test_powerdevil_is_asked_first_and_logind_not() {
    covers!("F-HST-32");
    let session = SessionBus::start();
    let (kde, gnome, logind) = (Asked::default(), Asked::default(), Logind::default());
    let _kde = session.desktop(KDE, &kde);
    let _gnome = session.desktop(GNOME, &gnome);
    let w = World::new();
    let svc = serve_on(&w, session.bus(), Bus::Ready(logind.start()));

    streams(&svc, &[A]);
    until("the hold", || kde.count() == 1);
    streams(&svc, &[A, B]);
    std::thread::sleep(SETTLE);
    streams(&svc, &[B]);
    std::thread::sleep(SETTLE);
    assert_eq!(kde.all(), ["Inhibit podstage|A device is streaming"]);

    streams(&svc, &[]);
    until("the release", || kde.count() == 2);
    assert_eq!(kde.all()[1], "UnInhibit 1");
    streams(&svc, &[A]);
    until("the next hold", || kde.count() == 3);
    assert_eq!(logind.calls(), 0);
    assert_eq!(gnome.count(), 0);
}

#[test]
fn test_gnome_holds_suspend_only_and_lets_go_on_a_service_stop() {
    covers!("F-HST-32");
    let session = SessionBus::start();
    let (gnome, logind) = (Asked::default(), Logind::default());
    let _gnome = session.desktop(GNOME, &gnome);
    let w = World::new();
    let svc = serve_on(&w, session.bus(), Bus::Ready(logind.start()));
    streams(&svc, &[A]);
    until("the hold", || gnome.count() == 1);
    assert_eq!(gnome.all(), ["Inhibit podstage|0|A device is streaming|4"]);
    std::thread::sleep(SETTLE);
    svc.stop().unwrap();
    until("the release", || gnome.count() == 2);
    assert_eq!(gnome.all()[1], "Uninhibit 1");
    assert_eq!(logind.calls(), 0);
}

#[test]
fn test_a_session_bus_without_a_desktop_asks_logind() {
    covers!("F-HST-32");
    logs::capture();
    let session = SessionBus::start();
    let logind = Logind::default();
    let w = World::new();
    let svc = serve_on(&w, session.bus(), Bus::Ready(logind.start()));
    streams(&svc, &[A]);
    until("an inhibitor", || logind.calls() == 1);
    // A desktop that is not there is no fault.
    assert_eq!(lines_with("NameHasNoOwner") + lines_with("no such name"), 0);
    streams(&svc, &[]);
    until("the release", || logind.released(0));
}

#[test]
fn test_a_desktop_that_refuses_falls_back_to_logind() {
    covers!("F-HST-32");
    logs::capture();
    let cause = "refused by the awake test's desktop";
    let session = SessionBus::start();
    let (kde, logind) = (Asked::default(), Logind::default());
    *kde.refuse.lock().unwrap() = Some(cause.to_owned());
    let _kde = session.desktop(KDE, &kde);
    let w = World::new();
    let svc = serve_on(&w, session.bus(), Bus::Ready(logind.start()));
    for take in 1..=2 {
        streams(&svc, &[A]);
        until("logind's inhibitor", || logind.calls() == take);
        streams(&svc, &[]);
        until("the release", || logind.released(take - 1));
    }
    assert_eq!(kde.count(), 2);
    assert_eq!(lines_with(cause), 1);
}

#[test]
fn test_a_restarted_desktop_is_asked_again() {
    covers!("F-HST-32");
    let session = SessionBus::start();
    let (kde, logind) = (Asked::default(), Logind::default());
    let first = session.desktop(KDE, &kde);
    let w = World::new();
    let svc = serve_on(&w, session.bus(), Bus::Ready(logind.start()));
    streams(&svc, &[A]);
    until("the hold", || kde.count() == 1);
    std::thread::sleep(SETTLE);

    drop(first);
    until("logind meanwhile", || logind.calls() == 1);
    std::thread::sleep(SETTLE);
    assert!(!logind.released(0));

    let _second = session.desktop(KDE, &kde);
    until("the hold again", || kde.count() == 2);
    until("logind let go", || logind.released(0));
    std::thread::sleep(SETTLE);
    assert_eq!((kde.count(), logind.calls()), (2, 1));
}

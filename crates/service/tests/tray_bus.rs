//! The item on a session bus: a private `dbus-daemon`, a fake
//! StatusNotifierWatcher in this process, and the service with its tray in
//! a child process (`ksni` takes the session bus from the environment, and
//! a test does not set the environment of its own process).
//!
//! The child is this binary again, running only [`child_service_with_tray`]
//! with `DBUS_SESSION_BUS_ADDRESS` naming the private bus. It is ignored
//! in a normal run and does nothing outside the parent's call.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use podstage_service::ServeOpts;
use podstage_service::server::Bus;
use podstage_service::tray::TrayOpts;
use podstage_service::tray::menu::WAITS_FOR_HOST;
use podstage_service::tray::run::Checked;
use podstage_testkit::{World, covers};
use zbus::fdo::DBusProxy;
use zbus::{OwnedVariant, Variant};

use crate::common::tray::quit_stand_in;
use crate::common::{opts, start_with};

const DAEMON: &str = "/usr/bin/dbus-daemon";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WAIT: Duration = podstage_testkit::wait::LIVENESS;

/// Set by the parent for its child.
const CHILD_ENV: &str = "PODSTAGE_TEST_TRAY_CHILD";

/// The child's part: the service with its tray on the session bus the
/// environment names, until something stops it. Without [`CHILD_ENV`] it
/// does nothing: in a run with the ignored tests it would install the
/// product's logger in the process of the other tests.
#[test]
#[ignore = "the child of test_the_item_on_the_session_bus"]
fn child_service_with_tray() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    // The parent waits for a line of the tray's log.
    podstage_service::logger::Logger::install();
    let world = World::new();
    world.config("schema = 1\n");
    let svc = start_with(
        &world,
        ServeOpts {
            tray: Some(TrayOpts {
                bus: Bus::Session,
                lang: "en".to_owned(),
                doctor: Arc::new(|_| Checked::default()),
            }),
            stand_ins: vec![("settings.quit", quit_stand_in as _)],
            // A free loopback port: web.port's default may be taken.
            ..opts()
        },
    );
    let stop = svc.shared().stop_signal();
    let until = Instant::now() + WAIT;
    while !*stop.borrow() {
        assert!(Instant::now() < until, "nothing stopped the service");
        std::thread::sleep(Duration::from_millis(20));
    }
    svc.stop().unwrap();
}

/// The watcher: records each registration.
#[derive(Clone, Default)]
struct Watcher {
    items: Arc<Mutex<Vec<String>>>,
    /// The next reads of the host property that fail, as of a panel that
    /// is restarting.
    failures: Arc<AtomicUsize>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: String) {
        self.items.lock().unwrap().push(service);
    }

    fn register_status_notifier_host(&self, _service: String) {}

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> zbus::fdo::Result<bool> {
        let failed = self
            .failures
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
        match failed {
            Ok(_) => Err(zbus::fdo::Error::Failed("the panel is restarting".into())),
            Err(_) => Ok(true),
        }
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().unwrap().clone()
    }
}

/// The child with its tray on the bus at `address`.
fn tray_child(address: &str, log: Stdio) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tray_bus::child_service_with_tray",
            "--ignored",
            "--nocapture",
        ])
        .env("DBUS_SESSION_BUS_ADDRESS", address)
        .env(CHILD_ENV, "1")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap()
}

/// The lines of `log`, each passed on to this process's stderr.
fn lines(log: ChildStderr) -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(log).lines().map_while(Result::ok) {
            eprintln!("{line}");
            let _ = tx.send(line);
        }
    });
    rx
}

/// Kills and reaps the process when a test ends, a failed one too.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A `dbus-daemon` on a socket in `dir`; its address.
fn daemon(dir: &Path) -> (Child, String) {
    assert!(
        Path::new(DAEMON).exists(),
        "{DAEMON} is missing: the tray's bus test needs it"
    );
    let mut child = Command::new(DAEMON)
        .args(["--session", "--nofork", "--print-address=1", "--nopidfile"])
        .arg(format!("--address=unix:path={}", dir.join("bus").display()))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start dbus-daemon");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .expect("read the bus address");
    (child, line.trim().to_owned())
}

async fn until<F: std::future::Future<Output = bool>>(what: &str, mut done: impl FnMut() -> F) {
    let end = Instant::now() + WAIT;
    while !done().await {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The bus names of the item of process `pid`.
async fn item_names(dbus: &DBusProxy<'_>, pid: u32) -> Vec<String> {
    let prefix = format!("org.kde.StatusNotifierItem-{pid}-");
    dbus.list_names()
        .await
        .unwrap()
        .into_iter()
        .map(|n| n.to_string())
        .filter(|n| n.starts_with(&prefix))
        .collect()
}

/// The ids and labels of a dbusmenu layout's top entries, in order: each
/// child is a variant holding `(ia{sv}av)`.
fn entries(kids: &[OwnedVariant]) -> Vec<(i32, String)> {
    kids.iter()
        .map(|kid| {
            let kid: &Variant<'_> = kid;
            let kid = match kid {
                Variant::Variant(v) => v.as_ref(),
                v => v,
            };
            let Variant::Structure(k) = kid else {
                panic!("a child is a structure: {kid:?}");
            };
            let Variant::I32(id) = k.fields()[0] else {
                panic!("a child's id is an i32");
            };
            let Variant::Dict(props) = &k.fields()[1] else {
                panic!("a child's properties are a dict");
            };
            let label: Option<String> = props.get(&"label").unwrap();
            (id, label.unwrap_or_default())
        })
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn test_the_item_on_the_session_bus() {
    covers!("F-TRY-01", "T-TRY-03", "T-TRY-05");
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, address) = daemon(dir.path());
    let conn = zbus::connection::Builder::address(address.as_str())
        .build()
        .await
        .unwrap();
    let dbus = DBusProxy::new(&conn).await.unwrap();

    // The tray starts while no host runs: the item waits on the bus.
    let mut child = tray_child(&address, Stdio::piped());
    let log = lines(child.stderr.take().unwrap());
    let pid = child.id();
    until("the item's name", || async {
        !item_names(&dbus, pid).await.is_empty()
    })
    .await;
    let name = item_names(&dbus, pid).await.remove(0);
    // `ksni` takes the name before it follows the watcher's: a host that
    // appears in between gets the item twice. The line follows the first,
    // refused registration, so the host below gets it once.
    until("the item to wait for a host", || async {
        log.try_iter().any(|line| line.contains(WAITS_FOR_HOST))
    })
    .await;

    // A host appears: the item registers with it, and again when it
    // comes back (`ksni` follows the watcher's name).
    let watcher = Watcher::default();
    let items = watcher.items.clone();
    conn.object_server()
        .at("/StatusNotifierWatcher", watcher)
        .await
        .unwrap();
    conn.request_name(WATCHER).await.unwrap();
    until("the registration", || async {
        items.lock().unwrap().len() == 1
    })
    .await;
    assert_eq!(items.lock().unwrap()[0], name);
    conn.release_name(WATCHER).await.unwrap();
    conn.request_name(WATCHER).await.unwrap();
    until("the second registration", || async {
        items.lock().unwrap().len() == 2
    })
    .await;

    // What a host reads.
    let item = zbus::Proxy::new(
        &conn,
        name.as_str(),
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
    )
    .await
    .unwrap();
    let id: String = item.get_property("Id").await.unwrap();
    assert!(id.starts_with("podstage"), "{id}");
    let status: String = item.get_property("Status").await.unwrap();
    assert_eq!(status, "Active");
    let menu = zbus::Proxy::new(&conn, name.as_str(), "/MenuBar", "com.canonical.dbusmenu")
        .await
        .unwrap();
    let reply = menu
        .call_method("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
        .await
        .unwrap();
    type Layout = (u32, (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>));
    let (_rev, (_root, _props, kids)): Layout = reply.body().deserialize().unwrap();
    let entries = entries(&kids);
    let labels: Vec<&str> = entries.iter().map(|(_, l)| l.as_str()).collect();
    assert_eq!(labels.first(), Some(&"○ stopped"), "{labels:?}");
    assert!(labels.contains(&"Open podstage"), "{labels:?}");
    assert!(labels.contains(&"Start at login"), "{labels:?}");
    let quit = entries
        .iter()
        .find(|(_, l)| l == "Quit")
        .expect("a Quit entry")
        .0;

    // Quit with nothing running stops the service; the item leaves the
    // bus with it and the child ends well.
    menu.call_method("Event", &(quit, "clicked", Variant::from(""), 0u32))
        .await
        .unwrap();
    until("the item to leave", || async {
        item_names(&dbus, pid).await.is_empty()
    })
    .await;
    let end = Instant::now() + WAIT;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < end, "the child did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(status.success(), "{status}");
    daemon.kill().unwrap();
    daemon.wait().unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_tray_that_fails_to_start_is_tried_again() {
    covers!("F-TRY-01");
    let dir = tempfile::tempdir().unwrap();
    let (daemon, address) = daemon(dir.path());
    let _daemon = Reaped(daemon);
    let watcher = Watcher::default();
    watcher.failures.store(1, Ordering::SeqCst);
    let items = watcher.items.clone();
    let conn = zbus::connection::Builder::address(address.as_str())
        .serve_at("/StatusNotifierWatcher", watcher)
        .name(WATCHER)
        .build()
        .await
        .unwrap();
    let dbus = DBusProxy::new(&conn).await.unwrap();

    let child = Reaped(tray_child(&address, Stdio::inherit()));
    let pid = child.0.id();
    until("the second registration", || async {
        items.lock().unwrap().len() == 2
    })
    .await;
    let name = items.lock().unwrap()[1].clone();
    until("the item's name", || async {
        item_names(&dbus, pid).await == [name.clone()]
    })
    .await;
}

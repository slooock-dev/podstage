//! A fake avahi for the discovery tests: it answers on one end of a
//! peer-to-peer pair, gives every entry group a path of its own, and
//! refuses a second live group of one name, as avahi does.

use std::ffi::OsString;
use std::time::{Duration, Instant};

use std::sync::{Arc, Mutex};

use super::bus::{PEER, WAIT, pair};
use super::{LAN_ON, opts, start_with};
use podstage_service::discovery::Discovery;
use podstage_service::server::{Bus, DiscoveryOpts};
use podstage_service::{Running, ServeOpts};
use podstage_testkit::World;
use zbus::{Connection, OwnedObjectPath};

type Log = Arc<Mutex<Vec<String>>>;

pub const DAEMON: &str = "org.freedesktop.DBus";
pub const STRANGER: &str = ":1.66";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.Avahi")]
enum AvahiError {
    #[zbus(error)]
    ZBus(zbus::Error),
    CollisionError(String),
}

/// An entry group of the fake.
pub struct Made {
    path: String,
    name: Option<String>,
    /// The service type: a name collides only within its type.
    kind: Option<String>,
    committed: bool,
    freed: bool,
}

/// What the fake avahi does.
#[derive(Clone, Default)]
pub struct Script {
    pub log: Log,
    /// Names that `AddService` refuses as taken.
    pub taken: Arc<Mutex<Vec<String>>>,
    /// Names that `Commit` refuses as taken.
    pub commit_taken: Arc<Mutex<Vec<String>>>,
    pub groups: Arc<Mutex<Vec<Made>>>,
    pub refuse: bool,
    /// Signals the fake sends, in order, while it makes the next group:
    /// they queue behind the publish that waits for the reply.
    pub inject: Arc<Mutex<Vec<zbus::Message>>>,
    /// What `GetAlternativeServiceName` answers instead of `<name> #2`.
    pub alternative: Option<String>,
}

impl Script {
    /// `(path, name)` of the groups that stand.
    pub fn live(&self) -> Vec<(String, String)> {
        self.groups
            .lock()
            .unwrap()
            .iter()
            .filter(|g| !g.freed && g.committed)
            .filter_map(|g| Some((g.path.clone(), g.name.clone()?)))
            .collect()
    }

    /// Avahi is gone: its groups with it.
    pub fn forget(&self) {
        for g in self.groups.lock().unwrap().iter_mut() {
            g.freed = true;
        }
    }

    pub fn count(&self, line: &str) -> usize {
        lines(self).iter().filter(|l| *l == line).count()
    }
}

/// A signal as the bus would deliver it: `sender` is the connection that
/// emitted it.
pub fn signal<B>(sender: &str, path: &str, iface: &str, member: &str, body: &B) -> zbus::Message
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    zbus::Message::signal(path, iface, member)
        .sender(sender)
        .build(body)
        .unwrap()
}

pub fn owner_changed(sender: &str, old: &str, new: &str) -> zbus::Message {
    signal(
        sender,
        "/org/freedesktop/DBus",
        DAEMON,
        "NameOwnerChanged",
        &("org.freedesktop.Avahi", old, new),
    )
}

pub fn group_state(sender: &str, path: &str, state: i32) -> zbus::Message {
    signal(
        sender,
        path,
        "org.freedesktop.Avahi.EntryGroup",
        "StateChanged",
        &(state, ""),
    )
}

pub fn server_state(sender: &str, state: i32) -> zbus::Message {
    signal(
        sender,
        "/",
        "org.freedesktop.Avahi.Server",
        "StateChanged",
        &(state, ""),
    )
}

struct Server(Script);

#[zbus::interface(name = "org.freedesktop.Avahi.Server")]
impl Server {
    async fn entry_group_new(
        &self,
        #[zbus(connection)] conn: &Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        self.0.log.lock().unwrap().push("EntryGroupNew".into());
        if self.0.refuse {
            return Err(zbus::fdo::Error::Failed("refused".into()));
        }
        let queued: Vec<zbus::Message> = self.0.inject.lock().unwrap().drain(..).collect();
        for msg in &queued {
            conn.send(msg).await?;
        }
        let path = {
            let mut groups = self.0.groups.lock().unwrap();
            let path = format!("/Client1/EntryGroup{}", groups.len() + 1);
            groups.push(Made {
                path: path.clone(),
                name: None,
                kind: None,
                committed: false,
                freed: false,
            });
            path
        };
        conn.object_server()
            .at(path.as_str(), Group(self.0.clone(), path.clone()))
            .await?;
        Ok(OwnedObjectPath::try_from(path).unwrap())
    }

    fn get_alternative_service_name(&self, name: String) -> String {
        self.0
            .log
            .lock()
            .unwrap()
            .push(format!("Alternative {name}"));
        self.0
            .alternative
            .clone()
            .unwrap_or_else(|| format!("{name} #2"))
    }
}

struct Group(Script, String);

impl Group {
    fn with<T>(&self, f: impl FnOnce(&mut Made) -> T) -> T {
        let mut groups = self.0.groups.lock().unwrap();
        f(groups.iter_mut().find(|g| g.path == self.1).unwrap())
    }
}

#[zbus::interface(name = "org.freedesktop.Avahi.EntryGroup")]
impl Group {
    #[allow(clippy::too_many_arguments)]
    fn add_service(
        &self,
        interface: i32,
        protocol: i32,
        flags: u32,
        name: String,
        kind: String,
        domain: String,
        host: String,
        port: u16,
        txt: Vec<Vec<u8>>,
    ) -> Result<(), AvahiError> {
        let txt: Vec<String> = txt
            .into_iter()
            .map(|t| String::from_utf8(t).unwrap())
            .collect();
        self.0.log.lock().unwrap().push(format!(
            "AddService {interface} {protocol} {flags} {name} {kind} [{domain}] [{host}] {port} {txt:?}"
        ));
        self.with(|g| {
            g.name = Some(name.clone());
            g.kind = Some(kind.clone());
        });
        if self.0.taken.lock().unwrap().contains(&name) {
            return Err(AvahiError::CollisionError(name));
        }
        Ok(())
    }

    fn add_address(
        &self,
        interface: i32,
        protocol: i32,
        flags: u32,
        name: String,
        address: String,
    ) -> Result<(), AvahiError> {
        self.0.log.lock().unwrap().push(format!(
            "AddAddress {interface} {protocol} {flags} {name} {address}"
        ));
        Ok(())
    }

    fn commit(&self) -> Result<(), AvahiError> {
        self.0.log.lock().unwrap().push("Commit".into());
        let name = self.with(|g| g.name.clone()).unwrap_or_default();
        let kind = self.with(|g| g.kind.clone());
        let twin = self.0.groups.lock().unwrap().iter().any(|g| {
            g.committed
                && !g.freed
                && g.path != self.1
                && g.name.as_deref() == Some(name.as_str())
                && g.kind == kind
        });
        if twin || self.0.commit_taken.lock().unwrap().contains(&name) {
            return Err(AvahiError::CollisionError(name));
        }
        self.with(|g| g.committed = true);
        Ok(())
    }

    fn free(&self) {
        self.0.log.lock().unwrap().push("Free".into());
        self.with(|g| g.freed = true);
    }
}

/// `(script, avahi's end, the service's end)`.
pub async fn avahi(script: Script) -> (Script, Connection, Connection) {
    let a = script.clone();
    let (peer, svc) = pair(move |bld| bld.serve_at("/", Server(a))).await;
    (script, peer, svc)
}

/// A fake avahi that holds its name on the bus at `address`. It leaves with
/// the connection.
pub async fn on_bus(script: &Script, address: &str) -> Connection {
    zbus::connection::Builder::address(address)
        .serve_at("/", Server(script.clone()))
        .name("org.freedesktop.Avahi")
        .build()
        .await
        .expect("avahi's name on the bus")
}

pub fn lines(script: &Script) -> Vec<String> {
    script.log.lock().unwrap().clone()
}

pub async fn until(what: &str, cond: impl Fn() -> bool) {
    let end = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Stops the service on a thread of its own: its connection to the fake
/// avahi needs this test's runtime to wind down, so the test must not block
/// it.
pub async fn stop(service: Running) {
    tokio::task::spawn_blocking(move || drop(service))
        .await
        .unwrap();
}

pub fn with_discovery(bus: Connection) -> ServeOpts {
    ServeOpts {
        discovery: Some(DiscoveryOpts {
            bus: Bus::Ready(bus),
            node: Some(OsString::from("podstage")),
        }),
        ..opts()
    }
}

/// The names `AddService` was called with.
pub fn adds(script: &Script) -> Vec<String> {
    lines(script)
        .into_iter()
        .filter_map(|l| {
            let rest = l.strip_prefix("AddService -1 -1 0 ")?;
            Some(rest.split(" _podstage._tcp").next()?.to_owned())
        })
        .collect()
}

/// A started service with LAN access on and a fake avahi.
pub async fn started(script: Script) -> (Script, Connection, Running, World) {
    let world = World::new();
    world.config(LAN_ON);
    let (script, peer, bus) = avahi(script).await;
    let service = start_with(&world, with_discovery(bus));
    (script, peer, service, world)
}

/// Sends `end`, a signal that withdraws the record: once the record is
/// withdrawn, every signal sent before it on the same stream (one per
/// signal kind and interface) has been handled. Streams are polled in no
/// fixed order, so a barrier on another kind proves nothing.
pub async fn barrier(peer: &Connection, end: zbus::Message, script: &Script, handle: &Discovery) {
    peer.send(&end).await.unwrap();
    let limit = Instant::now() + Duration::from_secs(3);
    while handle.published() {
        assert!(
            Instant::now() < limit,
            "the barrier did not act: {:?}, standing {:?}",
            lines(script),
            script.live()
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Avahi's owner leaves the bus.
pub fn gone() -> zbus::Message {
    owner_changed(DAEMON, PEER, "")
}

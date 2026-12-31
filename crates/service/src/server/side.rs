//! What runs beside the listeners: the watch over the requests of running
//! sessions, always, and the mDNS record, the tray, the companion and the
//! hold on automatic sleep, each optional (`ServeOpts.discovery`,
//! `ServeOpts.tray`, `ServeOpts.companion`, `ServeOpts.awake`) and off by
//! default. None of them can stop the
//! service from serving: a failure is one log line.

use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinHandle;
use zbus::Connection;

use super::Shared;
use crate::awake;
use crate::companion::{self, CompanionOpts};
use crate::discovery::{self, Ended};
use crate::requests_watch;
use crate::tray::{TrayOpts, bus as tray};

/// How long a call on a bus the service connected to waits for its answer:
/// an avahi that does not answer must not stall the record's task.
pub const CALL_WAIT: Duration = Duration::from_secs(5);

/// A D-Bus connection: an address to connect to, the session bus as zbus
/// finds it, or one already made (a test passes one end of a peer-to-peer
/// pair). The service's code reads no environment for it: the caller
/// names the bus.
pub enum Bus {
    Address(String),
    /// The session bus at the address zbus reads from the process
    /// environment (`DBUS_SESSION_BUS_ADDRESS`, else
    /// `$XDG_RUNTIME_DIR/bus`). The tray's item uses that bus whatever is
    /// named here (`ksni` takes no connection), so the tray names this one
    /// and both agree.
    Session,
    Ready(Connection),
    /// Connections handed out one per connect, in order; a connect past the
    /// last fails. A test's way to end a connection and serve the next.
    #[cfg(feature = "stand-ins")]
    Queue(std::sync::Mutex<std::collections::VecDeque<Connection>>),
}

impl Bus {
    pub(crate) async fn connect(&self) -> zbus::Result<Connection> {
        let builder = match self {
            Bus::Ready(conn) => return Ok(conn.clone()),
            #[cfg(feature = "stand-ins")]
            Bus::Queue(queue) => {
                let next = queue
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .pop_front();
                return next.ok_or_else(|| zbus::Error::Failure("no connection left".into()));
            }
            Bus::Address(address) => zbus::connection::Builder::address(address.as_str()),
            Bus::Session => zbus::connection::Builder::session(),
        };
        builder.method_timeout(CALL_WAIT).build().await
    }
}

/// The mDNS record: the system bus, where avahi lives.
pub struct DiscoveryOpts {
    pub bus: Bus,
    /// The machine's node name, which names the record; None reads it
    /// from the system. A test sets it.
    pub node: Option<std::ffi::OsString>,
}

/// The hold on automatic sleep while a device streams ([`crate::awake`]).
pub struct AwakeOpts {
    /// Where the desktop's own inhibit interface is asked first.
    pub session: Bus,
    /// Where logind lives, asked without such a desktop.
    pub system: Bus,
    /// The environment's language, for a config that says `auto`: the
    /// reason the desktop shows.
    pub lang: String,
}

/// What `serve` starts beside the listeners.
pub(crate) struct Beside {
    pub(crate) discovery: Option<DiscoveryOpts>,
    pub(crate) tray: Option<TrayOpts>,
    pub(crate) companion: Option<CompanionOpts>,
    pub(crate) awake: Option<AwakeOpts>,
}

pub(crate) fn spawn(shared: &Arc<Shared>, beside: Beside) -> Vec<JoinHandle<()>> {
    let mut tasks = vec![tokio::spawn(requests_watch::run(shared.clone()))];
    if let Some(opts) = beside.discovery {
        tasks.push(tokio::spawn(publish(shared.clone(), opts)));
    }
    if let Some(opts) = beside.tray {
        tasks.push(tokio::spawn(tray::run(shared.clone(), opts)));
    }
    if let Some(opts) = beside.awake {
        tasks.push(tokio::spawn(awake::run(shared.clone(), opts)));
    }
    if let Some(opts) = beside.companion {
        tasks.extend(companion::spawn(shared, opts));
    }
    tasks
}

/// How long the record's task waits before it connects again after its
/// connection ended, and between failed tries of that.
pub const RECONNECT_WAIT: Duration = Duration::from_secs(1);

/// Connects tried after a connection ended before the task waits for the
/// next `set` instead. Refilled by a connection that stood [`STEADY`].
pub const RECONNECTS: u32 = 30;

/// How long a connection stands before its end counts as a new outage.
const STEADY: Duration = Duration::from_secs(60);

/// What the record's task does before its next connect.
enum Next {
    /// Connect while a port is wanted, at once.
    Now,
    /// Connect at the next `set` that wants a port.
    Set,
    /// Connect after [`RECONNECT_WAIT`], while a port is wanted.
    Again,
}

/// Connects when a port is first wanted, not before: a service without LAN
/// access never touches the bus. An unreachable bus at the first connect
/// is one line; the next `set` that wants a port tries again. A connection
/// that ends (a restart of the bus daemon) is connected again by itself,
/// every [`RECONNECT_WAIT`], at most [`RECONNECTS`] times per outage; past
/// that the record stays away until the next `set` that wants a port, with
/// one warn line.
async fn publish(shared: Arc<Shared>, opts: DiscoveryOpts) {
    let mut feed = shared.discovery.feed();
    let mut stop = shared.stop.subscribe();
    let mut next = Next::Now;
    let mut left = RECONNECTS;
    loop {
        if matches!(next, Next::Again) {
            tokio::select! {
                _ = discovery::stopped(&mut stop) => return,
                () = tokio::time::sleep(RECONNECT_WAIT) => {}
            }
        }
        let wanted = tokio::select! {
            _ = discovery::stopped(&mut stop) => return,
            wanted = feed.wanted(matches!(next, Next::Set)) => wanted,
        };
        if !wanted {
            return;
        }
        let connected = tokio::select! {
            _ = discovery::stopped(&mut stop) => return,
            connected = opts.bus.connect() => connected,
        };
        let again = match connected {
            Ok(conn) => {
                let since = tokio::time::Instant::now();
                match discovery::run(conn, opts.node.clone(), &mut feed, &mut stop).await {
                    Ended::Stopped => return,
                    Ended::Lost => {
                        if since.elapsed() >= STEADY {
                            left = RECONNECTS;
                        }
                        true
                    }
                }
            }
            Err(e) if matches!(next, Next::Again) => {
                log::debug!("the system bus is not back yet: {e}");
                true
            }
            Err(e) => {
                log::info!("no mDNS record, the system bus is not available: {e}");
                false
            }
        };
        next = match (again, left) {
            (false, _) => Next::Set,
            (true, 0) => {
                log::warn!(
                    "the system bus did not come back, no mDNS record until the LAN listener opens again"
                );
                left = RECONNECTS;
                Next::Set
            }
            (true, _) => {
                left -= 1;
                Next::Again
            }
        };
    }
}

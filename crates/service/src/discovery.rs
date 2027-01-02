//! The mDNS records through avahi's D-Bus interface, so a device of the
//! home network finds the host: `_podstage._tcp` for the web UI and the
//! clients, and `_nvstream._tcp` for Moonlight while the head runs (plan
//! decision 9: the head's own responder is off). No helper process runs.
//!
//! [`Discovery`] is the handle in `Shared`: whoever opens or closes the LAN
//! listener calls [`Discovery::set`], the companion [`Discovery::set_head`]
//! as the head comes and goes, and [`run`] publishes, moves or withdraws
//! each record to match, without a restart of the service.
//! [`Discovery::published`] says whether the `_podstage._tcp` record
//! stands now, [`Discovery::head_published`] the Moonlight one.
//!
//! The Moonlight record is IPv4 only: the head listens on IPv4 only, and
//! an IPv6 address is one Moonlight tries first and is refused at. The
//! service record goes over IPv4 mDNS, and its target is a host name of
//! its own ([`head_host`]) whose only records are the IPv4 address of
//! each interface on that interface ([`Discovery::set_head_addresses`],
//! without reverse records, which would collide with avahi's own). It is
//! never avahi's host name: avahi answers that one with its IPv6
//! addresses too, over IPv4 mDNS as well. Without addresses it falls back
//! to avahi's host name. The record is named with the host name
//! (`host.name` through `safe_name`), on the head's port base, without TXT.
//!
//! What holds, and what breaks silently without it:
//! - The record's name is the machine's short host name ([`short_name`]),
//!   the word a person knows the host by. On a collision (at `AddService`, at
//!   `Commit`, or later as the entry group's `StateChanged` to COLLISION) the
//!   next name is avahi's `GetAlternativeServiceName`, bounded in length and
//!   characters before it is used; without the rename a second podstage host
//!   on the LAN is invisible. At most [`TRIES`] names are tried.
//! - An avahi that restarts forgets every entry group. The service follows
//!   the bus name `org.freedesktop.Avahi` by signal (no polling) and
//!   publishes again; so it does when avahi starts after the service. The
//!   unique name of the peer that made the live group is remembered (R).
//!   `NameOwnerChanged(old, new)` is handled by this table and nothing else;
//!   signals queue behind a publish, so one can be about a peer whose groups
//!   this process no longer holds; acting on it leaves a group untracked and
//!   the record twice, the second as "name #2":
//!
//!   | old | new | `live`, R | wire |
//!   |-----|-----|-----------|------|
//!   | R | empty | dropped, R cleared | none: the groups left with avahi |
//!   | not R | empty | kept | none: an earlier peer |
//!   | R | R | kept if a group stands, else made | none, or a publish when wanted |
//!   | not R | R | as the row above | as the row above |
//!   | R | other | old group freed, then made anew | Free when a group stands, then publish when wanted |
//!   | not R | other | old group freed, then made anew | Free when a group stands, then publish when wanted |
//! - Avahi announcing its host name anew (its server state leaves RUNNING)
//!   forgets the groups as well: the record is withdrawn, and published
//!   again at RUNNING.
//! - Every other process on the bus can emit signals with avahi's names.
//!   `NameOwnerChanged` counts only from the bus daemon, a group's or the
//!   server's `StateChanged` only from the remembered avahi peer; anything
//!   else would withdraw or rename the record on a stranger's word.
//! - No avahi, or one that refuses, is one log line, never an error of the
//!   start; a failure of an established record is logged once. While
//!   neither record is wanted the bus is not connected.
//! - While nobody holds avahi's bus name (a server image without avahi), the
//!   service answers mDNS queries for the same records itself ([`Own`]).
//!   Never both: one name with two responders is a conflict, and avahi
//!   renames the record. So the own one ends, its goodbye sent, before
//!   avahi is asked for a record. An avahi that refuses, or is there and
//!   does not answer, keeps its name, and nothing is answered: that is its
//!   administrator's choice. With avahi no socket is opened.
//! - A bus connection that ends (a restart of the bus daemon) takes the
//!   record with it; [`run`] returns [`Ended::Lost`] and the caller
//!   connects again (`server::side`). Without that the record stays away
//!   until the service restarts, with one warn line.
//!
//! The connection is a parameter: the service passes the system bus, a test
//! one end of a peer-to-peer pair, which has no bus daemon.
//!
//! The wire calls live in `avahi`, the record's state and the table in
//! `publisher`, the signal rules and streams in `signals`. The own responder
//! is `own` (task and sockets), `responder` (what is said when), `records`
//! and `packet`.

mod avahi;
mod own;
mod packet;
mod publisher;
mod records;
mod responder;
mod signals;

use std::ffi::{OsStr, OsString};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::sync::watch;
use zbus::Connection;

use self::avahi::absent;
pub(crate) use self::own::Own;
pub use self::own::{Links, Responder};
use self::publisher::Publisher;
use self::signals::{Signal, classify, next, owner_rule, watch as watch_signal};

const NAME: &str = "org.freedesktop.Avahi";
const SERVER: &str = "org.freedesktop.Avahi.Server";
const GROUP: &str = "org.freedesktop.Avahi.EntryGroup";
const COLLISION: &str = "org.freedesktop.Avahi.CollisionError";
const DBUS: &str = "org.freedesktop.DBus";

/// The service type of the record.
pub const SERVICE_TYPE: &str = "_podstage._tcp";

/// The service type of the Moonlight record.
pub const HEAD_SERVICE_TYPE: &str = "_nvstream._tcp";

/// Names tried before a record is given up.
pub const TRIES: u32 = 8;

/// Avahi's "any interface" and "any protocol".
const UNSPEC: i32 = -1;

/// Avahi's protocol IPv4 (`AVAHI_PROTO_INET`).
const INET: i32 = 0;

/// Avahi's `AVAHI_PUBLISH_NO_REVERSE`: an address record without the
/// reverse (`in-addr.arpa`) record.
const NO_REVERSE: u32 = 16;

/// What the Moonlight record's own host name adds to its name.
const HEAD_HOST_SUFFIX: &str = "-ipv4";

/// The entry group states of avahi that matter here.
const STATE_COLLISION: i32 = 3;
const STATE_FAILURE: i32 = 4;

/// The server state in which groups work.
const SERVER_RUNNING: i32 = 2;

/// The longest name of a service (a DNS label).
const NAME_MAX: usize = 63;

/// The name when the machine has none.
const FALLBACK_NAME: &str = "podstage";

/// What the records should be: the LAN listener's port, the Moonlight
/// record's name and port while the head runs, and the host's IPv4
/// addresses by interface index that record resolves to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Want {
    pub lan: Option<u16>,
    pub head: Option<(String, u16)>,
    pub head_addresses: Vec<(i32, Ipv4Addr)>,
}

impl Want {
    fn any(&self) -> bool {
        self.lan.is_some() || self.head.is_some()
    }
}

/// The handle of the records: what the LAN listener's owner and the
/// companion want, and what stands.
pub struct Discovery {
    want: watch::Sender<Want>,
    up: Arc<AtomicBool>,
    head_up: Arc<AtomicBool>,
    handled: Arc<AtomicU64>,
}

impl Default for Discovery {
    fn default() -> Self {
        Discovery::new()
    }
}

impl Discovery {
    pub fn new() -> Discovery {
        Discovery {
            want: watch::channel(Want::default()).0,
            up: Arc::new(AtomicBool::new(false)),
            head_up: Arc::new(AtomicBool::new(false)),
            handled: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The LAN listener is open on `port`, or closed (`None`). Called at
    /// every open and close; the record follows at once. A call with the
    /// port already set makes the record read the host name again.
    pub fn set(&self, port: Option<u16>) {
        self.want.send_modify(|w| w.lan = port);
    }

    /// The head runs and serves Moonlight as `name` on `port`, or does not
    /// (`None`). The Moonlight record follows at once.
    pub fn set_head(&self, head: Option<(String, u16)>) {
        self.want.send_if_modified(|w| {
            let changed = w.head != head;
            w.head = head;
            changed
        });
    }

    /// The host's IPv4 addresses, each with the index of its interface,
    /// for the Moonlight record. The companion sets them every tick; the
    /// record follows a change (DHCP) at once and stands as it is while
    /// they hold.
    pub fn set_head_addresses(&self, addresses: Vec<(i32, Ipv4Addr)>) {
        self.want.send_if_modified(|w| {
            let changed = w.head_addresses != addresses;
            w.head_addresses = addresses;
            changed
        });
    }

    /// The port the record is asked for now: the LAN listener's, None
    /// while LAN access is off.
    pub fn wanted(&self) -> Option<u16> {
        self.want.borrow().lan
    }

    /// The Moonlight record asked for now, None while the head is down or
    /// its ports are closed.
    pub fn head_wanted(&self) -> Option<(String, u16)> {
        self.want.borrow().head.clone()
    }

    /// The Moonlight record stands.
    pub fn head_published(&self) -> bool {
        self.head_up.load(Ordering::Acquire)
    }

    /// A record stands, avahi's or the own responder's:
    /// `ServiceStatus.discovery`. False while the listener is closed, and
    /// after a refusal or a failure.
    pub fn published(&self) -> bool {
        self.up.load(Ordering::Acquire)
    }

    /// How many bus signals the record's task has handled since the start,
    /// believed or not. A signal leaves no other trace when it changes
    /// nothing, so a caller that sent `n` waits for the count to grow by
    /// `n` before it judges what they did.
    pub fn handled(&self) -> u64 {
        self.handled.load(Ordering::Acquire)
    }

    /// What [`run`] reads and writes.
    pub fn feed(&self) -> Feed {
        Feed {
            want: self.want.subscribe(),
            up: self.up.clone(),
            head_up: self.head_up.clone(),
            handled: self.handled.clone(),
        }
    }
}

pub struct Feed {
    want: watch::Receiver<Want>,
    up: Arc<AtomicBool>,
    head_up: Arc<AtomicBool>,
    handled: Arc<AtomicU64>,
}

impl Feed {
    /// Waits until a record is wanted: now, or (with `retry`) at the next
    /// change that wants one. False when the handle is gone.
    pub async fn wanted(&mut self, retry: bool) -> bool {
        if !retry && self.want.borrow_and_update().any() {
            return true;
        }
        loop {
            if self.want.changed().await.is_err() {
                return false;
            }
            if self.want.borrow_and_update().any() {
                return true;
            }
        }
    }
}

/// The host's IPv4 addresses by interface index for
/// [`Discovery::set_head_addresses`]; none when they do not read, with a
/// debug line (the companion asks every tick).
pub fn host_ipv4() -> Vec<(i32, Ipv4Addr)> {
    match podstage_core::sys::interface_ipv4() {
        Ok(list) => list
            .into_iter()
            .filter_map(|(index, address)| Some((i32::try_from(index).ok()?, address)))
            .collect(),
        Err(e) => {
            log::debug!("the host's IPv4 addresses do not read: {e}");
            Vec::new()
        }
    }
}

/// The Moonlight record's own host name for the service name `name`: its
/// letters and digits, every other run of characters one `-`, cut to fit
/// a label with [`HEAD_HOST_SUFFIX`], in `.local`. A rename of the record
/// on a collision renames the host with it.
pub fn head_host(name: &str) -> String {
    host_of(name, HEAD_HOST_SUFFIX)
}

/// The host name of the own responder's `_podstage._tcp` record `name`:
/// what avahi calls a machine of that name, `box-2` for `box #2`.
fn service_host(name: &str) -> String {
    host_of(name, "")
}

fn host_of(name: &str, suffix: &str) -> String {
    let mut label = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            label.push(c.to_ascii_lowercase());
        } else if !label.is_empty() && !label.ends_with('-') {
            label.push('-');
        }
    }
    label.truncate(NAME_MAX - suffix.len());
    let label = label.trim_end_matches('-');
    let label = if label.is_empty() {
        FALLBACK_NAME
    } else {
        label
    };
    format!("{label}{suffix}.local")
}

/// The first label of the node name, at most [`NAME_MAX`] bytes cut on a
/// character boundary; [`FALLBACK_NAME`] for an empty or non-UTF-8 name.
pub fn short_name(node: &OsStr) -> String {
    let first = node
        .to_str()
        .and_then(|n| n.split('.').next())
        .unwrap_or("");
    let mut end = first.len().min(NAME_MAX);
    while !first.is_char_boundary(end) {
        end -= 1;
    }
    match &first[..end] {
        "" => FALLBACK_NAME.to_owned(),
        name => name.to_owned(),
    }
}

/// The record's base name: the machine's, or `node` when a caller names it.
fn base_name(node: Option<&OsStr>) -> String {
    match node {
        Some(node) => short_name(node),
        None => {
            let uname = rustix::system::uname();
            short_name(std::os::unix::ffi::OsStrExt::from_bytes(
                uname.nodename().to_bytes(),
            ))
        }
    }
}

/// A name avahi may hand out: not empty, at most [`NAME_MAX`] bytes, no
/// control character.
fn usable(name: &str) -> bool {
    !name.is_empty() && name.len() <= NAME_MAX && !name.chars().any(char::is_control)
}

/// Why [`run`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The service stops, or the handle is gone: the record is withdrawn.
    Stopped,
    /// The bus connection failed or ended: avahi's record left with it. The
    /// caller connects again.
    Lost,
}

/// Brings the records to what is wanted, through avahi, or through `own`
/// while nobody holds avahi's name.
async fn settle(p: &mut Publisher, own: &mut Own, want: &Want) {
    if own.on() && want.any() && absent(&p.conn).await {
        // It follows what is wanted by itself.
        return;
    }
    own.stop().await;
    p.reconcile(want).await;
    stand_in(p, own, want).await;
}

/// Starts `own` when avahi made nothing and is not there.
async fn stand_in(p: &Publisher, own: &mut Own, want: &Want) {
    if want.any() && p.owner.is_none() && own.can() && absent(&p.conn).await {
        own.start();
    }
}

/// Keeps the record as the handle wants it until the service stops (then
/// withdraws it) or the connection ends. `node` names the machine; None
/// reads the system's. `own` stays as it is when the connection ends.
pub(crate) async fn run(
    conn: Connection,
    node: Option<OsString>,
    feed: &mut Feed,
    own: &mut Own,
    stop: &mut watch::Receiver<bool>,
) -> Ended {
    let Feed {
        want,
        up,
        head_up,
        handled,
    } = feed;
    let mut failed = None;
    let mut owners = watch_signal(&conn, owner_rule(conn.is_bus()), &mut failed).await;
    let groups_rule = signals::signal_rule(Some(NAME), GROUP, "StateChanged", None);
    let mut groups = watch_signal(&conn, groups_rule, &mut failed).await;
    let servers_rule = signals::signal_rule(Some(NAME), SERVER, "StateChanged", None);
    let mut servers = watch_signal(&conn, servers_rule, &mut failed).await;
    if let Some(e) = failed {
        log::warn!("the mDNS record cannot follow an avahi restart, the bus watch failed: {e}");
    }
    let mut p = Publisher::new(conn, node, up.clone(), head_up.clone());
    let first = want.borrow_and_update().clone();
    settle(&mut p, own, &first).await;
    loop {
        let msg = tokio::select! {
            _ = stopped(stop) => break,
            changed = want.changed() => {
                if changed.is_err() {
                    break;
                }
                let now = want.borrow_and_update().clone();
                settle(&mut p, own, &now).await;
                continue;
            }
            msg = next(&mut owners) => msg,
            msg = next(&mut groups) => msg,
            msg = next(&mut servers) => msg,
        };
        let msg = match msg {
            Some(Ok(msg)) => msg,
            lost => {
                let why = lost.and_then(Result::err).map(|e| e.to_string());
                let why = why.as_deref().unwrap_or("it ended");
                if own.on() {
                    log::warn!("the bus is lost, podstage goes on answering mDNS queries: {why}");
                } else {
                    log::warn!("the mDNS record is withdrawn, the bus connection is lost: {why}");
                    p.lost();
                }
                return Ended::Lost;
            }
        };
        let now = want.borrow().clone();
        match classify(&msg, p.owner.as_deref()) {
            Some(Signal::AvahiOwner { old, new }) => {
                if !new.is_empty() {
                    own.stop().await;
                }
                p.avahi_owner(&old, &new, &now).await;
                stand_in(&p, own, &now).await;
            }
            Some(Signal::Group(path, state)) => p.group_state(&path, state).await,
            Some(Signal::Server(state)) => p.server_state(state, &now).await,
            None => {}
        }
        handled.fetch_add(1, Ordering::AcqRel);
    }
    settle(&mut p, own, &Want::default()).await;
    Ended::Stopped
}

/// Returns once the service is asked to stop; the guard of the watch value
/// stays inside, so the caller's future is `Send`.
pub(crate) async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

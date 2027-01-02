//! The calls to avahi's server and entry groups: make, commit, rename on
//! a collision, free, for either record. Each failure that ends a try is one log line here.

use std::net::Ipv4Addr;

use podstage_proto::api::API_LEVEL;
use zbus::{Connection, OwnedObjectPath};

use super::{
    COLLISION, DBUS, GROUP, HEAD_SERVICE_TYPE, INET, NAME, NO_REVERSE, SERVER, SERVICE_TYPE, TRIES,
    UNSPEC, head_host, usable,
};

/// Which record: the service's own or Moonlight's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Record {
    /// `_podstage._tcp` on every protocol, with the version and API level.
    Podstage,
    /// `_nvstream._tcp`, IPv4 only, no TXT, on a host of its own with
    /// IPv4 addresses only: the head listens on IPv4 only.
    Head,
}

impl Record {
    pub(super) fn kind(self) -> &'static str {
        match self {
            Record::Podstage => SERVICE_TYPE,
            Record::Head => HEAD_SERVICE_TYPE,
        }
    }

    fn protocol(self) -> i32 {
        match self {
            Record::Podstage => UNSPEC,
            Record::Head => INET,
        }
    }

    pub(super) fn txt(self) -> Vec<Vec<u8>> {
        match self {
            Record::Podstage => vec![
                format!("version={}", env!("CARGO_PKG_VERSION")).into_bytes(),
                format!("api={API_LEVEL}").into_bytes(),
            ],
            Record::Head => Vec::new(),
        }
    }
}

/// A record that stands.
pub(super) struct Live {
    pub(super) record: Record,
    pub(super) group: OwnedObjectPath,
    /// The name in use, the machine's or avahi's alternative.
    pub(super) name: String,
    /// The machine's name it was made from.
    pub(super) base: String,
    pub(super) port: u16,
    /// The IPv4 addresses by interface index its host resolves to; empty
    /// for avahi's host name.
    pub(super) addresses: Vec<(i32, Ipv4Addr)>,
}

/// The sender of a message as text.
fn sender(msg: &zbus::Message) -> Option<String> {
    msg.header().sender().map(|s| s.to_string())
}

/// The destination of a call: avahi's bus name on a bus, none on a
/// peer-to-peer connection, which has no names.
fn destination(conn: &Connection, name: &'static str) -> Option<&'static str> {
    conn.is_bus().then_some(name)
}

async fn call<B>(
    conn: &Connection,
    path: &str,
    iface: &'static str,
    method: &'static str,
    body: &B,
) -> zbus::Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    conn.call_method(destination(conn, NAME), path, Some(iface), method, body)
        .await
}

/// Nobody holds avahi's name on the bus. False without an answer: a bus
/// that says nothing does not say that avahi is gone.
pub(super) async fn absent(conn: &Connection) -> bool {
    let (to, path, body) = (destination(conn, DBUS), "/org/freedesktop/DBus", &(NAME,));
    let asked = conn.call_method(to, path, Some(DBUS), "NameHasOwner", body);
    match asked.await {
        Ok(reply) => matches!(reply.body().deserialize::<bool>(), Ok(false)),
        Err(e) => {
            log::debug!("the bus does not say whether avahi runs: {e}");
            false
        }
    }
}

fn is_collision(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _) if name.as_str() == COLLISION)
}

pub(super) async fn free(conn: &Connection, group: &OwnedObjectPath) {
    if let Err(e) = call(conn, group.as_str(), GROUP, "Free", &()).await {
        log::info!("cannot withdraw the mDNS record: {e}");
    }
}

pub(super) async fn alternative(conn: &Connection, name: &str) -> zbus::Result<String> {
    let next: String = call(conn, "/", SERVER, "GetAlternativeServiceName", &(name,))
        .await?
        .body()
        .deserialize()?;
    if usable(&next) {
        Ok(next)
    } else {
        Err(zbus::Error::Failure(format!(
            "an unusable name of {} bytes",
            next.len()
        )))
    }
}

enum Added {
    Done(OwnedObjectPath),
    Collision,
}

/// The host's address records, then the service record on that host:
/// avahi's host name without addresses.
async fn add_records(
    conn: &Connection,
    group: &OwnedObjectPath,
    record: Record,
    name: &str,
    port: u16,
    addresses: &[(i32, Ipv4Addr)],
) -> zbus::Result<()> {
    let host = match addresses {
        [] => String::new(),
        _ => head_host(name),
    };
    for (interface, address) in addresses {
        let body = (
            *interface,
            INET,
            NO_REVERSE,
            host.as_str(),
            address.to_string(),
        );
        call(conn, group.as_str(), GROUP, "AddAddress", &body).await?;
    }
    let (kind, protocol, txt) = (record.kind(), record.protocol(), record.txt());
    let body = (
        UNSPEC,
        protocol,
        0u32,
        name,
        kind,
        "",
        host.as_str(),
        port,
        txt,
    );
    call(conn, group.as_str(), GROUP, "AddService", &body).await?;
    Ok(())
}

async fn add(
    conn: &Connection,
    record: Record,
    name: &str,
    port: u16,
    addresses: &[(i32, Ipv4Addr)],
    owner: &mut Option<String>,
) -> zbus::Result<Added> {
    let made = call(conn, "/", SERVER, "EntryGroupNew", &()).await?;
    *owner = sender(&made);
    let group: OwnedObjectPath = made.body().deserialize()?;
    let added = add_records(conn, &group, record, name, port, addresses).await;
    let committed = match added {
        Ok(_) => call(conn, group.as_str(), GROUP, "Commit", &()).await,
        Err(e) => Err(e),
    };
    match committed {
        Ok(_) => Ok(Added::Done(group)),
        Err(e) => {
            // The group exists in avahi; give it back.
            free(conn, &group).await;
            if is_collision(&e) {
                Ok(Added::Collision)
            } else {
                Err(e)
            }
        }
    }
}

/// Publishes `port` under `start`, or under avahi's alternatives of it
/// while the name is taken. Logs one line and gives `None` when avahi is
/// not there, refuses, or every name is taken.
pub(super) async fn publish(
    conn: &Connection,
    record: Record,
    base: &str,
    start: &str,
    port: u16,
    addresses: &[(i32, Ipv4Addr)],
    owner: &mut Option<String>,
) -> Option<Live> {
    let mut name = start.to_owned();
    for _ in 0..TRIES {
        match add(conn, record, &name, port, addresses, owner).await {
            Ok(Added::Done(group)) => {
                if name != base {
                    log::info!("mDNS name {base} is taken on the LAN, published as {name}");
                }
                return Some(Live {
                    record,
                    group,
                    name,
                    base: base.to_owned(),
                    port,
                    addresses: addresses.to_vec(),
                });
            }
            Ok(Added::Collision) => match alternative(conn, &name).await {
                Ok(next) => {
                    log::info!("mDNS name {name} is taken on the LAN, trying {next}");
                    name = next;
                }
                Err(e) => {
                    log::info!("no mDNS record, avahi gives no alternative name: {e}");
                    return None;
                }
            },
            Err(e) => {
                log::info!("avahi takes no mDNS record: {e}");
                return None;
            }
        }
    }
    log::info!("no mDNS record, {TRIES} names are taken on the LAN");
    None
}

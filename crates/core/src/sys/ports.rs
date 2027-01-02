//! Whether a port of this host is held: a socket binds to it as pasta
//! binds a published port, or does not. The doctor, the start and the
//! `web.port` patch read it through [`super::Procs::port_held`]
//! (`podman::ports::probe_on`), so a test table answers in place of a
//! real bind.

use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};
use std::os::fd::OwnedFd;
use std::path::Path;

use podstage_proto::Code;
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, socket_with, sockopt};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    /// `tcp` or `udp`, as the error extra `proto` names it.
    pub fn as_str(self) -> &'static str {
        match self {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Port {
    pub proto: Proto,
    pub port: u16,
}

/// True when `port` does not bind as pasta binds it: one IPv6 socket on
/// `[::]` that takes IPv4 too (IPV6_V6ONLY off), so a holder of either
/// family counts. Probed on 0.0.0.0 alone, a port held on IPv6 only
/// passes here and fails `podman run` with pasta's own message instead of
/// `PortBusy`. A host without IPv6 binds 0.0.0.0, as pasta does there. The
/// socket is closed again at once, with no listen: TCP with SO_REUSEADDR,
/// as servers bind, so a closing connection in TIME_WAIT does not hold it.
/// A socket that cannot be created is `Code::Internal`.
pub(super) fn held(port: Port) -> Result<bool> {
    let v6 = SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, port.port, 0, 0);
    match socket(AddressFamily::INET6, port) {
        Ok(fd) => {
            sockopt::set_ipv6_v6only(&fd, false)
                .map_err(|e| Error::new(Code::Internal, format!("cannot set IPV6_V6ONLY: {e}")))?;
            match bind(&fd, &v6) {
                Ok(()) => return Ok(false),
                // IPv6 off in this network namespace: no IPv6 to hold.
                Err(Errno::ADDRNOTAVAIL) => {}
                Err(_) => return Ok(true),
            }
        }
        Err(Errno::AFNOSUPPORT) => {}
        Err(e) => return Err(no_socket(e)),
    }
    let fd = socket(AddressFamily::INET, port).map_err(no_socket)?;
    let v4 = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port.port);
    Ok(bind(&fd, &v4).is_err())
}

/// True when there are sockets on `port` and each is one that ends by
/// itself soon ([`ends`]), by the tables in `net` (`/proc/net`, which list
/// every user's sockets and those in TIME_WAIT).
pub(super) fn outgoing(net: &Path, port: Port) -> bool {
    let proto = port.proto.as_str();
    let mut ending = Vec::new();
    for table in [proto.to_owned(), format!("{proto}6")] {
        // No table of IPv6 on a host without it.
        let text = fs::read_to_string(net.join(table)).unwrap_or_default();
        ending.extend(text.lines().filter_map(|row| ends(row, port)));
    }
    !ending.is_empty() && !ending.contains(&false)
}

/// Whether the socket of a table's `row` (`sl local:port peer:port state …`,
/// in hex) ends soon; None for one on another port than `own`. One that
/// listens, or takes datagrams from anybody, has the peer port 0. A TCP
/// connection that is open may last for hours.
fn ends(row: &str, own: Port) -> Option<bool> {
    const ESTABLISHED: &str = "01";
    let mut columns = row.split_whitespace().skip(1);
    let mut port = || {
        let (_, port) = columns.next()?.rsplit_once(':')?;
        u16::from_str_radix(port, 16).ok()
    };
    if port()? != own.port {
        return None;
    }
    let peer = port()?;
    let open = own.proto == Proto::Tcp && columns.next()? == ESTABLISHED;
    Some(peer != 0 && !open)
}

/// A socket of `family` for `port`'s protocol; TCP with SO_REUSEADDR.
fn socket(family: AddressFamily, port: Port) -> std::result::Result<OwnedFd, Errno> {
    let kind = match port.proto {
        Proto::Tcp => SocketType::STREAM,
        Proto::Udp => SocketType::DGRAM,
    };
    let fd = socket_with(family, kind, SocketFlags::CLOEXEC, None)?;
    if port.proto == Proto::Tcp {
        sockopt::set_socket_reuseaddr(&fd, true)?;
    }
    Ok(fd)
}

fn no_socket(e: Errno) -> Error {
    Error::new(
        Code::Internal,
        format!("cannot create a socket to probe a port: {e}"),
    )
}

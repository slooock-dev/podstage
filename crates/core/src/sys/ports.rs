//! Whether a port of this host is held: a socket binds to it as pasta
//! binds a published port, or does not. The doctor, the start and the
//! `web.port` patch read it through [`super::Procs::port_held`]
//! (`podman::ports::probe_on`), so a test table answers in place of a
//! real bind.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};
use std::os::fd::OwnedFd;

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

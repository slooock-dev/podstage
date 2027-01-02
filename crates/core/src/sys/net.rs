//! Network interface addresses of the current network namespace.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};

/// The IPv4 and IPv6 addresses of this network namespace's interfaces, as
/// `getifaddrs` lists them now, loopback included, each once. The head
/// (host network) reads the host's with it, the streamer the session's:
/// both read at a launch, since DHCP changes them while a process runs.
pub fn interface_addresses() -> io::Result<Vec<IpAddr>> {
    let mut out = Vec::new();
    for entry in interfaces()? {
        if !out.contains(&entry.address) {
            out.push(entry.address);
        }
    }
    Ok(out)
}

/// The IPv4 addresses of this network namespace's interfaces other than
/// loopback, each with its interface's index, as `getifaddrs` lists them
/// now, each pair once. The service announces each address on its own
/// interface only, as avahi does with its host name: an address of one
/// interface (a container bridge) announced on another is one a client
/// there may try first and never reach.
pub fn interface_ipv4() -> io::Result<Vec<(u32, Ipv4Addr)>> {
    let mut out = Vec::new();
    for entry in interfaces()? {
        let IpAddr::V4(address) = entry.address else {
            continue;
        };
        let pair = (entry.index, address);
        if !entry.loopback && entry.index != 0 && !address.is_loopback() && !out.contains(&pair) {
            out.push(pair);
        }
    }
    Ok(out)
}

/// The name of the interface that holds `address`, as `getifaddrs` lists
/// them now. None for loopback, for an address nobody here holds, and for
/// one that several interfaces hold: which of them a connection came in on
/// is unknown then.
pub fn interface_of(address: IpAddr) -> io::Result<Option<String>> {
    holder(&interfaces()?, address).map(name_of).transpose()
}

/// The index of the one interface that holds `address`.
fn holder(all: &[Entry], address: IpAddr) -> Option<u32> {
    let mut holders = all.iter().filter(|e| e.address == address);
    let first = holders.next().filter(|e| !e.loopback && e.index != 0)?;
    holders
        .all(|e| e.index == first.index)
        .then_some(first.index)
}

/// An interface of a local network with its IPv4 addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub name: String,
    pub index: u32,
    /// Each with its netmask.
    pub addresses: Vec<(Ipv4Addr, Ipv4Addr)>,
}

impl Link {
    /// Whether `address` is on this link: in the subnet of one of its
    /// addresses. A netmask of zero takes in every address and counts as
    /// none.
    pub fn holds(&self, address: Ipv4Addr) -> bool {
        self.addresses
            .iter()
            .any(|(own, mask)| !mask.is_unspecified() && *own & *mask == address & *mask)
    }
}

/// The interfaces mDNS is spoken on, as `getifaddrs` lists them now: up,
/// with multicast and an IPv4 address, neither loopback nor point to point.
/// The same ones avahi takes by default: a VPN of the point-to-point kind
/// (WireGuard, a TUN device) is left out, one that is an Ethernet of its own
/// (a TAP device) and a container bridge are local networks.
pub fn local_links() -> io::Result<Vec<Link>> {
    let mut out: Vec<Link> = Vec::new();
    for entry in interfaces()? {
        let (IpAddr::V4(address), Some(mask)) = (entry.address, entry.mask) else {
            continue;
        };
        if entry.index == 0 || !entry.local_network {
            continue;
        }
        match out.iter_mut().find(|link| link.index == entry.index) {
            Some(link) => link.addresses.push((address, mask)),
            None => out.push(Link {
                name: String::new(),
                index: entry.index,
                addresses: vec![(address, mask)],
            }),
        }
    }
    for link in &mut out {
        link.name = name_of(link.index)?;
    }
    Ok(out)
}

/// The name of the interface `index`. `getifaddrs` gives an IPv4 address's
/// label instead (`eth0:1`), and no socket can be bound to that.
fn name_of(index: u32) -> io::Result<String> {
    use rustix::net::{AddressFamily, SocketFlags, SocketType, netdevice, socket_with};
    let any = socket_with(
        AddressFamily::INET,
        SocketType::DGRAM,
        SocketFlags::CLOEXEC,
        None,
    )?;
    Ok(netdevice::index_to_name(&any, index)?)
}

/// Whether a responder can listen at `at` beside what listens there now:
/// an error when another program holds the port for itself alone. The
/// socket is closed at once.
pub fn udp_shared(at: SocketAddrV4) -> io::Result<()> {
    use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, socket_with, sockopt};
    let socket = socket_with(
        AddressFamily::INET,
        SocketType::DGRAM,
        SocketFlags::CLOEXEC,
        None,
    )?;
    sockopt::set_socket_reuseaddr(&socket, true)?;
    Ok(bind(&socket, &at)?)
}

/// One IPv4 or IPv6 entry of `getifaddrs`.
struct Entry {
    address: IpAddr,
    /// The netmask of an IPv4 entry.
    mask: Option<Ipv4Addr>,
    /// `if_nametoindex` of the entry's interface; 0 when it has none.
    index: u32,
    /// The interface has `IFF_LOOPBACK`.
    loopback: bool,
    /// The interface is up and has multicast, and is neither loopback nor
    /// point to point.
    local_network: bool,
}

/// What of the interface flags `flags` [`Entry::local_network`] asks for.
fn local_network(flags: libc::c_uint) -> bool {
    let has = |flag: libc::c_int| flags & flag as libc::c_uint != 0;
    has(libc::IFF_UP)
        && has(libc::IFF_MULTICAST)
        && !has(libc::IFF_LOOPBACK)
        && !has(libc::IFF_POINTOPOINT)
}

/// Every IPv4 and IPv6 entry `getifaddrs` lists now, in its order. The one
/// walk over the C list: the readers above filter its result.
fn interfaces() -> io::Result<Vec<Entry>> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `list` is a live local the call fills with the head of a
    // list it allocates; on success it is freed below and nowhere else.
    if unsafe { libc::getifaddrs(&raw mut list) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut out = Vec::new();
    let mut at = list;
    while !at.is_null() {
        // SAFETY: `at` is an entry of the list `getifaddrs` returned, not
        // yet freed; `ifa_addr` and `ifa_netmask` are null or point at a
        // sockaddr of the family of `ifa_addr`, sockaddr_in for AF_INET and
        // sockaddr_in6 for AF_INET6; `ifa_name` is null or the interface's
        // NUL-terminated name, which is only read.
        let found = unsafe {
            let entry = &*at;
            at = entry.ifa_next;
            let mut mask = None;
            let address = match entry.ifa_addr.as_ref().map(|a| i32::from(a.sa_family)) {
                Some(libc::AF_INET) => {
                    let v4 = &*entry.ifa_addr.cast::<libc::sockaddr_in>();
                    // Network order in memory: its bytes as they lie.
                    let bytes = |a: &libc::sockaddr_in| a.sin_addr.s_addr.to_ne_bytes();
                    mask = entry
                        .ifa_netmask
                        .cast::<libc::sockaddr_in>()
                        .as_ref()
                        .map(|m| Ipv4Addr::from(bytes(m)));
                    Some(IpAddr::from(bytes(v4)))
                }
                Some(libc::AF_INET6) => {
                    let v6 = &*entry.ifa_addr.cast::<libc::sockaddr_in6>();
                    Some(IpAddr::from(v6.sin6_addr.s6_addr))
                }
                _ => None,
            };
            address.map(|address| Entry {
                address,
                mask,
                index: if entry.ifa_name.is_null() {
                    0
                } else {
                    libc::if_nametoindex(entry.ifa_name)
                },
                loopback: entry.ifa_flags & libc::IFF_LOOPBACK as libc::c_uint != 0,
                local_network: local_network(entry.ifa_flags),
            })
        };
        out.extend(found);
    }
    // SAFETY: `list` came from the successful `getifaddrs` above and is
    // freed once; no reference into it outlives this point.
    unsafe { libc::freeifaddrs(list) };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use podstage_testkit::covers;

    use super::*;

    #[test]
    fn test_an_address_is_of_the_one_interface_that_holds_it() {
        covers!("F-SVC-08");
        let entry = |index, address: &str| Entry {
            address: address.parse().unwrap(),
            mask: None,
            index,
            loopback: index == 1,
            local_network: index != 1,
        };
        let all = || {
            vec![
                entry(1, "127.0.0.1"),
                entry(2, "192.0.2.7"),
                entry(2, "fe80::1"),
                entry(3, "198.51.100.7"),
                entry(3, "fe80::1"),
                // Listed twice, still one interface.
                entry(2, "192.0.2.7"),
            ]
        };
        let of = |address: &str| holder(&all(), address.parse().unwrap());
        assert_eq!(of("192.0.2.7"), Some(2));
        assert_eq!(of("198.51.100.7"), Some(3));
        for none in ["127.0.0.1", "fe80::1", "203.0.113.1"] {
            assert_eq!(of(none), None, "{none}");
        }
        // The real list, whatever this machine has.
        assert_eq!(interface_of(IpAddr::from([127, 0, 0, 1])).unwrap(), None);
    }

    #[test]
    fn test_only_a_local_network_is_spoken_on() {
        covers!("F-SVC-04");
        let flags = |set: &[libc::c_int]| {
            local_network(set.iter().fold(0, |all, flag| all | *flag as libc::c_uint))
        };
        assert!(flags(&[libc::IFF_UP, libc::IFF_MULTICAST]));
        assert!(!flags(&[libc::IFF_MULTICAST]), "down");
        assert!(!flags(&[libc::IFF_UP]), "no multicast");
        assert!(!flags(&[
            libc::IFF_UP,
            libc::IFF_MULTICAST,
            libc::IFF_LOOPBACK
        ]));
        assert!(!flags(&[
            libc::IFF_UP,
            libc::IFF_MULTICAST,
            libc::IFF_POINTOPOINT
        ]));
        for link in local_links().unwrap() {
            assert!(link.index != 0 && !link.name.is_empty() && !link.addresses.is_empty());
            assert!(link.addresses.iter().all(|(a, _)| !a.is_loopback()));
        }
    }

    #[test]
    fn test_an_interface_is_named_by_its_index() {
        covers!("F-SVC-04");
        // SAFETY: a NUL-terminated name that outlives the call.
        let lo = unsafe { libc::if_nametoindex(c"lo".as_ptr()) };
        assert_eq!(name_of(lo).unwrap(), "lo");
        assert!(name_of(u32::MAX >> 1).is_err());
    }

    #[test]
    fn test_a_link_holds_its_subnets_only() {
        covers!("F-SVC-04");
        let link = |mask: [u8; 4]| Link {
            name: "lan0".to_owned(),
            index: 2,
            addresses: vec![([192, 168, 1, 50].into(), mask.into())],
        };
        let lan = link([255, 255, 255, 0]);
        assert!(lan.holds([192, 168, 1, 7].into()));
        assert!(!lan.holds([192, 168, 2, 7].into()));
        assert!(!lan.holds([203, 0, 113, 7].into()));
        assert!(!link([0, 0, 0, 0]).holds([203, 0, 113, 7].into()));
    }

    #[test]
    fn test_a_port_held_alone_is_not_shared() {
        covers!("F-DOC-08");
        let alone = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let std::net::SocketAddr::V4(at) = alone.local_addr().unwrap() else {
            panic!("not IPv4");
        };
        assert_eq!(udp_shared(at).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        drop(alone);
        udp_shared(at).unwrap();
    }
}

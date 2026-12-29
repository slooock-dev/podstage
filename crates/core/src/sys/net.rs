//! Network interface addresses of the current network namespace.

use std::io;
use std::net::{IpAddr, Ipv4Addr};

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

/// One IPv4 or IPv6 entry of `getifaddrs`.
struct Entry {
    address: IpAddr,
    /// `if_nametoindex` of the entry's interface; 0 when it has none.
    index: u32,
    /// The interface has `IFF_LOOPBACK`.
    loopback: bool,
}

/// Every IPv4 and IPv6 entry `getifaddrs` lists now, in its order. The one
/// walk over the C list: both readers above filter its result.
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
        // yet freed; `ifa_addr` is null or points at a sockaddr of the
        // family it names, sockaddr_in for AF_INET and sockaddr_in6 for
        // AF_INET6; `ifa_name` is null or the interface's NUL-terminated
        // name, which `if_nametoindex` only reads.
        let found = unsafe {
            let entry = &*at;
            at = entry.ifa_next;
            let address = match entry.ifa_addr.as_ref().map(|a| i32::from(a.sa_family)) {
                Some(libc::AF_INET) => {
                    let v4 = &*entry.ifa_addr.cast::<libc::sockaddr_in>();
                    // Network order in memory: its bytes as they lie.
                    Some(IpAddr::from(v4.sin_addr.s_addr.to_ne_bytes()))
                }
                Some(libc::AF_INET6) => {
                    let v6 = &*entry.ifa_addr.cast::<libc::sockaddr_in6>();
                    Some(IpAddr::from(v6.sin6_addr.s6_addr))
                }
                _ => None,
            };
            address.map(|address| Entry {
                address,
                index: if entry.ifa_name.is_null() {
                    0
                } else {
                    libc::if_nametoindex(entry.ifa_name)
                },
                loopback: entry.ifa_flags & libc::IFF_LOOPBACK as libc::c_uint != 0,
            })
        };
        out.extend(found);
    }
    // SAFETY: `list` came from the successful `getifaddrs` above and is
    // freed once; no reference into it outlives this point.
    unsafe { libc::freeifaddrs(list) };
    Ok(out)
}

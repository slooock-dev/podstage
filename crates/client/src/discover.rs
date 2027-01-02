//! Hosts announcing `_podstage._tcp` on the LAN, through `avahi-browse`, or
//! through the crate's own browse ([`crate::mdns`]) where the tool is
//! missing, fails or hangs (no daemon: SteamOS ships avahi disabled).

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use podstage_core::run::{Cmd, Outcome, Runner};

use crate::mdns;

const SERVICE: &str = "_podstage._tcp";
const WAIT: Duration = Duration::from_secs(4);
/// Hosts a page lists.
pub const HOSTS_MAX: usize = 8;
/// Announcements kept from one search: more than a page lists, as anybody on
/// the network can announce what does not answer.
pub(crate) const SEEN_MAX: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub address: Ipv4Addr,
    pub port: u16,
}

/// Up to 64 announcements, none of them asked. `mdns` is where the own browse
/// asks, [`mdns::GROUP`] on a network; without it there is no own browse. One
/// that asks on loopback, as in a test, takes the hosts there.
pub fn find(runner: &dyn Runner, mdns: Option<SocketAddrV4>) -> Vec<Found> {
    let cmd = Cmd::new("avahi-browse")
        .args(["-rtp", SERVICE])
        .timeout(WAIT);
    match runner.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => {
            let here = mdns.is_some_and(|to| to.ip().is_loopback());
            read(&out, |a| elsewhere(a) || here && a.is_loopback())
        }
        Outcome::Ran { .. } | Outcome::NotFound | Outcome::NoAnswer => {
            mdns.map_or_else(Vec::new, |to| mdns::browse(to, SERVICE))
        }
    }
}

/// Whether another host can have `address`. A sign-in at loopback would send
/// its code to this device.
pub(crate) fn elsewhere(address: Ipv4Addr) -> bool {
    !(address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        || address.is_broadcast())
}

/// Resolved lines (`=`) on IPv4, one entry per address and port.
pub fn parse(text: &str) -> Vec<Found> {
    read(text, elsewhere)
}

fn read(text: &str, takes: impl Fn(Ipv4Addr) -> bool) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 9 || parts[0] != "=" || parts[2] != "IPv4" {
            continue;
        }
        let (Ok(address), Ok(port)) = (parts[7].parse::<Ipv4Addr>(), parts[8].parse::<u16>())
        else {
            continue;
        };
        if port == 0
            || !takes(address)
            || found.iter().any(|f| f.address == address && f.port == port)
        {
            continue;
        }
        if found.len() == SEEN_MAX {
            break;
        }
        found.push(Found {
            name: unescape(parts[3]),
            address,
            port,
        });
    }
    found
}

/// An avahi label with `\DDD` (decimal byte) and `\c` escapes resolved; a
/// non-ASCII name arrives as escaped UTF-8 bytes. Control characters are
/// dropped: the name is drawn.
fn unescape(label: &str) -> String {
    let bytes = label.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 == bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let code = label
            .get(i + 1..i + 4)
            .filter(|d| d.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|d| d.parse::<u8>().ok());
        match code {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(bytes[i + 1]);
                i += 2;
            }
        }
    }
    shown(&out)
}

/// A name from the network as it is drawn: control characters dropped.
pub(crate) fn shown(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

//! A DNS-SD browse without a daemon, for a device whose avahi is off
//! (SteamOS ships it disabled): a PTR query to the mDNS group over IPv4,
//! the SRV and A records of the answers, and a query for each of them that
//! an answer left out. The query leaves from an own port, so responders
//! answer to it directly (RFC 6762 6.7) and no multicast group is joined.
//! Everything received is untrusted.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use crate::discover::{Found, SEEN_MAX, elsewhere, shown};

/// Where mDNS queries go.
pub const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);

/// How long answers are collected.
const BROWSE: Duration = Duration::from_secs(3);
/// When the queries go out a second time: a datagram may be lost.
const RESEND: Duration = Duration::from_secs(1);

pub const TYPE_A: u16 = 1;
pub const TYPE_PTR: u16 = 12;
pub const TYPE_SRV: u16 = 33;
pub const CLASS_IN: u16 = 1;

/// Longest name of RFC 1035.
const NAME_MAX: usize = 255;
/// Compression pointers followed in one name: as many as the longest name
/// has labels. Without it one packet of pointers to pointers costs a
/// thousand steps a name.
const POINTERS_MAX: usize = 127;
/// Records kept of each kind: any device on the LAN can send more.
const RECORDS_MAX: usize = 64;

/// The labels of a DNS name; compared with [`same`].
pub type Name = Vec<Vec<u8>>;

/// The same name: DNS does not regard ASCII case.
pub fn same(a: &Name, b: &Name) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// The hosts of `service` (as `_name._tcp`) that answer at `to` within a
/// few seconds. Empty without a network.
pub fn browse(to: SocketAddrV4, service: &str) -> Vec<Found> {
    let mut records = Records::new(service);
    if let Err(e) = collect(to, &mut records) {
        log::info!("the mDNS search failed: {e}");
    }
    records.found()
}

fn collect(to: SocketAddrV4, records: &mut Records) -> std::io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_multicast_ttl_v4(255)?;
    let start = Instant::now();
    let ptr = (records.service.clone(), TYPE_PTR);
    socket.send_to(&query(&ptr), to)?;
    let mut asked: Vec<(Name, u16)> = Vec::new();
    let mut resent = false;
    let mut buffer = [0; 9000];
    loop {
        let elapsed = start.elapsed();
        if elapsed >= BROWSE {
            return Ok(());
        }
        if !resent && elapsed >= RESEND {
            resent = true;
            asked.clear();
            socket.send_to(&query(&ptr), to)?;
        }
        for question in records.missing() {
            if !asked.contains(&question) {
                socket.send_to(&query(&question), to)?;
                asked.push(question);
            }
        }
        let next = if resent { BROWSE } else { RESEND };
        let wait = next.saturating_sub(start.elapsed());
        socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        match socket.recv_from(&mut buffer) {
            // A responder answers from the mDNS port.
            Ok((length, from)) if from.port() == to.port() => records.absorb(&buffer[..length]),
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
}

/// A query with the one question.
fn query((name, kind): &(Name, u16)) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name {
        // Labels come from [`read_name`] or the service type: at most 63 bytes.
        out.push(label.len() as u8);
        out.extend_from_slice(label);
    }
    out.push(0);
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    out
}

/// What the answers said so far.
pub struct Records {
    service: Name,
    /// Instances the PTR records of the service named.
    instances: Vec<Name>,
    /// Instance, target host, port.
    srv: Vec<(Name, Name, u16)>,
    addresses: Vec<(Name, Ipv4Addr)>,
}

impl Records {
    /// For `service` in the `local` domain.
    pub fn new(service: &str) -> Records {
        Records {
            service: service
                .split('.')
                .chain(["local"])
                .map(|label| label.as_bytes().to_vec())
                .collect(),
            instances: Vec::new(),
            srv: Vec::new(),
            addresses: Vec::new(),
        }
    }

    /// Takes the records of a response. A cut or malformed packet counts
    /// up to the record that does not read.
    pub fn absorb(&mut self, packet: &[u8]) {
        let _ = self.read(packet);
    }

    fn read(&mut self, packet: &[u8]) -> Option<()> {
        // Responses only: the QR bit.
        if packet.get(2)? & 0x80 == 0 {
            return None;
        }
        let questions = read_u16(packet, 4)?;
        let records = [6, 8, 10]
            .iter()
            .map(|&at| read_u16(packet, at).map(u32::from))
            .sum::<Option<u32>>()?;
        let mut at = 12;
        for _ in 0..questions {
            at = read_name(packet, at)?.1 + 4;
        }
        for _ in 0..records {
            let (owner, fixed) = read_name(packet, at)?;
            let kind = read_u16(packet, fixed)?;
            let class = read_u16(packet, fixed + 2)? & 0x7fff;
            let ttl = packet.get(fixed + 4..fixed + 8)?;
            let data = fixed + 10;
            let length = usize::from(read_u16(packet, fixed + 8)?);
            let bytes = packet.get(data..data + length)?;
            at = data + length;
            // TTL 0 withdraws a record.
            if class != CLASS_IN || ttl == [0; 4] {
                continue;
            }
            match kind {
                TYPE_PTR if same(&owner, &self.service) => {
                    let (instance, end) = read_name(packet, data)?;
                    if end <= at
                        && self.instances.len() < RECORDS_MAX
                        && instance.len() == self.service.len() + 1
                        && !self.instances.iter().any(|i| same(i, &instance))
                    {
                        self.instances.push(instance);
                    }
                }
                // Priority, weight, port and at least the root name.
                TYPE_SRV if owner.len() == self.service.len() + 1 && bytes.len() >= 7 => {
                    let port = read_u16(packet, data + 4)?;
                    let (target, end) = read_name(packet, data + 6)?;
                    if end <= at
                        && self.srv.len() < RECORDS_MAX
                        && !self.srv.iter().any(|(i, ..)| same(i, &owner))
                    {
                        self.srv.push((owner, target, port));
                    }
                }
                TYPE_A => {
                    let Ok(octets) = <[u8; 4]>::try_from(bytes) else {
                        continue;
                    };
                    let address = Ipv4Addr::from(octets);
                    if self.addresses.len() < RECORDS_MAX
                        && elsewhere(address)
                        && !self
                            .addresses
                            .iter()
                            .any(|(n, a)| *a == address && same(n, &owner))
                    {
                        self.addresses.push((owner, address));
                    }
                }
                _ => {}
            }
        }
        Some(())
    }

    fn srv_of(&self, instance: &Name) -> Option<&(Name, Name, u16)> {
        self.srv.iter().find(|(i, ..)| same(i, instance))
    }

    /// The questions whose answers no packet brought yet.
    fn missing(&self) -> Vec<(Name, u16)> {
        let mut out = Vec::new();
        for instance in &self.instances {
            match self.srv_of(instance) {
                None => out.push((instance.clone(), TYPE_SRV)),
                Some((_, target, _)) => {
                    if !self.addresses.iter().any(|(n, _)| same(n, target)) {
                        out.push((target.clone(), TYPE_A));
                    }
                }
            }
        }
        out
    }

    /// The hosts with an address and a port, one per address and port.
    pub fn found(&self) -> Vec<Found> {
        let mut found: Vec<Found> = Vec::new();
        for instance in &self.instances {
            let (Some((_, target, port)), Some(label)) = (self.srv_of(instance), instance.first())
            else {
                continue;
            };
            for (name, address) in &self.addresses {
                if found.len() < SEEN_MAX
                    && *port != 0
                    && same(name, target)
                    && !found
                        .iter()
                        .any(|f| f.address == *address && f.port == *port)
                {
                    found.push(Found {
                        name: shown(label),
                        address: *address,
                        port: *port,
                    });
                }
            }
        }
        found
    }
}

/// The number at `at`, in network order.
pub fn read_u16(packet: &[u8], at: usize) -> Option<u16> {
    let bytes = packet.get(at..at + 2)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

/// The name at `at` and the offset after it. A compression pointer must
/// point before the part being read, so no pointer chain loops, and a name
/// follows at most [`POINTERS_MAX`] of them.
pub fn read_name(packet: &[u8], mut at: usize) -> Option<(Name, usize)> {
    let mut name = Name::new();
    let mut part = at;
    let mut after = None;
    let mut size = 1;
    let mut pointers = 0;
    loop {
        let length = usize::from(*packet.get(at)?);
        match length & 0xc0 {
            0 if length == 0 => return Some((name, after.unwrap_or(at + 1))),
            0 => {
                size += length + 1;
                if size > NAME_MAX {
                    return None;
                }
                name.push(packet.get(at + 1..at + 1 + length)?.to_vec());
                at += 1 + length;
            }
            0xc0 => {
                let target = (length & 0x3f) << 8 | usize::from(*packet.get(at + 1)?);
                pointers += 1;
                if target >= part || pointers > POINTERS_MAX {
                    return None;
                }
                after = after.or(Some(at + 2));
                at = target;
                part = target;
            }
            _ => return None,
        }
    }
}

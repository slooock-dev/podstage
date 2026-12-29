//! A control-port probe for the live checks of a running session: an ENet
//! peer that holds no session key.
//!
//! It connects with a given connect data, may send an input message without
//! sealing it or under no key at all, and reports whether the server ended
//! the connection or sent anything. A control stream that guards its client
//! either disconnects the peer (another address) or keeps it unproven: it
//! stays connected, gets nothing and its input does not arrive. That the
//! input does not arrive is seen in the session, not here.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::time::{Instant, timeout_at};
use tokio_enet::{Event, Host, HostConfig, Packet, PacketMode, PeerId};

pub const USAGE: &str = "usage: enet-probe --target ADDR:PORT [--connect-data N] \
[--send nothing|unsealed|garbled] [--bind IP] [--connect-ms N] [--listen-ms N] \
[--expect refused|silent]";

/// The channels a Moonlight client asks for.
pub const CHANNELS: usize = 0x30;

/// The virtual key the input message presses: Right, which moves the
/// launcher's selection if the server takes it.
pub const KEY_RIGHT: u8 = 0x27;

/// Control message types, and the input event types inside `INPUT_DATA`.
const INPUT_DATA: u16 = 0x0206;
const ENCRYPTED: u16 = 0x0001;
const KEY_DOWN: u32 = 3;
const KEY_UP: u32 = 4;

/// What the probe sends once connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    Nothing,
    /// A key press and release in the clear.
    Unsealed,
    /// Messages framed as sealed ones, under no key.
    Garbled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// The server ends the connection.
    Refused,
    /// The connection stays and the server sends nothing on it.
    Silent,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub target: SocketAddr,
    /// The source address; any when None.
    pub bind: Option<IpAddr>,
    pub connect_data: u32,
    pub send: Payload,
    /// How long the connect may take.
    pub connect: Duration,
    /// How long the probe listens after it sent.
    pub listen: Duration,
    pub expect: Option<Expect>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Report {
    pub connected: bool,
    pub disconnected: bool,
    pub sent: usize,
    pub received: usize,
}

impl Report {
    /// A probe that never connected meets no expectation: a closed port
    /// would otherwise read as a guard.
    pub fn meets(&self, expect: Expect) -> bool {
        self.connected
            && match expect {
                Expect::Refused => self.disconnected,
                Expect::Silent => !self.disconnected && self.received == 0,
            }
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let yes = |b| if b { "yes" } else { "no" };
        write!(
            f,
            "connected={} disconnected={} sent={} received={}",
            yes(self.connected),
            yes(self.disconnected),
            self.sent,
            self.received
        )
    }
}

pub fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut target = None;
    let mut opts = Options {
        target: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        bind: None,
        connect_data: 0,
        send: Payload::Nothing,
        connect: Duration::from_secs(5),
        listen: Duration::from_secs(3),
        expect: None,
    };
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let bad = || format!("{flag}: cannot read {value:?}");
        match flag.as_str() {
            "--target" => target = Some(value.parse().map_err(|_| bad())?),
            "--bind" => opts.bind = Some(value.parse().map_err(|_| bad())?),
            "--connect-data" => opts.connect_data = value.parse().map_err(|_| bad())?,
            "--connect-ms" => {
                opts.connect = Duration::from_millis(value.parse().map_err(|_| bad())?);
            }
            "--listen-ms" => {
                opts.listen = Duration::from_millis(value.parse().map_err(|_| bad())?);
            }
            "--send" => {
                opts.send = match value.as_str() {
                    "nothing" => Payload::Nothing,
                    "unsealed" => Payload::Unsealed,
                    "garbled" => Payload::Garbled,
                    _ => return Err(bad()),
                };
            }
            "--expect" => {
                opts.expect = Some(match value.as_str() {
                    "refused" => Expect::Refused,
                    "silent" => Expect::Silent,
                    _ => return Err(bad()),
                });
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    opts.target = target.ok_or("--target is missing")?;
    Ok(opts)
}

/// A control message: little-endian type and body length, then the body.
fn message(kind: u16, body: &[u8]) -> Vec<u8> {
    let length = u16::try_from(body.len()).unwrap_or(u16::MAX);
    let mut out = kind.to_le_bytes().to_vec();
    out.extend(length.to_le_bytes());
    out.extend(body);
    out
}

/// A key press or release as an input message in the clear: the event's
/// big-endian length, then type, flags, key, modifiers and padding.
pub fn unsealed_key(down: bool, key: u8) -> Vec<u8> {
    let mut event = if down { KEY_DOWN } else { KEY_UP }.to_le_bytes().to_vec();
    event.push(0);
    event.extend(u16::from(key).to_le_bytes());
    event.extend([0, 0, 0]);
    let length = u32::try_from(event.len()).unwrap_or(u32::MAX);
    let mut body = length.to_be_bytes().to_vec();
    body.extend(event);
    message(INPUT_DATA, &body)
}

/// A message framed as sealed: sequence number, a tag and a payload that no
/// key produced.
pub fn garbled(sequence: u32) -> Vec<u8> {
    let mut body = sequence.to_le_bytes().to_vec();
    body.extend([0xa5; 16]);
    body.extend([0x5a; 16]);
    message(ENCRYPTED, &body)
}

fn messages(send: Payload) -> Vec<Vec<u8>> {
    match send {
        Payload::Nothing => Vec::new(),
        Payload::Unsealed => vec![
            unsealed_key(true, KEY_RIGHT),
            unsealed_key(false, KEY_RIGHT),
        ],
        Payload::Garbled => vec![garbled(0), garbled(1)],
    }
}

/// The next event before `deadline`; None once it passed.
async fn next(host: &mut Host, deadline: Instant) -> Result<Option<Event>, String> {
    match timeout_at(deadline, host.recv()).await {
        Ok(event) => event.map(Some).map_err(|e| e.to_string()),
        Err(_) => Ok(None),
    }
}

fn send(host: &mut Host, peer: PeerId, data: Vec<u8>) -> Result<(), String> {
    let peer = host.peer_mut(peer).ok_or("the peer is gone")?;
    peer.send(0, Packet::new(data, PacketMode::ReliableSequenced))
        .map_err(|e| e.to_string())
}

pub async fn run(opts: &Options) -> Result<Report, String> {
    let any: IpAddr = match opts.target {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => std::net::Ipv6Addr::UNSPECIFIED.into(),
    };
    let config = HostConfig {
        peer_count: 1,
        channel_limit: CHANNELS,
        ..Default::default()
    };
    let mut host = Host::bind(SocketAddr::new(opts.bind.unwrap_or(any), 0), config)
        .map_err(|e| e.to_string())?;
    let peer = host
        .connect(opts.target, CHANNELS, opts.connect_data)
        .map_err(|e| e.to_string())?;
    let mut report = Report::default();

    let deadline = Instant::now() + opts.connect;
    while !report.connected {
        match next(&mut host, deadline).await? {
            Some(Event::Connect { .. }) => report.connected = true,
            Some(Event::Disconnect { .. }) | None => return Ok(report),
            Some(_) => {}
        }
    }
    for data in messages(opts.send) {
        send(&mut host, peer, data)?;
        report.sent += 1;
    }
    let deadline = Instant::now() + opts.listen;
    while let Some(event) = next(&mut host, deadline).await? {
        match event {
            Event::Receive { .. } => report.received += 1,
            Event::Disconnect { .. } => {
                report.disconnected = true;
                break;
            }
            _ => {}
        }
    }
    if !report.disconnected {
        // Free the server's slot.
        host.disconnect_now(peer, 0);
        host.flush().await;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};

    use tokio_enet::{Event, Host, HostConfig, Packet, PacketMode};

    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn test_arguments_name_target_data_message_and_expectation() {
        crate::covers!("F-HST-09");
        let opts = parse_args(&args(&[
            "--target",
            "192.168.1.50:47999",
            "--connect-data",
            "7",
            "--send",
            "garbled",
            "--listen-ms",
            "250",
            "--bind",
            "192.0.2.60",
            "--expect",
            "silent",
        ]))
        .unwrap();
        assert_eq!(opts.target, "192.168.1.50:47999".parse().unwrap());
        assert_eq!(opts.connect_data, 7);
        assert_eq!(opts.send, Payload::Garbled);
        assert_eq!(opts.listen, Duration::from_millis(250));
        assert_eq!(opts.bind, Some("192.0.2.60".parse().unwrap()));
        assert_eq!(opts.expect, Some(Expect::Silent));

        for bad in [
            &["--connect-data", "7"][..],
            &["--target", "nowhere"],
            &["--target", "127.0.0.1:1", "--send", "sealed"],
            &["--target", "127.0.0.1:1", "--expect", "owner"],
            &["--target", "127.0.0.1:1", "--frobnicate", "1"],
            &["--target"],
        ] {
            assert!(parse_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    /// The framing the control stream reads: little-endian type and length,
    /// and for an input message a big-endian length before the event.
    #[test]
    fn test_messages_carry_the_control_stream_s_framing() {
        crate::covers!("F-HST-09");
        let key = unsealed_key(true, 0x27);
        assert_eq!(&key[..2], &0x0206u16.to_le_bytes());
        assert_eq!(u16::from_le_bytes([key[2], key[3]]) as usize, key.len() - 4);
        let event = &key[8..];
        assert_eq!(
            u32::from_be_bytes(key[4..8].try_into().unwrap()) as usize,
            event.len()
        );
        assert_eq!(&event[..4], &3u32.to_le_bytes(), "key down");
        assert_eq!(u16::from_le_bytes([event[5], event[6]]), 0x27);
        assert_eq!(&unsealed_key(false, 0x27)[8..12], &4u32.to_le_bytes());

        let sealed = garbled(5);
        assert_eq!(&sealed[..2], &0x0001u16.to_le_bytes());
        let length = u16::from_le_bytes([sealed[2], sealed[3]]) as usize;
        assert_eq!(length, sealed.len() - 4);
        // Sequence, tag and at least a message header: the shortest sealed
        // message the control stream still tries to open.
        assert!(length >= 4 + 16 + 4);
        assert_eq!(&sealed[4..8], &5u32.to_le_bytes());
    }

    /// An ENet server on loopback that records what it receives. `refuse`
    /// ends a connection at once, `talk` answers a connect with a packet.
    struct Server {
        address: SocketAddr,
        received: Arc<Mutex<Vec<Vec<u8>>>>,
        data: Arc<Mutex<Vec<u32>>>,
    }

    fn server(refuse: bool, talk: bool) -> Server {
        let config = HostConfig {
            peer_count: 4,
            channel_limit: CHANNELS,
            ..Default::default()
        };
        let mut host = Host::bind("127.0.0.1:0".parse().unwrap(), config).unwrap();
        let address = host.local_addr().unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let data = Arc::new(Mutex::new(Vec::new()));
        let (seen, connects) = (received.clone(), data.clone());
        tokio::spawn(async move {
            while let Ok(event) = host.recv().await {
                match event {
                    Event::Connect { peer_id, data } => {
                        connects.lock().unwrap().push(data);
                        if refuse {
                            host.disconnect_now(peer_id, 0);
                        } else if talk {
                            let packet =
                                Packet::new(vec![1, 2, 3, 4], PacketMode::ReliableSequenced);
                            host.peer_mut(peer_id).unwrap().send(0, packet).unwrap();
                        }
                    }
                    Event::Receive { packet, .. } => {
                        seen.lock().unwrap().push(packet.into_data());
                    }
                    _ => {}
                }
            }
        });
        Server {
            address,
            received,
            data,
        }
    }

    fn options(address: SocketAddr, send: Payload) -> Options {
        let mut opts = parse_args(&args(&["--target", &address.to_string()])).unwrap();
        opts.send = send;
        opts.connect_data = 42;
        opts.connect = Duration::from_secs(5);
        opts.listen = Duration::from_millis(500);
        opts
    }

    #[tokio::test]
    async fn test_a_refused_connect_is_reported_as_disconnected() {
        crate::covers!("F-HST-09");
        let server = server(true, false);
        let report = run(&options(server.address, Payload::Unsealed))
            .await
            .unwrap();
        assert!(report.connected && report.disconnected, "{report}");
        assert!(report.meets(Expect::Refused));
        assert!(!report.meets(Expect::Silent));
    }

    #[tokio::test]
    async fn test_a_held_connection_gets_the_messages_and_stays_silent() {
        crate::covers!("F-HST-09");
        let server = server(false, false);
        let report = run(&options(server.address, Payload::Unsealed))
            .await
            .unwrap();
        assert!(report.connected && !report.disconnected, "{report}");
        assert_eq!((report.sent, report.received), (2, 0), "{report}");
        assert!(report.meets(Expect::Silent));
        assert!(!report.meets(Expect::Refused));
        assert_eq!(*server.data.lock().unwrap(), [42]);
        assert_eq!(
            *server.received.lock().unwrap(),
            [
                unsealed_key(true, KEY_RIGHT),
                unsealed_key(false, KEY_RIGHT)
            ]
        );
    }

    #[tokio::test]
    async fn test_a_server_that_talks_to_the_probe_fails_silent() {
        crate::covers!("F-HST-09");
        let server = server(false, true);
        let report = run(&options(server.address, Payload::Nothing))
            .await
            .unwrap();
        assert_eq!((report.sent, report.received), (0, 1), "{report}");
        assert!(!report.meets(Expect::Silent));
    }

    #[tokio::test]
    async fn test_no_server_is_no_connection_and_meets_no_expectation() {
        crate::covers!("F-HST-09");
        // A bound socket that never answers.
        let dead = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut opts = options(dead.local_addr().unwrap(), Payload::Unsealed);
        opts.connect = Duration::from_millis(300);
        let report = run(&opts).await.unwrap();
        assert!(!report.connected, "{report}");
        assert_eq!(report.sent, 0);
        assert!(!report.meets(Expect::Refused));
        assert!(!report.meets(Expect::Silent));
    }
}

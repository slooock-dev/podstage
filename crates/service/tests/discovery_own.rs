//! The records without avahi: the service answers mDNS queries itself, and
//! stops before avahi is asked again. The bus is a private `dbus-daemon`,
//! so who holds avahi's name is the daemon's word; the group is the mDNS one
//! on the loopback interface, on a port of its own. Nothing reaches a
//! network.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::process::Child;
use std::time::Duration;

use podstage_client::discover::{self, Found};
use podstage_core::sys::Link;
use podstage_service::discovery::{Links, Responder};
use podstage_service::server::{Bus, DiscoveryOpts};
use podstage_service::{Running, ServeOpts};
use podstage_testkit::fake_run::FakeRun;
use podstage_testkit::net::free_port;
use podstage_testkit::{World, covers};
use socket2::{Domain, InterfaceIndexOrAddress, Socket, Type};

use crate::common::avahi::{Script, adds, lines, on_bus, stop, until};
use crate::common::{LAN_ON, Request, bus, local, opts, start_with};

const LAN: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 50);

/// The loopback interface as a link with a LAN address beside its own.
fn lo() -> Vec<Link> {
    vec![Link {
        name: "lo".to_owned(),
        index: 1,
        addresses: vec![
            (Ipv4Addr::LOCALHOST, [255, 0, 0, 0].into()),
            (LAN, [255, 255, 255, 0].into()),
        ],
    }]
}

/// The mDNS group on a free port.
fn group() -> SocketAddrV4 {
    SocketAddrV4::new([224, 0, 0, 251].into(), free_port())
}

/// Another host of the group: hears what it hears, speaks from its port.
fn host(group: SocketAddrV4) -> UdpSocket {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None).unwrap();
    socket.set_reuse_address(true).unwrap();
    socket.bind(&SocketAddr::V4(group).into()).unwrap();
    socket
        .join_multicast_v4_n(group.ip(), &InterfaceIndexOrAddress::Index(1))
        .unwrap();
    socket.set_multicast_if_v4(&Ipv4Addr::LOCALHOST).unwrap();
    socket.set_nonblocking(true).unwrap();
    socket.into()
}

/// What arrived so far.
fn heard(socket: &UdpSocket) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer = [0; 1500];
    while let Ok((length, _)) = socket.recv_from(&mut buffer) {
        out.push(buffer[..length].to_vec());
    }
    out
}

fn has(packet: &[u8], text: &[u8]) -> bool {
    packet.windows(text.len()).any(|w| w == text)
}

/// A response that carries the record of `name` with a lifetime, or its
/// goodbye.
fn told(packet: &[u8], name: &[u8]) -> Option<bool> {
    let response = packet[2] & 0x80 != 0;
    // Owner, type PTR, class IN, lifetime of the first record.
    let owner = b"\x09_podstage\x04_tcp\x05local\x00\x00\x0c\x00\x01";
    let at = 12 + owner.len();
    (response && packet[12..].starts_with(owner) && has(packet, name))
        .then(|| packet[at..at + 4] != [0; 4])
}

/// Nobody has `group`'s port: it can be held alone.
fn unheld(group: SocketAddrV4) -> bool {
    match UdpSocket::bind(group) {
        Ok(_) => true,
        Err(e) if e.kind() == ErrorKind::AddrInUse => false,
        Err(e) => panic!("{e}"),
    }
}

/// The service on the bus at `address` with the own responder on `group`.
fn start(world: &World, address: &str, group: SocketAddrV4) -> Running {
    let opts = ServeOpts {
        discovery: Some(DiscoveryOpts {
            bus: Bus::Address(address.to_owned()),
            node: Some(OsString::from("podstage")),
        }),
        responder: Some(Responder {
            group,
            links: Links::Fixed(lo()),
        }),
        ..opts()
    };
    start_with(world, opts)
}

/// A bus without avahi.
struct NoAvahi {
    _dir: tempfile::TempDir,
    daemon: Child,
    address: String,
}

impl Drop for NoAvahi {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

fn no_avahi() -> NoAvahi {
    let dir = tempfile::tempdir().unwrap();
    let (daemon, address) = bus::daemon(dir.path());
    NoAvahi {
        _dir: dir,
        daemon,
        address,
    }
}

fn lan_on() -> World {
    let world = World::new();
    world.config(LAN_ON);
    world
}

/// What the client's own search finds at `at`.
async fn search(at: SocketAddrV4) -> Vec<Found> {
    let run = FakeRun::new();
    run.on("avahi-browse", Vec::<String>::new()).not_found();
    tokio::task::spawn_blocking(move || discover::find(&run, Some(at)))
        .await
        .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn test_without_avahi_the_clients_search_finds_the_service() {
    covers!("F-SVC-04", "F-RMT-08");
    let (bus, world) = (no_avahi(), lan_on());
    // The search asks one address, so the responder listens at one here.
    let at = SocketAddrV4::new(Ipv4Addr::LOCALHOST, free_port());
    let service = start(&world, &bus.address, at);
    until("the record", || service.shared().discovery.published()).await;
    let port = service.tcp_addr().unwrap().port();
    let found = search(at).await;
    assert_eq!(
        found,
        [Found {
            name: "podstage".to_owned(),
            address: LAN,
            port,
        }]
    );
    stop(service).await;
    assert!(unheld(at));
}

#[tokio::test(flavor = "current_thread")]
async fn test_the_group_hears_the_record_and_its_goodbye() {
    covers!("F-SVC-04", "F-HST-29");
    let (bus, world) = (no_avahi(), lan_on());
    let group = group();
    let ear = host(group);
    let service = start(&world, &bus.address, group);
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    let packets = heard(&ear);
    let probes = packets.iter().filter(|p| p[2] & 0x80 == 0).count();
    assert_eq!(probes, 3, "asked before it is used");
    let last = packets.last().expect("an announcement");
    assert_eq!(told(last, b"\x08podstage\x09_podstage"), Some(true));
    assert!(has(last, b"\x08podstage\x05local\x00\x00\x01\x80\x01"));
    assert!(has(last, &LAN.octets()));
    assert!(!handle.head_published());

    // Moonlight's record joins while the head runs, and leaves with it.
    handle.set_head(Some(("podstage".to_owned(), 47989)));
    until("the head's record", || handle.head_published()).await;
    let packets = heard(&ear);
    let moonlight = packets.iter().filter(|p| has(p, b"\x09_nvstream"));
    assert!(moonlight.clone().count() >= 4);
    assert!(
        moonlight
            .clone()
            .all(|p| has(p, b"\x0dpodstage-ipv4\x05local"))
    );
    handle.set_head(None);
    until("the head's goodbye", || !handle.head_published()).await;
    assert!(handle.published());

    // A raw query from outside mDNS is answered to its sender.
    let asks = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket2::SockRef::from(&asks)
        .set_multicast_if_v4(&Ipv4Addr::LOCALHOST)
        .unwrap();
    asks.set_nonblocking(true).unwrap();
    let query = b"\x12\x34\0\0\0\x01\0\0\0\0\0\0\x09_podstage\x04_tcp\x05local\0\0\x0c\0\x01";
    asks.send_to(query, group).unwrap();
    let mut buffer = [0; 1500];
    until("the answer", || asks.peek_from(&mut [0; 1500]).is_ok()).await;
    let (length, from) = asks.recv_from(&mut buffer).unwrap();
    assert_eq!(from.port(), group.port());
    assert_eq!(buffer[..4], [0x12, 0x34, 0x84, 0]);
    assert_eq!(buffer[12..query.len()], query[12..]);
    assert!(has(&buffer[..length], &LAN.octets()));

    heard(&ear);
    stop(service).await;
    let packets = heard(&ear);
    let goodbye = packets
        .iter()
        .filter_map(|p| told(p, b"\x08podstage"))
        .next_back();
    assert_eq!(goodbye, Some(false), "{packets:?}");
    drop(ear);
    assert!(unheld(group));
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_name_of_another_host_is_left_to_it() {
    covers!("F-SVC-04");
    let (bus, world) = (no_avahi(), lan_on());
    let group = group();
    let other = host(group);
    let service = start(&world, &bus.address, group);
    // The other host answers the first probe for its name: another port and
    // address.
    let srv = b"\x08podstage\x09_podstage\x04_tcp\x05local\0\0\x21\x80\x01\0\0\0\x78\0\x12\
        \0\0\0\0\xba\xb9\x04rack\x05local\0";
    let answer = [&b"\0\0\x84\0\0\0\0\x01\0\0\0\0"[..], srv].concat();
    until("the first probe", || {
        heard(&other).iter().any(|p| has(p, b"\x08podstage\x09"))
    })
    .await;
    other.send_to(&answer, group).unwrap();
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    let packets = heard(&other);
    let last = packets.last().expect("an announcement");
    assert_eq!(told(last, b"\x0bpodstage #2\x09_podstage"), Some(true));
    assert!(has(last, b"\x0apodstage-2\x05local"));
    let claimed = |p: &Vec<u8>| told(p, b"\x08podstage\x09").is_some();
    assert!(!packets.iter().any(claimed), "the name is the other's");
    stop(service).await;
}

/// Avahi comes: the own record's goodbye goes out and its socket is closed
/// before avahi is asked for one. Avahi goes: the own one is back.
#[tokio::test(flavor = "current_thread")]
async fn test_avahi_and_the_own_answers_take_turns() {
    covers!("F-SVC-04");
    let (bus, world) = (no_avahi(), lan_on());
    let group = group();
    let ear = host(group);
    let service = start(&world, &bus.address, group);
    let handle = &service.shared().discovery;
    until("the own record", || handle.published()).await;
    heard(&ear);

    let script = Script::default();
    let avahi = on_bus(&script, &bus.address).await;
    until("avahi's record", || {
        script.live().len() == 1 && handle.published()
    })
    .await;
    assert_eq!(adds(&script), ["podstage"], "one name, no #2");
    let packets = heard(&ear);
    let said: Vec<bool> = packets
        .iter()
        .filter_map(|p| told(p, b"\x08podstage"))
        .collect();
    assert_eq!(said.last(), Some(&false), "the goodbye is the last word");
    // Nothing of the service is on the port any more, and it stays quiet.
    drop(ear);
    assert!(unheld(group));

    let ear = host(group);
    drop(avahi);
    until("the own record again", || {
        heard(&ear)
            .iter()
            .any(|p| told(p, b"\x08podstage") == Some(true))
    })
    .await;
    until("published", || handle.published()).await;
    stop(service).await;
}

/// The bus goes away under the own answers: they hold, follow what is
/// wanted, and end when access from the network does.
#[tokio::test(flavor = "current_thread")]
async fn test_the_own_answers_outlive_the_bus() {
    covers!("F-SVC-04");
    let (mut bus, world) = (no_avahi(), lan_on());
    let group = group();
    let ear = host(group);
    let service = start(&world, &bus.address, group);
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    heard(&ear);
    bus.daemon.kill().unwrap();
    bus.daemon.wait().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(handle.published());
    // At most the second announcement: no goodbye and no new probe.
    let said = |p: &Vec<u8>| told(p, b"\x08podstage");
    assert!(heard(&ear).iter().all(|p| said(p) == Some(true)));
    handle.set(None);
    until("no record", || !handle.published()).await;
    assert_eq!(heard(&ear).last().and_then(said), Some(false));
    stop(service).await;
}

/// With avahi on the bus the service opens no socket for mDNS: neither
/// while avahi has its record, nor when avahi refuses it.
#[tokio::test(flavor = "current_thread")]
async fn test_with_avahi_no_socket_is_opened() {
    covers!("F-SVC-04");
    for refuse in [false, true] {
        let (bus, world) = (no_avahi(), lan_on());
        let script = Script {
            refuse,
            ..Script::default()
        };
        let _avahi = on_bus(&script, &bus.address).await;
        let group = group();
        let service = start(&world, &bus.address, group);
        let handle = &service.shared().discovery;
        let asked = if refuse { "EntryGroupNew" } else { "Commit" };
        until("avahi asked", || script.count(asked) == 1).await;
        for _ in 0..50 {
            assert!(unheld(group), "a socket beside avahi, refuse {refuse}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(handle.published(), !refuse);
        if !refuse {
            // The same calls as ever.
            assert_eq!(lines(&script).len(), 3, "{:?}", lines(&script));
        }
        stop(service).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn test_nothing_is_answered_without_network_access() {
    covers!("F-SVC-04");
    let (bus, world) = (no_avahi(), lan_on());
    let group = group();
    let service = start(&world, &bus.address, group);
    let handle = &service.shared().discovery;
    until("the record", || handle.published()).await;
    assert!(!unheld(group));
    // Access from the network goes off: no record, no socket.
    handle.set(None);
    until("no record", || !handle.published()).await;
    until("no socket", || unheld(group)).await;
    handle.set(Some(52001));
    until("the record again", || handle.published()).await;
    stop(service).await;

    world.config("schema = 1\n");
    let service = start(&world, &bus.address, group);
    assert_eq!(local(&service, &Request::get("/api/v1/hello")).status, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(unheld(group));
    stop(service).await;
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_port_held_alone_leaves_the_service_serving() {
    covers!("F-SVC-04", "T-SVC-05");
    let (bus, world) = (no_avahi(), lan_on());
    let group = group();
    let alone = UdpSocket::bind(group).unwrap();
    let service = start(&world, &bus.address, group);
    let handle = &service.shared().discovery;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!handle.published());
    assert_eq!(local(&service, &Request::get("/api/v1/hello")).status, 200);
    // The next change of what is wanted tries again.
    drop(alone);
    handle.set(Some(52001));
    until("the record", || handle.published()).await;
    stop(service).await;
}

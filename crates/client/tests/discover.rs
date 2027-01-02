//! The host search without `avahi-browse`: the client's own DNS-SD browse,
//! against answer packets in avahi's wire format and a responder on
//! loopback.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::thread;
use std::time::Duration;

use podstage_client::discover::{self, Found};
use podstage_client::mdns::Records;
use podstage_testkit::covers;
use podstage_testkit::fake_run::FakeRun;

const SERVICE: &str = "_podstage._tcp";

/// `_podstage._tcp.local` at offset 12, `local` at 27.
const QUESTION: &[u8] = b"\x09_podstage\x04_tcp\x05local\x00\x00\x0c\x00\x01";

/// A PTR answer for `Demo Racer`; its instance name starts at offset 50
/// and points back to the service name.
const PTR: &[u8] = b"\xc0\x0c\x00\x0c\x00\x01\x00\x00\x00\x0a\x00\x0d\x0aDemo Racer\xc0\x0c";

/// SRV of the instance (offset 50): port 47800 on `podstage.local`, whose
/// name starts at offset 81 and points back to `local`.
const SRV: &[u8] =
    b"\xc0\x32\x00\x21\x00\x01\x00\x00\x00\x0a\x00\x11\x00\x00\x00\x00\xba\xb8\x08podstage\xc0\x1b";

const TXT: &[u8] = b"\xc0\x32\x00\x10\x00\x01\x00\x00\x00\x0a\x00\x06\x05api=2";

/// A record of `podstage.local` (offset 81 in the full answer).
const A: &[u8] = b"\xc0\x51\x00\x01\x00\x01\x00\x00\x00\x0a\x00\x04\xc0\xa8\x01\x32";

fn header(answers: u8, additionals: u8) -> Vec<u8> {
    vec![0, 0, 0x84, 0, 0, 1, 0, answers, 0, 0, 0, additionals]
}

/// The one answer avahi gives to a PTR query: everything in one packet.
fn full() -> Vec<u8> {
    [&header(1, 3), QUESTION, PTR, SRV, TXT, A].concat()
}

fn demo_host() -> Found {
    Found {
        name: "Demo Racer".to_owned(),
        address: Ipv4Addr::new(192, 168, 1, 50),
        port: 47800,
    }
}

fn read(packets: &[&[u8]]) -> Vec<Found> {
    let mut records = Records::new(SERVICE);
    for packet in packets {
        records.absorb(packet);
    }
    records.found()
}

/// A response with one record written out without compression.
fn response(records: &[(&str, u16, u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, records.len() as u8, 0, 0, 0, 0];
    for (owner, kind, ttl, data) in records {
        out.extend(name(owner));
        out.extend(kind.to_be_bytes());
        out.extend([0, 1]);
        out.extend(ttl.to_be_bytes());
        out.extend((data.len() as u16).to_be_bytes());
        out.extend(data);
    }
    out
}

fn name(dotted: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for label in dotted.split('.') {
        out.push(label.len() as u8);
        out.extend(label.as_bytes());
    }
    out.push(0);
    out
}

fn srv(port: u16, target: &str) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0];
    out.extend(port.to_be_bytes());
    out.extend(name(target));
    out
}

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_SRV: u16 = 33;

#[test]
fn test_one_answer_with_compressed_names_is_a_host() {
    covers!("F-RMT-08");
    assert_eq!(read(&[&full()]), vec![demo_host()]);
}

#[test]
fn test_records_of_several_packets_join_and_names_ignore_case() {
    covers!("F-RMT-08");
    let ptr = [&header(1, 0), QUESTION, PTR].concat();
    let srv = response(&[(
        "demo racer._PODSTAGE._tcp.local",
        TYPE_SRV,
        10,
        srv(47800, "Podstage.local"),
    )]);
    let a = response(&[("podstage.local", TYPE_A, 10, vec![192, 168, 1, 50])]);
    assert!(read(&[&ptr, &srv]).is_empty());
    assert_eq!(read(&[&ptr, &srv, &a]), vec![demo_host()]);
}

#[test]
fn test_what_is_not_an_announced_host_is_left_out() {
    covers!("F-RMT-08");
    let announce = |ttl: u32, address: [u8; 4], port: u16, instance: &str| {
        let full = format!("{instance}._podstage._tcp.local");
        response(&[
            ("_podstage._tcp.local", TYPE_PTR, ttl, name(&full)),
            (&full, TYPE_SRV, ttl, srv(port, "podstage.local")),
            ("podstage.local", TYPE_A, ttl, address.to_vec()),
        ])
    };
    let good = [192, 168, 1, 50];
    assert_eq!(read(&[&announce(10, good, 47800, "a")]).len(), 1);
    // A goodbye, port 0, addresses no client can dial.
    assert!(read(&[&announce(0, good, 47800, "a")]).is_empty());
    assert!(read(&[&announce(10, good, 0, "a")]).is_empty());
    assert!(read(&[&announce(10, [0, 0, 0, 0], 47800, "a")]).is_empty());
    assert!(read(&[&announce(10, [224, 0, 0, 251], 47800, "a")]).is_empty());
    // A query is not an answer.
    let mut query = announce(10, good, 47800, "a");
    query[2] = 0;
    assert!(read(&[&query]).is_empty());
    // The name is drawn: no control characters.
    let found = read(&[&announce(10, good, 47800, "bad\u{1b}[31m")]);
    assert_eq!(found[0].name, "bad[31m");
    // More than a page lists, as some may not answer, and not any number.
    let many: Vec<Vec<u8>> = (0..64)
        .map(|i| announce(10, good, 47800 + i, &format!("h{i}")))
        .collect();
    let mut many: Vec<&[u8]> = many.iter().map(Vec::as_slice).collect();
    assert_eq!(read(&many).len(), 64);
    let more = announce(10, good, 47900, "more");
    many.push(&more);
    assert_eq!(read(&many).len(), 64);
}

/// Both ways of the search take the same addresses.
#[test]
fn test_avahi_brings_no_address_another_host_cannot_have() {
    covers!("F-RMT-08");
    let line = |address: &str, port: u16| {
        format!("=;eth0;IPv4;podstage;_podstage._tcp;local;x.local;{address};{port};\n")
    };
    for bad in [
        "127.0.0.1",
        "127.8.9.1",
        "0.0.0.0",
        "224.0.0.251",
        "255.255.255.255",
    ] {
        assert!(discover::parse(&line(bad, 47800)).is_empty(), "{bad}");
    }
    let many: String = (0..80).map(|i| line("192.168.1.50", 47800 + i)).collect();
    assert_eq!(discover::parse(&many).len(), 64);
}

#[test]
fn test_a_cut_or_malformed_packet_is_read_as_far_as_it_holds() {
    covers!("F-RMT-08");
    let packet = full();
    for length in 0..packet.len() {
        let found = read(&[&packet[..length]]);
        // The address is the last record: nothing before it is a host.
        assert!(found.is_empty(), "cut at {length}: {found:?}");
    }
    // Every byte replaced by a pointer mark, a length or zero.
    for at in 0..packet.len() {
        for byte in [0x00, 0x3f, 0x40, 0x80, 0xc0, 0xff] {
            let mut bad = packet.clone();
            bad[at] = byte;
            read(&[&bad]);
        }
    }
    // A pointer to itself, one forward, and two that name each other.
    for loop_name in [&b"\xc0\x0c"[..], b"\xc0\x20", b"\x01a\xc0\x0c"] {
        let bad = [
            &[0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0][..],
            loop_name,
            b"\x00\x0c\x00\x01\x00\x00\x00\x0a\x00\x02\xc0\x0c",
        ]
        .concat();
        assert!(read(&[&bad]).is_empty());
    }
    // Counts that promise more records than there are.
    let lies = [
        0, 0, 0x84, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    ];
    assert!(read(&[&lies]).is_empty());
}

/// Answers each query with what `answer` gives for its question bytes,
/// and hands the queries on.
fn responder(
    answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static,
) -> (SocketAddrV4, std::sync::mpsc::Receiver<Vec<u8>>) {
    let socket = UdpSocket::bind("127.0.0.1:0").expect("bind");
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let SocketAddr::V4(at) = socket.local_addr().expect("address") else {
        panic!("not IPv4");
    };
    let (send, queries) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut buffer = [0; 1500];
        while let Ok((length, from)) = socket.recv_from(&mut buffer) {
            let query = buffer[..length].to_vec();
            if let Some(packet) = answer(&query[12..]) {
                socket.send_to(&packet, from).expect("answer");
            }
            if send.send(query).is_err() {
                break;
            }
        }
    });
    (at, queries)
}

fn no_avahi() -> FakeRun {
    let run = FakeRun::new();
    run.on("avahi-browse", Vec::<String>::new()).not_found();
    run
}

#[test]
fn test_without_avahi_browse_the_client_asks_itself() {
    covers!("F-RMT-08");
    let (at, queries) = responder(|_| Some(full()));
    assert_eq!(discover::find(&no_avahi(), Some(at)), vec![demo_host()]);
    let query = queries.recv().expect("a query");
    // One question, no records: PTR of the head's service type.
    assert_eq!(&query[4..12], &[0, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&query[12..], QUESTION);
}

#[test]
fn test_missing_records_are_asked_for() {
    covers!("F-RMT-08");
    let (at, _queries) = responder(|question| {
        let kind = u16::from_be_bytes([question[question.len() - 4], question[question.len() - 3]]);
        match kind {
            TYPE_PTR => Some([&header(1, 0), QUESTION, PTR].concat()),
            TYPE_SRV => Some(response(&[(
                "Demo Racer._podstage._tcp.local",
                TYPE_SRV,
                10,
                srv(47800, "podstage.local"),
            )])),
            TYPE_A => Some(response(&[(
                "podstage.local",
                TYPE_A,
                10,
                vec![192, 168, 1, 50],
            )])),
            _ => None,
        }
    });
    assert_eq!(discover::find(&no_avahi(), Some(at)), vec![demo_host()]);
}

#[test]
fn test_the_own_browse_runs_only_when_avahi_cannot() {
    covers!("F-RMT-08");
    let (at, queries) = responder(|_| Some(full()));
    // avahi-browse with a stopped daemon exits with an error.
    let run = FakeRun::new();
    run.on("avahi-browse", Vec::<String>::new()).ran(
        1,
        "",
        "Failed to create client object: Daemon not running\n",
    );
    assert_eq!(discover::find(&run, Some(at)), vec![demo_host()]);
    queries.try_iter().for_each(drop);

    // A working avahi answers alone, also with no host.
    let run = FakeRun::new();
    run.on("avahi-browse", Vec::<String>::new()).ok("");
    assert!(discover::find(&run, Some(at)).is_empty());
    assert!(queries.try_recv().is_err());
    // A hanging one finds nothing either: the client asks itself.
    let run = FakeRun::new();
    run.on("avahi-browse", Vec::<String>::new()).no_answer();
    assert_eq!(discover::find(&run, Some(at)), vec![demo_host()]);
    // Without a target there is nothing to ask.
    assert!(discover::find(&no_avahi(), None).is_empty());
}

/// `data` under an rdlength of `length`, followed by a second record: a read
/// past the record would take its bytes.
fn cut(owner: &str, kind: u16, data: &[u8], length: u16) -> Vec<u8> {
    let mut out = name(owner);
    out.extend(kind.to_be_bytes());
    out.extend([0, 1]);
    out.extend(10u32.to_be_bytes());
    out.extend(length.to_be_bytes());
    out.extend(data);
    out
}

#[test]
fn test_rdata_is_read_inside_its_record_only() {
    covers!("F-RMT-08");
    let instance = "a._podstage._tcp.local";
    let ptr = response(&[("_podstage._tcp.local", TYPE_PTR, 10, name(instance))]);
    let a = response(&[("podstage.local", TYPE_A, 10, vec![192, 168, 1, 50])]);
    let data = srv(47800, "podstage.local");
    for length in [0u16, 4, 6, data.len() as u16 - 1] {
        let mut bad = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        bad.extend(cut(instance, TYPE_SRV, &data, length));
        assert!(read(&[&ptr, &bad, &a]).is_empty(), "SRV of {length}");
    }
    let srv = response(&[(instance, TYPE_SRV, 10, srv(47800, "podstage.local"))]);
    let target = name(instance);
    let mut bad = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    bad.extend(cut("_podstage._tcp.local", TYPE_PTR, &target, 3));
    assert!(read(&[&bad, &srv, &a]).is_empty(), "PTR past its record");
    assert_eq!(read(&[&ptr, &srv, &a]).len(), 1);
}

/// A chain of pointers ends the packet: each name of a packet could walk a
/// thousand of them.
#[test]
fn test_a_name_behind_many_pointers_is_not_read() {
    covers!("F-RMT-08");
    let instance = "a._podstage._tcp.local";
    let packet = |pointers: u16| {
        let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, 4, 0, 0, 0, 0];
        // A record of a type nobody reads carries the chain: each pointer
        // names the one before it, the first the PTR record's owner.
        out.extend(name("_podstage._tcp.local"));
        out.extend([0, 99, 0, 1, 0, 0, 0, 10]);
        out.extend((2 * pointers).to_be_bytes());
        let chain = out.len() as u16;
        for i in 0..pointers {
            let to = if i == 0 { 12 } else { chain + 2 * (i - 1) };
            out.extend((0xc000 | to).to_be_bytes());
        }
        out.extend((0xc000 | (chain + 2 * (pointers - 1))).to_be_bytes());
        let target = name(instance);
        out.extend([0, 12, 0, 1, 0, 0, 0, 10, 0, target.len() as u8]);
        out.extend(target);
        let rest = [
            (instance, TYPE_SRV, 10, srv(47800, "podstage.local")),
            ("podstage.local", TYPE_A, 10, vec![192, 168, 1, 50]),
        ];
        out.extend(&response(&rest)[12..]);
        out
    };
    assert_eq!(read(&[&packet(100)]).len(), 1);
    assert!(read(&[&packet(1000)]).is_empty());
}

#[test]
fn test_a_loopback_address_is_no_host() {
    covers!("F-RMT-08");
    let instance = "a._podstage._tcp.local";
    let packet = response(&[
        ("_podstage._tcp.local", TYPE_PTR, 10, name(instance)),
        (instance, TYPE_SRV, 10, srv(47800, "podstage.local")),
        ("podstage.local", TYPE_A, 10, vec![127, 0, 0, 1]),
    ]);
    assert!(read(&[&packet]).is_empty());
}

#[test]
fn test_long_names_and_many_records_are_bounded() {
    covers!("F-RMT-08");
    let long = vec!["x".repeat(63); 5].join(".");
    let instance = "a._podstage._tcp.local";
    let address = vec![192, 168, 1, 50];
    let records = [
        (long.as_str(), TYPE_A, 10, address.clone()),
        ("_podstage._tcp.local", TYPE_PTR, 10, name(instance)),
        (instance, TYPE_SRV, 10, srv(47800, "podstage.local")),
        ("podstage.local", TYPE_A, 10, address),
    ];
    // A name over 255 bytes ends the packet before the host behind it.
    assert!(read(&[&response(&records)]).is_empty());
    assert_eq!(read(&[&response(&records[1..])]).len(), 1);
    // The 65th instance is dropped, and with it its host.
    let mut records = Records::new(SERVICE);
    for i in 0..65 {
        let full = format!("h{i}._podstage._tcp.local");
        records.absorb(&response(&[(
            "_podstage._tcp.local",
            TYPE_PTR,
            10,
            name(&full),
        )]));
    }
    let last = "h64._podstage._tcp.local";
    records.absorb(&response(&[
        (last, TYPE_SRV, 10, srv(47800, "podstage.local")),
        ("podstage.local", TYPE_A, 10, vec![192, 168, 1, 50]),
    ]));
    assert!(records.found().is_empty());
}

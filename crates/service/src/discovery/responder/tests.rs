//! The responder's logic with the clock and the packets in the test's hand.

use podstage_client::mdns::{Name, TYPE_A, TYPE_PTR, TYPE_SRV};
use podstage_testkit::covers;

use super::super::packet::{TYPE_ANY, TYPE_TXT};
use super::*;

mod attacks;

const PORT: u16 = 5353;
const KIND: &str = "_podstage._tcp.local";

fn group() -> SocketAddrV4 {
    SocketAddrV4::new([224, 0, 0, 251].into(), PORT)
}

fn link(index: u32, address: [u8; 4]) -> Link {
    Link {
        name: format!("lan{index}"),
        index,
        addresses: vec![(address.into(), [255, 255, 255, 0].into())],
    }
}

fn peer(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new([192, 168, 1, 9].into(), port)
}

fn wanted() -> Vec<Wanted> {
    vec![(Record::Podstage, "box".to_owned(), 47800)]
}

fn on(links: Vec<Link>, wanted: &[Wanted], now: Instant) -> Speaker {
    let mut s = Speaker::new(group());
    s.take(wanted, Some(links), now);
    s
}

fn one_link() -> Vec<Link> {
    vec![link(2, [192, 168, 1, 50])]
}

/// Runs what is due up to nothing more or `steps` times; each packet with
/// the time it was said.
fn steps(s: &mut Speaker, steps: usize) -> Vec<(Instant, Message)> {
    let mut out = Vec::new();
    for _ in 0..steps {
        let Some(due) = s.due() else { break };
        s.tick(due);
        out.extend(said(s).into_iter().map(|m| (due, m)));
    }
    out
}

fn said(s: &mut Speaker) -> Vec<Message> {
    let of = |d: Datagram| {
        assert!(d.packet.len() <= 1472, "{} bytes", d.packet.len());
        read(&d.packet).expect("a packet that reads")
    };
    s.drain().into_iter().map(of).collect()
}

/// A speaker whose records stand, and the time then.
fn standing(links: Vec<Link>, wanted: &[Wanted]) -> (Speaker, Instant) {
    let mut s = on(links, wanted, Instant::now());
    let last = steps(&mut s, 20).last().expect("announcements").0;
    assert!(s.stands(Record::Podstage));
    (s, last + Duration::from_secs(5))
}

fn labels(name: &str) -> Name {
    name.split('.').map(|l| l.as_bytes().to_vec()).collect()
}

fn instance(name: &str) -> Name {
    let mut out = labels(KIND);
    out.insert(0, name.as_bytes().to_vec());
    out
}

fn query(name: Name, kind: u16) -> Vec<u8> {
    questions(vec![Question { name, kind }])
}

fn questions(questions: Vec<Question>) -> Vec<u8> {
    write(
        Form::Probe,
        &Parts {
            questions,
            ..Parts::default()
        },
    )
}

/// The records of another host named `name`.
fn theirs(name: &str, port: u16, address: [u8; 4]) -> Vec<(u8, Rr)> {
    records(Record::Podstage, name, port, &link(9, address))
}

fn announcement(records: &[(u8, Rr)]) -> Vec<u8> {
    answer(Form::Group, Vec::new(), records, ALL)
}

fn kinds(records: &[Rr]) -> Vec<u16> {
    records.iter().map(|rr| rr.kind).collect()
}

#[test]
fn test_a_name_is_probed_then_announced_twice() {
    covers!("F-SVC-04");
    let start = Instant::now();
    let mut s = on(one_link(), &wanted(), start);
    let all = steps(&mut s, 20);
    assert_eq!(all.len(), 5, "three probes, two announcements: {all:?}");
    assert!(all[0].0 <= start + PROBE_JITTER);
    for (at, probe) in &all[..3] {
        assert!(*at <= all[3].0 && !probe.response);
        let asked: Vec<&Name> = probe.questions.iter().map(|q| &q.name).collect();
        assert_eq!(asked, [&instance("box"), &labels("box.local")]);
        assert!(probe.questions.iter().all(|q| q.kind == TYPE_ANY));
        assert_eq!(kinds(&probe.authority), [TYPE_SRV, TYPE_TXT, TYPE_A]);
        assert!(probe.authority.iter().all(|rr| !rr.unique));
    }
    assert_eq!(all[3].0 - all[0].0, PROBE_WAIT * 3);
    assert_eq!(all[4].0 - all[3].0, Duration::from_secs(1));
    let (_, told) = &all[3];
    assert!(told.response && told.questions.is_empty());
    assert_eq!(
        kinds(&told.answers),
        [TYPE_PTR, TYPE_PTR, TYPE_SRV, TYPE_TXT, TYPE_A]
    );
    let flush: Vec<bool> = told.answers.iter().map(|rr| rr.unique).collect();
    assert_eq!(flush, [false, false, true, true, true]);
    let ttl: Vec<u32> = told.answers.iter().map(|rr| rr.ttl).collect();
    assert_eq!(ttl, [4500, 4500, 120, 4500, 120]);
    assert_eq!(told.answers[4].data, [192, 168, 1, 50]);
    let text = format!("\x0eversion={}\x05api=2", env!("CARGO_PKG_VERSION"));
    assert_eq!(told.answers[3].data[1..], text.as_bytes()[1..]);
    assert_eq!(s.due(), None, "nothing more to do, no timer");
}

#[test]
fn test_before_the_announcement_nothing_is_answered() {
    covers!("F-SVC-04");
    let now = Instant::now();
    let mut s = on(one_link(), &wanted(), now);
    steps(&mut s, 2);
    s.hear(0, &query(labels(KIND), TYPE_PTR), peer(40000), now);
    s.hear(0, &query(labels(KIND), TYPE_PTR), peer(PORT), now);
    assert!(s.drain().is_empty());
    assert!(!s.stands(Record::Podstage));
}

#[test]
fn test_a_taken_name_is_replaced_as_avahi_does() {
    covers!("F-SVC-04");
    let now = Instant::now();
    let mut s = on(one_link(), &wanted(), now);
    steps(&mut s, 1);
    let taken = theirs("BOX", 47800, [192, 168, 1, 9]);
    s.hear(0, &announcement(&taken), peer(PORT), now);
    let all = steps(&mut s, 20);
    assert_eq!(all.len(), 5, "probed anew");
    assert_eq!(all[0].1.questions[0].name, instance("box #2"));
    assert_eq!(all[0].1.questions[1].name, labels("box-2.local"));
    assert!(s.stands(Record::Podstage));

    // Every name is taken: eight are tried, then it is quiet for a while.
    let mut s = on(one_link(), &wanted(), now);
    let mut names = Vec::new();
    while s.due().is_some_and(|due| due < now + PAUSE) {
        let (_, probe) = steps(&mut s, 1).pop().expect("a probe");
        let name = String::from_utf8(probe.questions[0].name[0].clone()).unwrap();
        let taken = theirs(&name, 1, [192, 168, 1, 9]);
        names.push(name);
        s.hear(0, &announcement(&taken), peer(PORT), now);
    }
    assert_eq!(names.len(), TRIES as usize, "{names:?}");
    assert_eq!(names.last().unwrap(), "box #8");
    assert!(!s.stands(Record::Podstage));
    // The next change of what is wanted starts over.
    s.take(&wanted(), None, now);
    assert_eq!(steps(&mut s, 1)[0].1.questions[0].name, instance("box"));
}

/// The names tried are counted anew once one stood for a while.
#[test]
fn test_a_name_lost_now_and_then_is_replaced_each_time() {
    covers!("F-SVC-04");
    let (mut s, mut now) = standing(one_link(), &wanted());
    for round in 0..2 * TRIES {
        let taken = theirs(&s.entries[0].name.clone(), 1, [192, 168, 1, 9]);
        // Found while it stands, then again by the probe.
        s.hear(0, &announcement(&taken), peer(PORT), now);
        s.hear(0, &announcement(&taken), peer(PORT), now);
        now = steps(&mut s, 20).last().expect("announcements").0 + STEADY;
        assert!(s.stands(Record::Podstage), "round {round}");
    }
    assert_eq!(s.entries[0].name, format!("box #{}", 2 * TRIES + 1));
}

#[test]
fn test_alternatives_fit_a_label() {
    covers!("F-SVC-04");
    assert_eq!(alternative("box"), "box #2");
    assert_eq!(alternative("box #2"), "box #3");
    assert_eq!(alternative("box #x"), "box #x #2");
    assert_eq!(alternative("box #4294967295"), "box #4294967295 #2");
    let long = format!("{}é", "a".repeat(59));
    assert_eq!(alternative(&long), format!("{} #2", "a".repeat(59)));
}

#[test]
fn test_a_conflict_with_standing_records_probes_again() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    // The same records, a goodbye and another host's name are no conflict.
    let own = records(Record::Podstage, "box", 47800, &one_link()[0]);
    s.hear(0, &announcement(&own), peer(PORT), now);
    let other = theirs("box", 1, [192, 168, 1, 9]);
    let bye = answer(Form::Goodbye, Vec::new(), &other, ALL);
    s.hear(0, &bye, peer(PORT), now);
    let host = theirs("rack", 47800, [192, 168, 1, 9]);
    s.hear(0, &announcement(&host), peer(PORT), now);
    // So is a response that does not come from the mDNS port.
    s.hear(0, &announcement(&other), peer(40000), now);
    assert!(s.stands(Record::Podstage) && s.due().is_none());
    s.hear(0, &announcement(&other), peer(PORT), now);
    assert!(!s.stands(Record::Podstage));
    let first = &steps(&mut s, 1)[0].1;
    assert_eq!(first.questions[0].name, instance("box"), "the same name");
}

#[test]
fn test_of_two_that_probe_at_once_the_lesser_waits() {
    covers!("F-SVC-04");
    let now = Instant::now();
    for (port, waits) in [(47801, true), (47799, false), (47800, false)] {
        let mut s = on(one_link(), &wanted(), now);
        let (at, _) = steps(&mut s, 1)[0];
        let address = [192, 168, 1, if port == 47800 { 50 } else { 9 }];
        // The service's records alone: the host names' order is another.
        let theirs: Vec<(u8, Rr)> = theirs("box", port, address)
            .into_iter()
            .filter(|(bit, _)| [SERVICE, TEXT].contains(bit))
            .collect();
        s.hear(0, &probe(&theirs), peer(PORT), at);
        let wait = if waits { LOST_WAIT } else { PROBE_WAIT };
        assert_eq!(s.due(), Some(at + wait), "port {port}");
        // The winner's other two probes change nothing.
        if waits {
            for i in 1..3 {
                s.hear(0, &probe(&theirs), peer(PORT), at + PROBE_WAIT * i);
            }
            assert_eq!(s.due(), Some(at + wait));
            assert_eq!((s.entries[0].name.as_str(), s.entries[0].lost), ("box", 1));
        }
    }
}

/// Both interfaces of one machine in one network: each hears the other.
#[test]
fn test_the_machines_own_packets_are_no_conflict() {
    covers!("F-SVC-04");
    let links = vec![link(2, [192, 168, 1, 50]), link(3, [192, 168, 1, 51])];
    let mut s = on(links, &wanted(), Instant::now());
    let mut count = 0;
    while let Some(due) = s.due() {
        s.tick(due);
        for d in s.drain() {
            count += 1;
            assert!(count <= 30, "it never comes to rest");
            let from = SocketAddrV4::new([192, 168, 1, 50 + d.link as u8].into(), PORT);
            for at in 0..2 {
                s.hear(at, &d.packet, from, due);
            }
        }
    }
    assert!(s.stands(Record::Podstage));
    assert_eq!(s.entries[0].name, "box");
}

#[test]
fn test_a_resolver_outside_mdns_is_answered_alone() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let mut packet = query(labels("_PODSTAGE._tcp.local"), TYPE_PTR);
    packet[..2].copy_from_slice(&[0xab, 0xcd]);
    s.hear(0, &packet, peer(40000), now);
    let out = s.drain();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].to, peer(40000));
    let m = read(&out[0].packet).unwrap();
    assert_eq!((m.id, m.response), (0xabcd, true));
    assert_eq!(m.questions.len(), 1, "the question is repeated");
    assert_eq!(kinds(&m.answers), [TYPE_PTR]);
    assert_eq!(kinds(&m.additional), [TYPE_SRV, TYPE_TXT, TYPE_A]);
    let all = m.answers.iter().chain(&m.additional);
    assert!(all.clone().all(|rr| rr.ttl <= 10 && !rr.unique));
    assert_eq!(s.due(), None, "the group hears nothing");

    // What the answer left out, and the list of types.
    for (name, kind, answers) in [
        (instance("box"), TYPE_SRV, vec![TYPE_SRV]),
        (instance("box"), TYPE_ANY, vec![TYPE_SRV, TYPE_TXT]),
        (labels("box.local"), TYPE_A, vec![TYPE_A]),
        (
            labels("_services._dns-sd._udp.local"),
            TYPE_PTR,
            vec![TYPE_PTR],
        ),
    ] {
        s.hear(0, &query(name, kind), peer(40000), now);
        let m = said(&mut s).pop().expect("an answer");
        assert_eq!(kinds(&m.answers), answers);
    }
    // Names and types that are not ours.
    for (name, kind) in [
        (labels("_http._tcp.local"), TYPE_PTR),
        (labels("rack.local"), TYPE_A),
        (instance("rack"), TYPE_SRV),
        (labels("box.local"), 28),
        (labels(KIND), TYPE_A),
    ] {
        s.hear(0, &query(name, kind), peer(40000), now);
        s.hear(0, &query(labels("local"), TYPE_ANY), peer(PORT), now);
        assert!(s.drain().is_empty() && s.due().is_none());
    }
}

#[test]
fn test_one_question_many_times_is_one_answer() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let one = Question {
        name: labels(KIND),
        kind: TYPE_PTR,
    };
    s.hear(0, &questions(vec![one; 50]), peer(40000), now);
    let out = said(&mut s);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].questions.len(), 1);
}

#[test]
fn test_resolvers_get_twenty_answers_a_second() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let ask = query(labels(KIND), TYPE_PTR);
    for i in 0..200 {
        s.hear(0, &ask, peer(40000 + i), now);
    }
    assert_eq!(s.drain().len(), LEGACY_MAX as usize);
    s.hear(0, &ask, peer(40000), now + Duration::from_secs(1));
    assert_eq!(s.drain().len(), 1, "the next second");
}

#[test]
fn test_the_group_hears_one_answer_a_second() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let ask = query(labels(KIND), TYPE_PTR);
    let mut told = Vec::new();
    // Ten seconds of a query every ten milliseconds.
    for i in 0..1000 {
        let at = now + Duration::from_millis(i * 10);
        s.tick(at);
        told.extend(said(&mut s).into_iter().map(|_| at));
        s.hear(0, &ask, peer(PORT), at);
    }
    assert!((9..=10).contains(&told.len()), "{}", told.len());
    assert!(told.windows(2).all(|w| w[1] - w[0] >= ANSWER_GAP));
    // A single one is answered soon, not with the other hosts at once.
    let (mut s, now) = standing(one_link(), &wanted());
    s.hear(0, &ask, peer(PORT), now);
    let wait = s.due().unwrap() - now;
    assert!((20..=120).contains(&wait.as_millis()), "{wait:?}");
}

#[test]
fn test_a_probe_for_the_name_is_answered_in_time() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let taken = probe(&theirs("box", 1, [192, 168, 1, 9]));
    for i in 0..3 {
        let at = now + PROBE_WAIT * i;
        s.hear(0, &taken, peer(PORT), at);
        assert_eq!(s.due(), Some(at));
        s.tick(at);
        let m = said(&mut s).pop().expect("a defence");
        assert_eq!(kinds(&m.answers), [TYPE_SRV, TYPE_TXT, TYPE_A]);
    }
}

#[test]
fn test_what_the_sender_knows_is_not_said_again() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let own = records(Record::Podstage, "box", 47800, &one_link()[0]);
    for (ttl, answered) in [(4500, false), (2250, false), (2249, true)] {
        let mut known = own[0].1.clone();
        known.ttl = ttl;
        let packet = write(
            Form::Probe,
            &Parts {
                questions: vec![Question {
                    name: labels(KIND),
                    kind: TYPE_PTR,
                }],
                answers: vec![&known],
                ..Parts::default()
            },
        );
        s.hear(0, &packet, peer(PORT), now);
        assert_eq!(s.due().is_some(), answered, "{ttl}");
    }
}

#[test]
fn test_only_the_links_own_network_is_heard() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let ask = query(labels(KIND), TYPE_PTR);
    for stranger in [
        [203, 0, 113, 7],
        [192, 168, 2, 9],
        [0, 0, 0, 0],
        [127, 0, 0, 1],
    ] {
        for port in [PORT, 40000] {
            let from = SocketAddrV4::new(stranger.into(), port);
            s.hear(0, &ask, from, now);
            let taken = theirs("box", 1, [203, 0, 113, 7]);
            s.hear(0, &announcement(&taken), from, now);
        }
    }
    // A link that is not there.
    s.hear(1, &ask, peer(40000), now);
    assert!(s.drain().is_empty() && s.due().is_none());
    assert!(s.stands(Record::Podstage));
}

#[test]
fn test_each_link_is_told_its_own_address() {
    covers!("F-SVC-04", "F-HST-29");
    let links = vec![link(2, [192, 168, 1, 50]), link(5, [10, 88, 0, 1])];
    let both = [
        (Record::Podstage, "box".to_owned(), 47800),
        (Record::Head, "Living Room".to_owned(), 47989),
    ];
    let (mut s, now) = standing(links, &both);
    assert!(s.stands(Record::Head));
    let head = labels("_nvstream._tcp.local");
    for (at, from, address) in [
        (0, [192, 168, 1, 9], [192, 168, 1, 50]),
        (1, [10, 88, 0, 9], [10, 88, 0, 1]),
    ] {
        let from = SocketAddrV4::new(from.into(), 40000);
        s.hear(at, &query(head.clone(), TYPE_PTR), from, now);
        let m = said(&mut s).pop().expect("the head's record");
        assert_eq!(m.additional[1].data, [0], "no TXT");
        assert_eq!(m.additional[2].name, labels("living-room-ipv4.local"));
        assert_eq!(m.additional[2].data, address);
    }
}

#[test]
fn test_what_is_no_longer_wanted_gets_a_goodbye() {
    covers!("F-SVC-04", "F-HST-29");
    let both = [
        (Record::Podstage, "box".to_owned(), 47800),
        (Record::Head, "box".to_owned(), 47989),
    ];
    let (mut s, now) = standing(one_link(), &both);
    s.withdraw(&both[..1]);
    let out = said(&mut s);
    assert_eq!(out.len(), 1);
    // Neither the host's address nor the shared list of types.
    assert_eq!(kinds(&out[0].answers), [TYPE_PTR, TYPE_SRV, TYPE_TXT]);
    assert!(out[0].answers.iter().all(|rr| rr.ttl == 0));
    assert!(!s.stands(Record::Head) && s.stands(Record::Podstage));
    // Another port: the old record goes, the new one is probed.
    let moved = [(Record::Podstage, "box".to_owned(), 47900)];
    s.withdraw(&moved);
    assert_eq!(said(&mut s).len(), 1);
    s.take(&moved, None, now);
    assert!(!s.stands(Record::Podstage));
    // What was never announced is not withdrawn, and the same is kept.
    s.withdraw(&moved);
    s.withdraw(&[]);
    assert!(s.drain().is_empty());
    assert_eq!(s.due(), None);
}

#[test]
fn test_other_addresses_are_probed_under_the_same_name() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    s.entries[0].name = "box #2".to_owned();
    s.withdraw(&wanted());
    s.take(&wanted(), Some(vec![link(2, [192, 168, 1, 77])]), now);
    assert!(s.drain().is_empty(), "no goodbye");
    let all = steps(&mut s, 20);
    assert_eq!(all[0].1.questions[0].name, instance("box #2"));
    assert_eq!(all[4].1.answers[4].data, [192, 168, 1, 77]);
    // No network: quiet, and not published.
    s.take(&wanted(), Some(Vec::new()), now);
    assert!(s.due().is_none() && !s.stands(Record::Podstage));
}

#[test]
fn test_malformed_packets_change_nothing() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let ask = query(labels(KIND), TYPE_PTR);
    let taken = announcement(&theirs("box", 1, [192, 168, 1, 9]));
    for packet in [&ask, &taken] {
        for length in 0..packet.len() {
            s.hear(0, &packet[..length], peer(PORT), now);
            s.hear(0, &packet[..length], peer(40000), now);
        }
    }
    assert!(s.drain().is_empty() && s.due().is_none());
    assert!(s.stands(Record::Podstage));
    // Counts past the end, codes that are not mDNS, more than a frame.
    let mut lies = ask.clone();
    lies[4..12].fill(0xff);
    let mut code = ask.clone();
    code[2] = 0x28;
    let mut long = ask.clone();
    long.resize(1501, 0);
    for bad in [&lies, &code, &long] {
        s.hear(0, bad, peer(40000), now);
        assert!(s.drain().is_empty());
    }
    // Any byte, anywhere: it does not panic and says little.
    let sources = [ask, taken, probe(&theirs("box", 1, [192, 168, 1, 9]))];
    for (i, source) in sources.iter().enumerate() {
        for at in 0..source.len() {
            for byte in [0x00, 0x01, 0x3f, 0x40, 0x80, 0xc0, 0xff] {
                let mut bad = source.clone();
                bad[at] = byte;
                let later = now + Duration::from_secs(10 * (i as u64 + 1));
                s.hear(0, &bad, peer(PORT), later);
                s.hear(0, &bad, peer(40000), later);
                assert!(s.drain().len() <= 1);
            }
        }
    }
}

#[test]
fn test_a_flood_is_counted_by_the_second() {
    covers!("F-SVC-04");
    let now = Instant::now();
    let mut w = Window::default();
    assert!((0..3).all(|_| w.full(3, now).is_none()));
    let end = now + Duration::from_secs(1);
    assert_eq!(w.full(3, now + Duration::from_millis(900)), Some(end));
    assert_eq!(w.full(3, end), None);
}

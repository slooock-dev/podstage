//! What a neighbour can make the responder do with crafted packets.

use podstage_testkit::logs;

use super::super::super::packet::LABELS_MAX;
use super::super::super::records::BUILT;
use super::*;

/// A query for `name` in wire form, then for the same name `more` times by
/// a pointer, with `known` PTR records of that name; each points to
/// `label` under it.
fn compressed(name: &[u8], more: usize, known: usize, label: &[u8]) -> Vec<u8> {
    let mut out = vec![0; 12];
    out[4..6].copy_from_slice(&(more as u16 + 1).to_be_bytes());
    out[6..8].copy_from_slice(&(known as u16).to_be_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(&[0, 255, 0, 1]);
    for _ in 0..more {
        out.extend_from_slice(&[0xc0, 12, 0, 255, 0, 1]);
    }
    for _ in 0..known {
        out.extend_from_slice(&[0xc0, 12, 0, 12, 0, 1, 0, 0, 17, 148, 0]);
        out.push(label.len() as u8 + 2);
        out.extend_from_slice(label);
        out.extend_from_slice(&[0xc0, 12]);
    }
    out
}

/// A name of `labels` labels of one byte, in wire form.
fn deep(labels: usize) -> Vec<u8> {
    let mut out = b"\x01a".repeat(labels);
    out.push(0);
    out
}

/// Somebody answers for the name in use, at `now`.
fn take_name(s: &mut Speaker, now: Instant) {
    let taken = theirs(&s.entries[0].name.clone(), 1, [192, 168, 1, 9]);
    s.hear(0, &announcement(&taken), peer(PORT), now);
}

#[test]
fn test_the_labels_of_a_packet_are_bounded() {
    covers!("F-SVC-04");
    // 205 questions in a frame stand for 26 000 labels.
    let crafted = compressed(&deep(127), 204, 0, b"");
    assert_eq!(crafted.len(), 1495);
    assert!(read(&crafted).is_none());
    assert_eq!(64 * 16, LABELS_MAX);
    let most = read(&compressed(&deep(64), 15, 0, b"")).expect("just within");
    assert_eq!(most.questions.len(), 16);
    assert!(read(&compressed(&deep(64), 16, 0, b"")).is_none());
    // The names of records and the names they point to count as well.
    assert!(read(&compressed(&deep(127), 0, 3, b"")).is_some());
    assert!(read(&compressed(&deep(127), 0, 4, b"")).is_none());
    // A frame full of known answers, as a busy network has them.
    let full = compressed(b"\x09_podstage\x04_tcp\x05local\0", 0, 70, b"\x04pc 1");
    assert!((1300..=1500).contains(&full.len()), "{}", full.len());
    assert_eq!(read(&full).expect("a real list").answers.len(), 70);
}

/// Reading a packet is all it costs: no record is built for it.
#[test]
fn test_no_packet_has_records_built() {
    covers!("F-SVC-04");
    let (mut s, now) = standing(one_link(), &wanted());
    let taken = probe(&theirs("box", 1, [192, 168, 1, 9]));
    let before = BUILT.get();
    // Questions for the root name, and the last one of them for ours.
    let root = Question {
        name: Name::new(),
        kind: TYPE_ANY,
    };
    let mut last = vec![root; 250];
    last.push(Question {
        name: labels(KIND),
        kind: TYPE_PTR,
    });
    for packet in [compressed(&[0], 200, 0, b""), questions(last)] {
        assert!(read(&packet).is_some());
        s.hear(0, &packet, peer(40000), now);
        s.hear(0, &packet, peer(PORT), now);
    }
    assert_eq!(said(&mut s).len(), 1, "the one that asks for us");
    s.hear(0, &taken, peer(PORT), now);
    s.tick(now);
    assert_eq!(BUILT.get(), before);
}

/// Nine packets use up every name; it is back once they stop.
#[test]
fn test_after_every_name_was_taken_it_starts_over() {
    covers!("F-SVC-04");
    logs::take_thread();
    let (mut s, mut now) = standing(one_link(), &wanted());
    now += STEADY;
    take_name(&mut s, now);
    let mut pauses = Vec::new();
    for _ in 0..8 {
        assert_eq!(s.entries[0].name, "box");
        for _ in 0..TRIES {
            assert!(!s.stands(Record::Podstage));
            take_name(&mut s, now);
        }
        let due = s.due().expect("a new start");
        pauses.push((due - now).as_secs());
        // The first probe of the next round.
        s.tick(due);
        assert_eq!(said(&mut s).len(), 1);
        now = due;
    }
    assert_eq!(pauses, [60, 120, 240, 480, 960, 1920, 3600, 3600]);
    let told = logs::take_thread();
    let told = told.iter().filter(|(level, _)| *level <= log::Level::Info);
    assert_eq!(told.count(), TRIES as usize, "the first round only");
    steps(&mut s, 20);
    assert!(s.stands(Record::Podstage));
    assert_eq!(s.entries[0].name, "box");
}

/// Waiting for the announcement gains a neighbour no further names.
#[test]
fn test_a_repeated_conflict_ends_in_the_pause() {
    covers!("F-SVC-04");
    let (mut s, mut now) = standing(one_link(), &wanted());
    for round in 0.. {
        assert!(round < TRIES, "renamed without end: {}", s.entries[0].name);
        take_name(&mut s, now);
        take_name(&mut s, now);
        if s.due().expect("a probe or a new start") >= now + PAUSE {
            break;
        }
        now = steps(&mut s, 20).last().expect("announcements").0;
        assert!(s.stands(Record::Podstage));
    }
}

/// Probes with the greater records for as long as it takes, and no answer.
#[test]
fn test_who_only_ever_probes_gets_the_name_not_the_silence() {
    covers!("F-SVC-04");
    for (every, name) in [(200, "box #2"), (900, "box")] {
        let start = Instant::now();
        let mut s = on(one_link(), &wanted(), start);
        let greater = probe(&theirs("box", 65535, [192, 168, 1, 255]));
        for i in 0..60 {
            // The first one meets a probe that is out.
            let at = start + Duration::from_millis(260 + every * i);
            while let Some(due) = s.due().filter(|due| *due <= at) {
                s.tick(due);
            }
            s.hear(0, &greater, peer(PORT), at);
        }
        assert!(s.stands(Record::Podstage), "every {every} ms");
        assert_eq!(s.entries[0].name, name, "every {every} ms");
    }
}

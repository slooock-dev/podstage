//! The records of the own responder ([`super::responder`]): what avahi would
//! publish under the same name, and the packets that carry them.
//!
//! The host name of a record set has the IPv4 addresses of the link it is
//! told on and no IPv6 address: the service and the head listen on IPv4,
//! and an IPv6 address is one a client tries first and is refused at.

use podstage_client::mdns::{Name, TYPE_A, TYPE_PTR, TYPE_SRV};
use podstage_core::sys::Link;

use super::avahi::Record;
use super::packet::{Form, Parts, Question, Rr, TYPE_ANY, TYPE_TXT, put_name, write};
use super::{NAME_MAX, head_host, service_host};

/// Addresses told of one link: more would not fit a packet.
const ADDRESSES_MAX: usize = 8;

/// Lifetimes as avahi's, in seconds: short for what names the host.
const TTL: u32 = 4500;
const TTL_HOST: u32 = 120;

/// The list of service types (RFC 6763 9).
const TYPES: &str = "_services._dns-sd._udp.local";

/// The records of a set, as bits.
pub(super) const POINTER: u8 = 1;
pub(super) const LISTED: u8 = 2;
pub(super) const SERVICE: u8 = 4;
pub(super) const TEXT: u8 = 8;
const HOST: u8 = 16;
/// Every record of a set.
pub(super) const ALL: u8 = POINTER | LISTED | SERVICE | TEXT | HOST;

#[cfg(test)]
thread_local! {
    /// Record sets built on this thread: what a packet costs beside its
    /// own reading.
    pub(super) static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The records of `record` as `name` on `port`, told on `link`, each with
/// its bit.
pub(super) fn records(record: Record, name: &str, port: u16, link: &Link) -> Vec<(u8, Rr)> {
    #[cfg(test)]
    BUILT.with(|built| built.set(built.get() + 1));
    let kind = dotted(&format!("{}.local", record.kind()));
    let mut instance = kind.clone();
    instance.insert(0, name.as_bytes().to_vec());
    let host = dotted(&match record {
        Record::Podstage => service_host(name),
        Record::Head => head_host(name),
    });
    let mut service = vec![0, 0, 0, 0];
    service.extend_from_slice(&port.to_be_bytes());
    put_name(&mut service, &host);
    let shared = |name: Name, target: &Name| {
        let mut data = Vec::new();
        put_name(&mut data, target);
        one(name, TYPE_PTR, false, TTL, data)
    };
    let mut out = vec![
        (POINTER, shared(kind.clone(), &instance)),
        (LISTED, shared(dotted(TYPES), &kind)),
        (
            SERVICE,
            one(instance.clone(), TYPE_SRV, true, TTL_HOST, service),
        ),
        (TEXT, one(instance, TYPE_TXT, true, TTL, text(record))),
    ];
    out.extend(link.addresses.iter().take(ADDRESSES_MAX).map(|(a, _)| {
        let data = a.octets().to_vec();
        (HOST, one(host.clone(), TYPE_A, true, TTL_HOST, data))
    }));
    out
}

fn one(name: Name, kind: u16, unique: bool, ttl: u32, data: Vec<u8>) -> Rr {
    Rr {
        name,
        kind,
        unique,
        ttl,
        data,
    }
}

fn dotted(name: &str) -> Name {
    name.split('.').map(|l| l.as_bytes().to_vec()).collect()
}

/// The TXT data: each string after its length; one empty string for none.
fn text(record: Record) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in record.txt() {
        out.push(entry.len() as u8);
        out.extend_from_slice(&entry);
    }
    if out.is_empty() {
        out.push(0);
    }
    out
}

/// What `asked` lacks for a client to reach the service at once.
fn beside(asked: u8) -> u8 {
    let needs = if asked & POINTER != 0 {
        SERVICE | TEXT | HOST
    } else if asked & SERVICE != 0 {
        HOST
    } else {
        0
    };
    needs & !asked
}

/// The records of `records` that `questions` ask for, without those their
/// sender already knows for at least half their lifetime (`known`).
pub(super) fn asked(records: &[(u8, Rr)], questions: &[Question], known: &[Rr]) -> u8 {
    let mut out = 0;
    for bit in [POINTER, LISTED, SERVICE, TEXT, HOST] {
        let of = || records.iter().filter(|(b, _)| *b == bit).map(|(_, rr)| rr);
        let wanted = of().any(|rr| questions.iter().any(|q| q.asks(rr)));
        let knows = |rr: &Rr| known.iter().any(|k| k.ttl >= rr.ttl / 2 && rr.says(k));
        if wanted && !of().all(knows) {
            out |= bit;
        }
    }
    out
}

pub(super) fn answer(
    form: Form,
    questions: Vec<Question>,
    records: &[(u8, Rr)],
    asked: u8,
) -> Vec<u8> {
    let of = |bits: u8| {
        let taken = records.iter().filter(move |(bit, _)| bits & bit != 0);
        taken.map(|(_, rr)| rr).collect()
    };
    let parts = Parts {
        questions,
        answers: of(asked),
        additional: of(beside(asked)),
        ..Parts::default()
    };
    write(form, &parts)
}

/// The name avahi tries after `name`: `name #2`, then `name #3`. Cut to fit
/// a label.
pub(super) fn alternative(name: &str) -> String {
    let counted = name
        .rsplit_once(" #")
        .and_then(|(stem, n)| Some((stem, n.parse::<u32>().ok()?.checked_add(1)?)));
    let (stem, number) = counted.unwrap_or((name, 2));
    let suffix = format!(" #{number}");
    let mut end = stem.len().min(NAME_MAX - suffix.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", &stem[..end])
}

/// The records as the tie-break orders them.
pub(super) fn sorted(records: Vec<&Rr>) -> Vec<(u16, &[u8])> {
    let mut out: Vec<(u16, &[u8])> = records.iter().map(|rr| (rr.kind, &*rr.data)).collect();
    out.sort_unstable();
    out
}

/// Asks for the names `records` claim, and says what would be published.
pub(super) fn probe(records: &[(u8, Rr)]) -> Vec<u8> {
    let claims: Vec<&Rr> = records
        .iter()
        .map(|(_, rr)| rr)
        .filter(|rr| rr.unique)
        .collect();
    let mut questions: Vec<Question> = Vec::new();
    for rr in &claims {
        if !questions.iter().any(|q| q.name == rr.name) {
            questions.push(Question {
                name: rr.name.clone(),
                kind: TYPE_ANY,
            });
        }
    }
    let parts = Parts {
        questions,
        authority: claims,
        ..Parts::default()
    };
    write(Form::Probe, &parts)
}

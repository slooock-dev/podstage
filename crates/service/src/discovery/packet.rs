//! The mDNS packets of the own responder ([`super::responder`]), read and
//! written. Everything received is untrusted: a packet that does not read
//! to its end is dropped whole. What reading it costs is bounded by its
//! length ([`PACKET_MAX`]) and by the labels of its names ([`LABELS_MAX`]).

use podstage_client::mdns::{CLASS_IN, Name, TYPE_PTR, TYPE_SRV, read_name, read_u16, same};

pub(super) const TYPE_TXT: u16 = 16;
/// Asks for every type of a name.
pub(super) const TYPE_ANY: u16 = 255;
const CLASS_ANY: u16 = 255;

/// The top bit of a class. In an answer: what is known of this name and
/// type is replaced. In a question: answer me alone.
const TOP: u16 = 0x8000;

/// A response that is authoritative.
const RESPONSE: u16 = 0x8400;
/// The opcode and the response code; mDNS has zero in both.
const CODES: u16 = 0x780f;

/// The longest packet read: what an Ethernet frame holds, and a query is
/// never longer (RFC 6762 17).
pub(super) const PACKET_MAX: usize = 1500;

/// Labels read in one packet; one with more is dropped. A full list of known
/// answers has a few hundred. Each label is an allocation, and a pointer of
/// two bytes stands for up to 127 of them: without the bound one packet
/// costs 26 000, and the service has one thread for everything.
pub(super) const LABELS_MAX: usize = 1024;

/// The longest lifetime told to a resolver that is no mDNS one (RFC 6762
/// 6.7), in seconds.
const LEGACY_TTL: u32 = 10;

/// The octets of an SRV record before its target: priority, weight, port.
const SRV_HEAD: usize = 6;

/// A record. A name inside `data` is written out, never compressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rr {
    pub(super) name: Name,
    pub(super) kind: u16,
    /// This host alone answers for the name and type.
    pub(super) unique: bool,
    pub(super) ttl: u32,
    pub(super) data: Vec<u8>,
}

impl Rr {
    /// The same name and type.
    pub(super) fn matches(&self, other: &Rr) -> bool {
        self.kind == other.kind && same(&self.name, &other.name)
    }

    /// The same record, whatever its lifetime.
    pub(super) fn says(&self, other: &Rr) -> bool {
        let exact = match self.kind {
            TYPE_PTR => 0,
            TYPE_SRV => SRV_HEAD,
            _ => return self.matches(other) && self.data == other.data,
        };
        let (Some((head, name)), Some((head2, name2))) = (
            self.data.split_at_checked(exact),
            other.data.split_at_checked(exact),
        ) else {
            return false;
        };
        self.matches(other) && head == head2 && name.eq_ignore_ascii_case(name2)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Question {
    pub(super) name: Name,
    pub(super) kind: u16,
}

impl Question {
    pub(super) fn asks(&self, rr: &Rr) -> bool {
        (self.kind == rr.kind || self.kind == TYPE_ANY) && same(&self.name, &rr.name)
    }
}

#[derive(Debug, Default)]
pub(super) struct Message {
    pub(super) id: u16,
    pub(super) response: bool,
    pub(super) questions: Vec<Question>,
    pub(super) answers: Vec<Rr>,
    /// In a query: what its sender is about to publish (RFC 6762 8.2).
    pub(super) authority: Vec<Rr>,
    pub(super) additional: Vec<Rr>,
}

/// The records and questions of the class `IN` in `packet`; None when it is
/// no mDNS packet, is cut or is malformed.
pub(super) fn read(packet: &[u8]) -> Option<Message> {
    let flags = read_u16(packet, 2)?;
    if flags & CODES != 0 || packet.len() > PACKET_MAX {
        return None;
    }
    let mut message = Message {
        id: read_u16(packet, 0)?,
        response: flags & 0x8000 != 0,
        ..Message::default()
    };
    let mut at = 12;
    let mut labels = 0;
    for _ in 0..read_u16(packet, 4)? {
        let (name, end) = counted_name(packet, at, &mut labels)?;
        let kind = read_u16(packet, end)?;
        let class = read_u16(packet, end + 2)? & !TOP;
        at = end + 4;
        if class == CLASS_IN || class == CLASS_ANY {
            message.questions.push(Question { name, kind });
        }
    }
    let sections = [
        (6, &mut message.answers),
        (8, &mut message.authority),
        (10, &mut message.additional),
    ];
    for (count, section) in sections {
        for _ in 0..read_u16(packet, count)? {
            let (rr, end) = read_record(packet, at, &mut labels)?;
            at = end;
            section.extend(rr);
        }
    }
    Some(message)
}

/// The name at `at` as [`read_name`] gives it; None past [`LABELS_MAX`]
/// labels in all.
fn counted_name(packet: &[u8], at: usize, labels: &mut usize) -> Option<(Name, usize)> {
    let read = read_name(packet, at)?;
    *labels += read.0.len();
    (*labels <= LABELS_MAX).then_some(read)
}

/// The record at `at`, None for one of another class, and the offset after
/// it.
fn read_record(packet: &[u8], at: usize, labels: &mut usize) -> Option<(Option<Rr>, usize)> {
    let (name, fixed) = counted_name(packet, at, labels)?;
    let kind = read_u16(packet, fixed)?;
    let class = read_u16(packet, fixed + 2)?;
    let ttl = packet.get(fixed + 4..fixed + 8)?.try_into().ok()?;
    let data = fixed + 10;
    let end = data + usize::from(read_u16(packet, fixed + 8)?);
    let bytes = packet.get(data..end)?;
    if class & !TOP != CLASS_IN {
        return Some((None, end));
    }
    let head = match kind {
        TYPE_PTR => Some(0),
        TYPE_SRV => Some(SRV_HEAD),
        _ => None,
    };
    let data = match head {
        None => bytes.to_vec(),
        Some(head) => {
            let mut out = bytes.get(..head)?.to_vec();
            let (target, after) = counted_name(packet, data + head, labels)?;
            if after > end {
                return None;
            }
            put_name(&mut out, &target);
            out
        }
    };
    let rr = Rr {
        name,
        kind,
        unique: class & TOP != 0,
        ttl: u32::from_be_bytes(ttl),
        data,
    };
    Some((Some(rr), end))
}

/// What a written packet is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    /// A probe: questions, and what is about to be published.
    Probe,
    /// An answer or announcement to the group.
    Group,
    /// The same with a lifetime of zero: the records are withdrawn.
    Goodbye,
    /// An answer to one resolver that is no mDNS one: its query's id, no
    /// replace bit, a short lifetime (RFC 6762 6.7).
    Legacy(u16),
}

#[derive(Default)]
pub(super) struct Parts<'a> {
    pub(super) questions: Vec<Question>,
    pub(super) answers: Vec<&'a Rr>,
    pub(super) authority: Vec<&'a Rr>,
    pub(super) additional: Vec<&'a Rr>,
}

pub(super) fn write(form: Form, parts: &Parts) -> Vec<u8> {
    let (id, flags) = match form {
        Form::Probe => (0, 0),
        Form::Group | Form::Goodbye => (0, RESPONSE),
        Form::Legacy(id) => (id, RESPONSE),
    };
    let sections = [&parts.answers, &parts.authority, &parts.additional];
    let mut out = Vec::with_capacity(512);
    put_u16(&mut out, id);
    put_u16(&mut out, flags);
    put_u16(&mut out, parts.questions.len() as u16);
    for section in sections {
        put_u16(&mut out, section.len() as u16);
    }
    for question in &parts.questions {
        put_name(&mut out, &question.name);
        put_u16(&mut out, question.kind);
        put_u16(&mut out, CLASS_IN);
    }
    for rr in sections.into_iter().flatten() {
        let (replaces, ttl) = match form {
            Form::Probe => (false, rr.ttl),
            Form::Group => (rr.unique, rr.ttl),
            Form::Goodbye => (rr.unique, 0),
            Form::Legacy(_) => (false, rr.ttl.min(LEGACY_TTL)),
        };
        put_name(&mut out, &rr.name);
        put_u16(&mut out, rr.kind);
        put_u16(&mut out, CLASS_IN | if replaces { TOP } else { 0 });
        out.extend_from_slice(&ttl.to_be_bytes());
        put_u16(&mut out, rr.data.len() as u16);
        out.extend_from_slice(&rr.data);
    }
    out
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

/// `name` written out. Its labels are of at most 63 bytes: they come from
/// [`read_name`] or a service name of this host.
pub(super) fn put_name(out: &mut Vec<u8>, name: &Name) {
    for label in name {
        out.push(label.len() as u8);
        out.extend_from_slice(label);
    }
    out.push(0);
}

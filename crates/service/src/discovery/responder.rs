//! What the own responder says and when (RFC 6762, over IPv4): the records
//! avahi would publish for the service and for Moonlight, answered while
//! avahi does not run. Time and packets are parameters and nothing is sent
//! here: [`super::own`] has the sockets.
//!
//! Each record set (an [`Entry`]) is probed, announced and then answered
//! for, on every link at once. What holds, and what breaks without it:
//! - A name somebody else answers for is never used: three probes before the
//!   first announcement, avahi's next name (`name #2`) on a conflict, at
//!   most [`TRIES`] names. Then it starts over after a pause ([`PAUSE`]):
//!   nine forged packets would else silence the host for good. Of two hosts
//!   that probe one name at a time the one with the lesser records waits.
//!   What this machine itself says on another link is no conflict, whoever
//!   on it says so.
//! - Only a packet from the link's own subnet is read, and only a question
//!   for a name of ours is answered, with the same few records. The group
//!   hears one answer a second and link for each record set; a resolver
//!   outside mDNS gets its own, [`LEGACY_MAX`] packets a second and link
//!   together, to one question only. So a forged sender gains nothing.
//! - A response is never answered.
//! - The records are built when the name or the links change, never for a
//!   packet.

use std::net::SocketAddrV4;
use std::time::Duration;

use podstage_client::mdns::{Name, same};
use podstage_core::sys::Link;
use tokio::time::Instant;

use super::TRIES;
use super::avahi::Record;
use super::packet::{Form, Message, Parts, Question, Rr, read, write};
use super::records::{
    ALL, LISTED, POINTER, SERVICE, TEXT, alternative, answer, asked, probe, records, sorted,
};

/// Probes before a name is used, and the wait after each.
const PROBES: u8 = 3;
const PROBE_WAIT: Duration = Duration::from_millis(250);
/// The longest random wait before the first probe: hosts that start
/// together do not probe together.
const PROBE_JITTER: Duration = Duration::from_millis(250);
/// The wait of a host whose records lost against another probing one.
const LOST_WAIT: Duration = Duration::from_secs(1);
/// Lost probes in a row that count as a name taken: an honest winner
/// answers for the name by then.
const LOSSES: u32 = 3;
/// The pause after every name tried was taken, doubled each time up to
/// [`PAUSE_MAX`].
const PAUSE: Duration = Duration::from_secs(60);
const PAUSE_MAX: Duration = Duration::from_secs(3600);
/// How long a name stands before the names found taken are forgotten.
/// Sooner, a neighbour who repeats a conflict would have it renamed without
/// end.
const STEADY: Duration = Duration::from_secs(300);
/// The least time between two answers to the group, for one record set on
/// one link.
const ANSWER_GAP: Duration = Duration::from_secs(1);
/// The same for an answer to a probe, whose sender waits no longer.
const DEFENCE_GAP: Duration = Duration::from_millis(250);
/// Packets a second and link to resolvers outside mDNS.
pub(super) const LEGACY_MAX: u32 = 20;

/// A packet to send.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Datagram {
    pub(super) link: usize,
    pub(super) to: SocketAddrV4,
    pub(super) packet: Vec<u8>,
}

/// A record set as wanted: which, its first name, its port.
pub(super) type Wanted = (Record, String, u16);

/// A count that starts anew each second.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Window {
    since: Option<Instant>,
    count: u32,
}

impl Window {
    /// Counts one more; the end of the second once it is past `max`.
    pub(super) fn full(&mut self, max: u32, now: Instant) -> Option<Instant> {
        let second = Duration::from_secs(1);
        let since = match self.since {
            Some(since) if now < since + second => since,
            _ => {
                self.count = 0;
                *self.since.insert(now)
            }
        };
        self.count = self.count.saturating_add(1);
        (self.count > max).then_some(since + second)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// So many probes went out.
    Probing(u8),
    /// Announced once, answered for; the second announcement follows.
    Announced,
    Standing,
    /// Every name tried is taken; it starts over after a pause.
    GivenUp,
}

/// What a record set told the group on one link.
#[derive(Debug, Default, Clone)]
struct Told {
    /// The records asked for since, and when they are told.
    asked: u8,
    due: Option<Instant>,
    last: Option<Instant>,
}

struct Entry {
    record: Record,
    base: String,
    /// The name in use.
    name: String,
    port: u16,
    /// Names found taken, and pauses made, since it last stood for
    /// [`STEADY`].
    tries: u32,
    pauses: u32,
    /// Probes in a row that lost a tie-break.
    lost: u32,
    /// When it was last announced anew.
    stood: Option<Instant>,
    phase: Phase,
    /// When the phase goes on.
    next: Option<Instant>,
    /// By link.
    told: Vec<Told>,
    /// The records by link, and what they claim for this host alone on any
    /// of them.
    records: Vec<Vec<(u8, Rr)>>,
    claims: Vec<Rr>,
}

impl Entry {
    fn new((record, base, port): &Wanted) -> Entry {
        Entry {
            record: *record,
            base: base.clone(),
            name: base.clone(),
            port: *port,
            tries: 0,
            pauses: 0,
            lost: 0,
            stood: None,
            phase: Phase::Probing(0),
            next: None,
            told: Vec::new(),
            records: Vec::new(),
            claims: Vec::new(),
        }
    }

    fn speaks(&self) -> bool {
        matches!(self.phase, Phase::Announced | Phase::Standing)
    }

    /// Starts to probe its name at `at`, as it is.
    fn probe(&mut self, at: Instant) {
        self.phase = Phase::Probing(0);
        self.next = Some(at);
        self.told = vec![Told::default(); self.records.len()];
    }

    /// Starts to probe `name` on `links` at `at`.
    fn claim(&mut self, name: String, links: &[Link], at: Instant) {
        self.name = name;
        self.lost = 0;
        let of = |link| records(self.record, &self.name, self.port, link);
        self.records = links.iter().map(of).collect();
        self.claims.clear();
        for (_, rr) in self.records.iter().flatten() {
            if rr.unique && !self.claims.contains(rr) {
                self.claims.push(rr.clone());
            }
        }
        self.probe(at);
    }

    /// The name is somebody else's: the next one, or a pause once [`TRIES`]
    /// were. One pause is told in the log, those after it are not.
    fn taken(&mut self, links: &[Link], now: Instant) {
        let level = match self.pauses {
            0 => log::Level::Info,
            _ => log::Level::Debug,
        };
        self.tries += 1;
        if self.tries >= TRIES {
            let pause = PAUSE * 2u32.pow(self.pauses.min(6));
            log::log!(
                level,
                "no mDNS record for {} for now, {TRIES} names are taken on the LAN",
                self.base
            );
            self.pauses += 1;
            self.phase = Phase::GivenUp;
            self.next = Some(now + pause.min(PAUSE_MAX));
            return;
        }
        let next = alternative(&self.name);
        log::log!(
            level,
            "mDNS name {} is taken on the LAN, trying {next}",
            self.name
        );
        self.claim(next, links, now);
    }
}

/// A random wait of at most `most`; `most` without randomness.
pub(super) fn jitter(most: Duration) -> Duration {
    let mut byte = [255];
    if let Err(e) = getrandom::fill(&mut byte) {
        log::debug!("no random wait for mDNS: {e}");
    }
    most * u32::from(byte[0]) / 255
}

/// The record sets on the links.
pub(super) struct Speaker {
    /// Where the group listens; its port is the one mDNS is spoken from.
    group: SocketAddrV4,
    links: Vec<Link>,
    entries: Vec<Entry>,
    /// Answers to resolvers outside mDNS, by link.
    legacy: Vec<Window>,
    out: Vec<Datagram>,
}

impl Speaker {
    pub(super) fn new(group: SocketAddrV4) -> Speaker {
        Speaker {
            group,
            links: Vec::new(),
            entries: Vec::new(),
            legacy: Vec::new(),
            out: Vec::new(),
        }
    }

    /// The packets to send since the last call.
    pub(super) fn drain(&mut self) -> Vec<Datagram> {
        std::mem::take(&mut self.out)
    }

    /// `record` is answered for.
    pub(super) fn stands(&self, record: Record) -> bool {
        let speaks = |e: &Entry| e.record == record && e.speaks();
        !self.links.is_empty() && self.entries.iter().any(speaks)
    }

    /// Withdraws every record set that is not in `wanted` as it is: a
    /// goodbye for what was announced. Not for its host name, which may be
    /// this machine's own, told by another responder too, nor for the list
    /// of types, which other hosts share.
    pub(super) fn withdraw(&mut self, wanted: &[Wanted]) {
        let stays = |e: &Entry| {
            let like = |(r, b, p): &Wanted| *r == e.record && *b == e.base && *p == e.port;
            wanted.iter().any(like)
        };
        let entries = std::mem::take(&mut self.entries);
        let (kept, gone): (Vec<_>, Vec<_>) = entries.into_iter().partition(stays);
        self.entries = kept;
        for entry in gone.iter().filter(|e| e.speaks()) {
            for (at, records) in entry.records.iter().enumerate() {
                let ends = POINTER | SERVICE | TEXT;
                let taken = records.iter().filter(|(bit, _)| ends & bit != 0);
                let parts = Parts {
                    answers: taken.map(|(_, rr)| rr).collect(),
                    ..Parts::default()
                };
                self.tell(at, write(Form::Goodbye, &parts));
            }
        }
    }

    /// Takes `links` when they changed (everything is probed anew under its
    /// name), and the record sets of `wanted` that are missing; one that was
    /// given up starts over.
    pub(super) fn take(&mut self, wanted: &[Wanted], links: Option<Vec<Link>>, now: Instant) {
        let start = now + jitter(PROBE_JITTER);
        self.entries.retain(|e| e.phase != Phase::GivenUp);
        if let Some(links) = links {
            self.legacy = vec![Window::default(); links.len()];
            self.links = links;
            for entry in &mut self.entries {
                entry.claim(entry.name.clone(), &self.links, start);
            }
        }
        for one in wanted {
            if self.entries.iter().any(|e| e.record == one.0) {
                continue;
            }
            let mut entry = Entry::new(one);
            entry.claim(one.1.clone(), &self.links, start);
            self.entries.push(entry);
        }
    }

    /// When [`Speaker::tick`] has something to do.
    pub(super) fn due(&self) -> Option<Instant> {
        if self.links.is_empty() {
            return None;
        }
        let of = |e: &Entry| e.told.iter().filter_map(|t| t.due).chain(e.next).min();
        self.entries.iter().filter_map(of).min()
    }

    /// Says what is due.
    pub(super) fn tick(&mut self, now: Instant) {
        if self.links.is_empty() {
            return;
        }
        for i in 0..self.entries.len() {
            if self.entries[i].next.is_some_and(|next| next <= now) {
                self.step(i, now);
            }
            for at in 0..self.links.len() {
                let told = &mut self.entries[i].told[at];
                if told.due.is_some_and(|due| due <= now) {
                    let asked = told.asked;
                    *told = Told {
                        last: Some(now),
                        ..Told::default()
                    };
                    let records = &self.entries[i].records[at];
                    self.tell(at, answer(Form::Group, Vec::new(), records, asked));
                }
            }
        }
    }

    fn tell(&mut self, link: usize, packet: Vec<u8>) {
        self.out.push(Datagram {
            link,
            to: self.group,
            packet,
        });
    }

    /// The next probe or announcement of entry `i`, on every link, or its
    /// new start after a pause.
    fn step(&mut self, i: usize, now: Instant) {
        let entry = &mut self.entries[i];
        if entry.phase == Phase::GivenUp {
            entry.tries = 0;
            entry.claim(entry.base.clone(), &self.links, now);
        }
        match entry.phase {
            Phase::Probing(sent) if sent < PROBES => {
                entry.phase = Phase::Probing(sent + 1);
                entry.next = Some(now + PROBE_WAIT);
                for at in 0..self.links.len() {
                    let packet = probe(&self.entries[i].records[at]);
                    self.tell(at, packet);
                }
                return;
            }
            Phase::Probing(_) => {
                entry.phase = Phase::Announced;
                entry.next = Some(now + ANSWER_GAP);
                entry.stood = Some(now);
                entry.lost = 0;
            }
            _ => {
                entry.phase = Phase::Standing;
                entry.next = None;
            }
        }
        for at in 0..self.links.len() {
            self.entries[i].told[at].last = Some(now);
            let records = &self.entries[i].records[at];
            self.tell(at, answer(Form::Group, Vec::new(), records, ALL));
        }
    }

    /// Takes a packet that arrived on link `at`.
    pub(super) fn hear(&mut self, at: usize, packet: &[u8], from: SocketAddrV4, now: Instant) {
        if !self.links.get(at).is_some_and(|l| l.holds(*from.ip())) {
            return;
        }
        let Some(message) = read(packet) else {
            return;
        };
        let of_mdns = from.port() == self.group.port();
        match (message.response, of_mdns) {
            (true, true) => self.compare(&message, now),
            (true, false) => {}
            (false, true) => {
                self.yield_to(at, &message, now);
                self.schedule(at, &message, now);
            }
            (false, false) => self.direct(at, &message, from, now),
        }
    }

    /// Looks for a name of ours in somebody's answer: while it is probed the
    /// next name is tried, later it is probed again.
    fn compare(&mut self, message: &Message, now: Instant) {
        for entry in &mut self.entries {
            let claims = &entry.claims;
            let against = |rr: &Rr| {
                rr.ttl > 0
                    && claims.iter().any(|own| own.matches(rr))
                    && !claims.iter().any(|own| own.says(rr))
            };
            let mut said = message.answers.iter().chain(&message.additional);
            if !said.any(against) {
                continue;
            }
            match entry.phase {
                Phase::GivenUp => {}
                Phase::Announced | Phase::Standing => {
                    if entry.stood.is_some_and(|stood| now >= stood + STEADY) {
                        (entry.tries, entry.pauses) = (0, 0);
                    }
                    log::debug!("mDNS name {} is probed again", entry.name);
                    entry.probe(now);
                }
                Phase::Probing(_) => entry.taken(&self.links, now),
            }
        }
    }

    /// Waits when somebody probes a name of ours at the same time with the
    /// greater records (RFC 6762 8.2): the next probe meets their answer.
    /// Who wins [`LOSSES`] times and never answers has the name too. Only a
    /// probe that is out can lose: the winner's own three would else count
    /// as three, and one every second would hold the next one back forever.
    fn yield_to(&mut self, at: usize, message: &Message, now: Instant) {
        if message.authority.is_empty() {
            return;
        }
        for entry in &mut self.entries {
            if !matches!(entry.phase, Phase::Probing(1..)) {
                continue;
            }
            let here = || entry.records[at].iter().map(|(_, rr)| rr);
            let mut names: Vec<&Name> = here().filter(|rr| rr.unique).map(|rr| &rr.name).collect();
            names.dedup();
            let loses = names.into_iter().any(|name| {
                let named = |rr: &&Rr| same(&rr.name, name);
                let theirs: Vec<&Rr> = message.authority.iter().filter(named).collect();
                let foreign = |t: &&Rr| !entry.claims.iter().any(|own| own.says(t));
                theirs.iter().any(foreign)
                    && sorted(theirs) > sorted(here().filter(named).collect())
            });
            if !loses {
                continue;
            }
            entry.lost += 1;
            if entry.lost >= LOSSES {
                entry.taken(&self.links, now);
            } else {
                entry.probe(now + LOST_WAIT);
            }
        }
    }

    /// Notes what a query of the group asks for, to be told once the gap to
    /// the last answer is over.
    fn schedule(&mut self, at: usize, message: &Message, now: Instant) {
        let defends = !message.authority.is_empty();
        for entry in self.entries.iter_mut().filter(|e| e.speaks()) {
            let asked = asked(&entry.records[at], &message.questions, &message.answers);
            if asked == 0 {
                continue;
            }
            // Other hosts answer for a shared record too: not all at once.
            let wait = if !defends && asked & (POINTER | LISTED) != 0 {
                Duration::from_millis(20) + jitter(Duration::from_millis(100))
            } else {
                Duration::ZERO
            };
            let gap = if defends { DEFENCE_GAP } else { ANSWER_GAP };
            let told = &mut entry.told[at];
            let free = told.last.map_or(now, |last| last + gap);
            let due = free.max(now + wait);
            told.asked |= asked;
            told.due = Some(told.due.map_or(due, |before| before.min(due)));
        }
    }

    /// Answers a resolver outside mDNS (the podstage client's own search
    /// among them): its first question for a name of ours, to it alone.
    fn direct(&mut self, at: usize, message: &Message, from: SocketAddrV4, now: Instant) {
        let speaking = self.entries.iter().filter(|e| e.speaks());
        let sets: Vec<&[(u8, Rr)]> = speaking.map(|e| e.records[at].as_slice()).collect();
        let ours = |q: &&Question| sets.iter().copied().flatten().any(|(_, rr)| q.asks(rr));
        let Some(question) = message.questions.iter().find(ours) else {
            return;
        };
        for records in sets {
            let asked = asked(records, std::slice::from_ref(question), &[]);
            if asked == 0 {
                continue;
            }
            if self.legacy[at].full(LEGACY_MAX, now).is_some() {
                return;
            }
            let form = Form::Legacy(message.id);
            self.out.push(Datagram {
                link: at,
                to: from,
                packet: answer(form, vec![question.clone()], records, asked),
            });
        }
    }
}

#[cfg(test)]
mod tests;

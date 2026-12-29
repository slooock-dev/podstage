//! The local web session: the tickets, the sessions they are traded for,
//! and the owner of a peer's socket.
//!
//! A ticket is issued over the unix socket only (`auth.local_ticket`, a
//! socket route) or in process ([`open_url`], the tray). The browser trades
//! it on loopback (`GET /local?t=<ticket>`) for a new session value in the
//! cookie `podstage_local`. Who counts as local with that cookie is
//! `guards::local_rule`; [`Tickets::trade`] applies the same rule's parts
//! besides the cookie.
//!
//! Tickets and sessions live in this process's memory only: nothing is
//! written, a restart ends every session, and a session ends at the latest
//! [`SESSION_MAX_AGE`] after its trade, on either clock. Both are 32 bytes from the
//! system's random source, handed out as 64 hex digits, compared in
//! constant time, and never logged: [`Ticket`] and [`LocalSession`] print
//! as `(..)`.

use std::collections::VecDeque;
use std::fmt;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use hyper::HeaderMap;
use podstage_core::error::{Error, Result};
use podstage_core::run::Ctx;
use podstage_proto::api::WebPage;
use podstage_proto::api::limits::{LOCAL_SESSIONS_MAX, LOCAL_TICKET_S, LOCAL_TICKETS_MAX};
use podstage_proto::{Code, Sid};
use subtle::ConstantTimeEq;

use crate::guards::{self, Authority, Peer};
use crate::routes::Refusal;
use crate::server::Shared;

/// The cookie a local web session lives in.
pub const LOCAL_COOKIE: &str = "podstage_local";

const SECRET_BYTES: usize = 32;
const TICKET_TTL: Duration = Duration::from_secs(LOCAL_TICKET_S);
const TICKETS_MAX: usize = LOCAL_TICKETS_MAX as usize;
const SESSIONS_MAX: usize = LOCAL_SESSIONS_MAX as usize;

/// How long a local session lives at most, on the context's monotonic
/// clock and on its wall clock: the monotonic one stands while the machine
/// sleeps, so alone it would keep a session of a laptop that slept through
/// the day alive, silently; the wall clock alone could be set back. The
/// service's own bound, not a contract limit: with the tray's
/// login start the service runs for the whole desktop session, and a
/// cookie value that leaked (the cookie is scoped by host, not by port)
/// would stay valid for as long. The next `podstage open` or tray Open
/// trades a new ticket.
pub const SESSION_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

type Secret = [u8; SECRET_BYTES];

/// A ticket as issued: its text for the URL, valid for `LOCAL_TICKET_S`.
pub struct Ticket {
    text: String,
}

impl Ticket {
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Ticket(..)")
    }
}

/// A session a trade made: the cookie value, and the page its ticket named.
pub struct LocalSession {
    value: String,
    pub page: Option<WebPage>,
    /// The sandbox whose tab the page opens on, for a tray link.
    pub sandbox: Option<Sid>,
}

impl LocalSession {
    /// `Set-Cookie`: HttpOnly (no script reads it), SameSite=Strict (no
    /// other site's request carries it), Path=/, no expiry (the browser
    /// drops it when it closes; the service forgets it when it ends). No
    /// `Secure`: the address is plain http on loopback.
    pub fn cookie(&self) -> String {
        format!(
            "{LOCAL_COOKIE}={}; HttpOnly; SameSite=Strict; Path=/",
            self.value
        )
    }

    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for LocalSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalSession")
            .field("value", &"..")
            .field("page", &self.page)
            .finish()
    }
}

struct Open {
    secret: Secret,
    issued: Instant,
    page: Option<WebPage>,
    sandbox: Option<Sid>,
}

/// A live session: its value and when its ticket was traded, on both
/// clocks of the context.
struct Live {
    secret: Secret,
    traded: Instant,
    traded_wall: SystemTime,
}

impl Live {
    /// Traded less than [`SESSION_MAX_AGE`] ago on both clocks. A wall
    /// clock set back counts as no time passed: the monotonic bound holds.
    fn fresh(&self, now: Instant, wall: SystemTime) -> bool {
        let wall_age = wall.duration_since(self.traded_wall).unwrap_or_default();
        now.saturating_duration_since(self.traded) < SESSION_MAX_AGE && wall_age < SESSION_MAX_AGE
    }
}

#[derive(Default)]
struct Inner {
    tickets: VecDeque<Open>,
    sessions: VecDeque<Live>,
}

/// The open tickets and the live sessions of this process.
#[derive(Default)]
pub struct Tickets {
    inner: Mutex<Inner>,
}

impl Tickets {
    pub fn new() -> Tickets {
        Tickets::default()
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new ticket naming `page`. Tickets older than `LOCAL_TICKET_S` on
    /// the context's monotonic clock are dropped first; past
    /// `LOCAL_TICKETS_MAX` open ones the oldest leaves.
    pub fn issue(&self, ctx: &Ctx, page: Option<WebPage>) -> Result<Ticket> {
        self.issue_on(ctx, page, None)
    }

    /// [`Tickets::issue`] for a link to one sandbox's tab of `page`.
    fn issue_on(&self, ctx: &Ctx, page: Option<WebPage>, sandbox: Option<Sid>) -> Result<Ticket> {
        let secret = random()?;
        let now = ctx.clock.monotonic();
        let mut inner = self.inner();
        prune(&mut inner.tickets, now);
        while inner.tickets.len() >= TICKETS_MAX {
            inner.tickets.pop_front();
        }
        inner.tickets.push_back(Open {
            secret,
            issued: now,
            page,
            sandbox,
        });
        Ok(Ticket { text: hex(&secret) })
    }

    /// Trades `ticket` for a new session. The request must be one that
    /// `guards::local_rule` would take as local but for the cookie: a
    /// loopback peer and arrival address, a peer socket of `own_uid`, a
    /// loopback Host and an Origin, if sent, equal to it. Those are judged
    /// before the ticket is looked at, so a caller that is not local
    /// learns nothing of the open tickets and spends none. A ticket that
    /// matches is spent; one that is unknown, used or older than
    /// `LOCAL_TICKET_S` is refused the same way. A cookie the request
    /// carried is never adopted: the session is always a new value.
    pub fn trade(
        &self,
        ctx: &Ctx,
        ticket: &str,
        peer: Option<&Peer>,
        own_uid: u32,
        headers: &HeaderMap,
        host: &Authority,
    ) -> std::result::Result<LocalSession, Refusal> {
        let refused = || Refusal::new(Code::Unauthorized, "no local session");
        let peer = peer.ok_or_else(refused)?;
        if !guards::local_peer(peer, own_uid) {
            return Err(refused());
        }
        guards::local_request(headers, host, false).map_err(|_| refused())?;
        let presented = unhex(ticket);
        let now = ctx.clock.monotonic();
        let value = random().map_err(Refusal::from)?;
        let mut inner = self.inner();
        prune(&mut inner.tickets, now);
        let mut hit = None;
        for (i, open) in inner.tickets.iter().enumerate() {
            let same = presented
                .as_ref()
                .is_some_and(|p| bool::from(p.ct_eq(&open.secret)));
            if same {
                hit = Some(i);
            }
        }
        let open = hit
            .and_then(|i| inner.tickets.remove(i))
            .ok_or_else(refused)?;
        let wall = ctx.clock.now();
        inner.sessions.retain(|s| s.fresh(now, wall));
        while inner.sessions.len() >= SESSIONS_MAX {
            inner.sessions.pop_front();
        }
        inner.sessions.push_back(Live {
            secret: value,
            traded: now,
            traded_wall: wall,
        });
        Ok(LocalSession {
            value: hex(&value),
            page: open.page,
            sandbox: open.sandbox,
        })
    }

    /// Whether any of `values` (the `podstage_local` cookies of a request)
    /// is a live session: one traded less than [`SESSION_MAX_AGE`] ago on
    /// the context's monotonic clock and on its wall clock. Older ones are
    /// dropped first. Every stored session is compared with every value in
    /// constant time.
    pub fn live<'a>(&self, ctx: &Ctx, values: impl IntoIterator<Item = &'a str>) -> bool {
        let presented: Vec<Secret> = values.into_iter().filter_map(unhex).collect();
        let now = ctx.clock.monotonic();
        let wall = ctx.clock.now();
        let mut inner = self.inner();
        inner.sessions.retain(|s| s.fresh(now, wall));
        let mut any = 0u8;
        for value in &presented {
            for session in &inner.sessions {
                any |= value.ct_eq(&session.secret).unwrap_u8();
            }
        }
        any == 1
    }

    /// How many sessions are live; for tests and the log.
    pub fn sessions(&self) -> usize {
        self.inner().sessions.len()
    }
}

fn prune(tickets: &mut VecDeque<Open>, now: Instant) {
    tickets.retain(|t| now.saturating_duration_since(t.issued) < TICKET_TTL);
}

fn random() -> Result<Secret> {
    let mut bytes = [0u8; SECRET_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("the system random source failed: {e}"),
        )
    })?;
    Ok(bytes)
}

fn hex(bytes: &Secret) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(SECRET_BYTES * 2);
    for b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0xf)]));
    }
    out
}

fn unhex(text: &str) -> Option<Secret> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let bytes = text.as_bytes();
    if bytes.len() != SECRET_BYTES * 2 {
        return None;
    }
    let mut out = [0u8; SECRET_BYTES];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = (digit(bytes[2 * i])? << 4) | digit(bytes[2 * i + 1])?;
    }
    Some(out)
}

/// The address `podstage open` and the tray open: the ticket on the
/// loopback listener at `port`.
pub fn url(port: u16, ticket: &Ticket) -> String {
    format!("http://127.0.0.1:{port}/local?t={}", ticket.as_str())
}

/// A new ticket and the address that trades it, for the tray in process
/// and for `auth.local_ticket`. `not_found` while the loopback listener is
/// not bound (its bind failed): no address would answer.
pub fn open_url(shared: &Shared, page: Option<WebPage>) -> Result<(Ticket, String)> {
    open_url_on(shared, page, None)
}

/// [`open_url`] with the tab of `sandbox` selected. The sandbox stays in
/// this process: no route of the contract carries it.
pub(crate) fn open_url_on(
    shared: &Shared,
    page: Option<WebPage>,
    sandbox: Option<Sid>,
) -> Result<(Ticket, String)> {
    let port = shared.tcp_addr().map(|a| a.port()).ok_or_else(|| {
        Error::new(
            Code::NotFound,
            "the service has no TCP listener, so no address to open",
        )
    })?;
    let ticket = shared.local.issue_on(&shared.ctx, page, sandbox)?;
    let url = url(port, &ticket);
    Ok((ticket, url))
}

/// Who owns the socket at the far end of a connection: `(peer, local)`
/// are the connection's two addresses as this side sees them. None when
/// the owner cannot be read. A test passes a fake.
pub type OwnerLookup = Arc<dyn Fn(SocketAddr, SocketAddr) -> Option<u32> + Send + Sync>;

/// The owner from `<proc>/net/tcp` and `tcp6`: the uid of the socket whose
/// own address is `peer` and whose far address is `local`, in a state that
/// still has an owner (not TIME_WAIT, not LISTEN). No such socket, one that
/// cannot be read, or two with different owners: None. The tables are those
/// of this process's network namespace, which is the loopback the
/// connection came over.
pub fn proc_owner(proc_root: PathBuf) -> OwnerLookup {
    Arc::new(move |peer, local| {
        let mut owners = Vec::new();
        for name in ["net/tcp", "net/tcp6"] {
            let Ok(text) = fs::read_to_string(proc_root.join(name)) else {
                continue;
            };
            owners.extend(owners_in(&text, peer, local));
        }
        owners.dedup();
        match owners.as_slice() {
            [uid] => Some(*uid),
            _ => None,
        }
    })
}

/// The uids of the sockets in one `/proc/net/tcp{,6}` table with own
/// address `peer` and far address `local`, compared as canonical addresses
/// (an IPv4-mapped IPv6 address is its IPv4 address).
fn owners_in(text: &str, peer: SocketAddr, local: SocketAddr) -> Vec<u32> {
    let want = (canonical(peer), canonical(local));
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (Some(own), Some(far), Some(state), Some(uid)) =
            (words.get(1), words.get(2), words.get(3), words.get(7))
        else {
            continue;
        };
        // 06 TIME_WAIT has no owner left; 0A LISTEN is no connection.
        if matches!(*state, "06" | "0A") {
            continue;
        }
        let (Some(own), Some(far), Ok(uid)) = (sock_addr(own), sock_addr(far), uid.parse()) else {
            continue;
        };
        if (own, far) == want && !out.contains(&uid) {
            out.push(uid);
        }
    }
    out
}

/// An address of the tables: `ADDR:PORT` in hex, the address as the
/// kernel's 32-bit words in this machine's byte order.
fn sock_addr(text: &str) -> Option<SocketAddr> {
    let (addr, port) = text.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let ip = match addr.len() {
        8 => IpAddr::V4(Ipv4Addr::from(
            u32::from_str_radix(addr, 16).ok()?.to_ne_bytes(),
        )),
        32 => {
            let mut bytes = [0u8; 16];
            for (i, chunk) in bytes.chunks_mut(4).enumerate() {
                let word = u32::from_str_radix(addr.get(i * 8..i * 8 + 8)?, 16).ok()?;
                chunk.copy_from_slice(&word.to_ne_bytes());
            }
            IpAddr::V6(Ipv6Addr::from(bytes))
        }
        _ => return None,
    };
    Some(canonical(SocketAddr::new(ip, port)))
}

/// `addr` with an IPv4-mapped IPv6 address as its IPv4 address.
pub fn canonical(addr: SocketAddr) -> SocketAddr {
    SocketAddr::new(addr.ip().to_canonical(), addr.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_proc_table_lines_name_the_owner() {
        // 127.0.0.1:47900 is the listener; 127.0.0.1:40000 the peer.
        let v4 = |a: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(a));
        let line = |own: &str, far: &str, st: &str, uid: u32| {
            format!(
                "   0: {own} {far} {st} 00000000:00000000 00:00000000 00000000  {uid}        0 1\n"
            )
        };
        let lo = v4([127, 0, 0, 1]);
        let mut text = String::from("  sl  local_address rem_address   st ...\n");
        text += &line(&format!("{lo}:BB80"), "00000000:0000", "0A", 1000);
        text += &line(&format!("{lo}:9C40"), &format!("{lo}:BB5C"), "01", 1000);
        text += &line(&format!("{lo}:BB5C"), &format!("{lo}:9C40"), "01", 1000);
        text += &line(&format!("{lo}:9C41"), &format!("{lo}:BB5C"), "01", 1001);
        text += &line(&format!("{lo}:9C42"), &format!("{lo}:BB5C"), "06", 0);
        let listener: SocketAddr = "127.0.0.1:47964".parse().unwrap();
        let at = |port: u16| SocketAddr::from(([127, 0, 0, 1], port));
        assert_eq!(owners_in(&text, at(40000), listener), [1000]);
        assert_eq!(owners_in(&text, at(40001), listener), [1001]);
        // A socket in TIME_WAIT has no owner; an unknown one is none.
        assert!(owners_in(&text, at(40002), listener).is_empty());
        assert!(owners_in(&text, at(40003), listener).is_empty());

        // tcp6: an IPv4-mapped peer is judged by its IPv4 address.
        let mapped = |a: [u8; 4]| {
            let b: [u8; 16] = Ipv4Addr::from(a).to_ipv6_mapped().octets();
            b.chunks(4)
                .map(|c| format!("{:08X}", u32::from_ne_bytes([c[0], c[1], c[2], c[3]])))
                .collect::<String>()
        };
        let lo6 = mapped([127, 0, 0, 1]);
        let text6 = format!(
            "header\n{}",
            line(&format!("{lo6}:9C40"), &format!("{lo6}:BB5C"), "01", 1000)
        );
        assert_eq!(owners_in(&text6, at(40000), listener), [1000]);
    }

    #[test]
    fn test_proc_owner_needs_one_owner_and_readable_tables() {
        podstage_testkit::covers!("R-LOC-03");
        let v4 = |a: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(a));
        let lo = v4([127, 0, 0, 1]);
        let row = |uid: u32| {
            format!(
                "header\n   0: {lo}:9C40 {lo}:BB5C 01 00000000:00000000 00:00000000 00000000  {uid}        0 1\n"
            )
        };
        let peer = SocketAddr::from(([127, 0, 0, 1], 40000));
        let listener = SocketAddr::from(([127, 0, 0, 1], 47964));
        let root = tempfile::tempdir().unwrap();
        let net = root.path().join("net");
        let owner = proc_owner(root.path().to_path_buf());
        // No tables at all: nobody is named.
        assert_eq!(owner(peer, listener), None);
        fs::create_dir_all(&net).unwrap();
        fs::write(net.join("tcp"), row(1000)).unwrap();
        assert_eq!(owner(peer, listener), Some(1000));
        // The same pair under another owner in the other table: two owners.
        fs::write(net.join("tcp6"), row(1001)).unwrap();
        assert_eq!(owner(peer, listener), None);
        fs::write(net.join("tcp6"), row(1000)).unwrap();
        assert_eq!(owner(peer, listener), Some(1000));
    }

    #[test]
    fn test_secrets_round_trip_and_print_nothing() {
        let secret = [0xabu8; SECRET_BYTES];
        assert_eq!(unhex(&hex(&secret)), Some(secret));
        assert_eq!(unhex("ab"), None);
        assert_eq!(unhex(&"AB".repeat(SECRET_BYTES)), None);
        let ticket = Ticket { text: hex(&secret) };
        assert_eq!(format!("{ticket:?}"), "Ticket(..)");
        let session = LocalSession {
            value: hex(&secret),
            page: None,
            sandbox: None,
        };
        assert!(!format!("{session:?}").contains("abab"));
    }
}

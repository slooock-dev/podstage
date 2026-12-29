//! The transport guards: the checks on a request's head, before a route
//! or a token is looked at, and the body checks after them. The order the
//! service runs them in is in `server::pipeline`.
//!
//! - Header count above `HEADERS_MAX`: 431 `too_many_headers`.
//! - Host missing, repeated, malformed or not a name of this host: 421
//!   `wrong_host`. This is the DNS rebinding guard: a page of another site
//!   that resolves its name to this host still sends its own name.
//! - Origin, on a request with a body, not this host: 403 `bad_origin`.
//! - Body framing: `Transfer-Encoding` or no `Content-Length` 411
//!   `length_required`, over the route's cap 413 `too_large`, another
//!   type 415 `unsupported_type`. A malformed length never gets here: the
//!   transport answers it (see `server::pipeline`).
//! - Who is a local caller on TCP: [`local_rule`].

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use hyper::HeaderMap;
use hyper::header::{CONTENT_LENGTH, CONTENT_TYPE, HOST, ORIGIN, TRANSFER_ENCODING};
use podstage_core::run::{Cmd, Ctx, Outcome};
use podstage_proto::Code;
use podstage_proto::api::Body;
use podstage_proto::api::limits::HOST_ALLOW_CACHE_S;

use crate::auth;
use crate::routes::Refusal;

/// Names every request may use, without asking the system for addresses.
pub const LOOPBACK_NAMES: &[&str] = &["localhost", "127.0.0.1", "::1"];

const HOSTS_MAX_AGE: Duration = Duration::from_secs(HOST_ALLOW_CACHE_S);

/// How long `ip` may take to list the addresses.
const IP_TIMEOUT: Duration = Duration::from_secs(5);

/// A Host value or the authority of an Origin: the name in lowercase (an
/// IPv6 literal without its brackets) and the port if one was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    pub name: String,
    pub port: Option<u16>,
}

impl Authority {
    /// `name[:port]`, an IPv6 literal in brackets: the form of a URL.
    pub fn display(&self) -> String {
        let name = if self.name.contains(':') {
            format!("[{}]", self.name)
        } else {
            self.name.clone()
        };
        match self.port {
            Some(port) => format!("{name}:{port}"),
            None => name,
        }
    }
}

/// Parses `host[:port]` or `[v6]:port`. None for anything else: an empty
/// name, a port that is not 1 to 5 digits within range, a bare IPv6
/// literal, user info, a path.
pub fn authority(s: &str) -> Option<Authority> {
    let (name, port) = if let Some(rest) = s.strip_prefix('[') {
        let (inner, after) = rest.split_once(']')?;
        inner.parse::<Ipv6Addr>().ok()?;
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':')?),
        };
        (inner, port)
    } else {
        match s.rsplit_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (s, None),
        }
    };
    let name_ok = !name.is_empty()
        && (s.starts_with('[')
            || name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')));
    if !name_ok {
        return None;
    }
    let port = match port {
        None => None,
        Some(p) if (1..=5).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_digit()) => {
            Some(p.parse::<u16>().ok()?)
        }
        Some(_) => return None,
    };
    Some(Authority {
        name: name.to_ascii_lowercase(),
        port,
    })
}

fn refuse(code: Code, detail: &str) -> Refusal {
    Refusal::new(code, detail)
}

/// At most `max` header lines, repeats counted.
pub fn header_count(headers: &HeaderMap, max: usize) -> Result<(), Refusal> {
    if headers.len() > max {
        return Err(refuse(
            Code::TooManyHeaders,
            &format!("more than {max} header lines"),
        ));
    }
    Ok(())
}

/// The one Host header, parsed. Its name is not checked here.
pub fn host(headers: &HeaderMap) -> Result<Authority, Refusal> {
    let wrong = || refuse(Code::WrongHost, "the Host header does not name this host");
    let mut all = headers.get_all(HOST).iter();
    let value = all.next().ok_or_else(wrong)?;
    if all.next().is_some() {
        return Err(wrong());
    }
    value.to_str().ok().and_then(authority).ok_or_else(wrong)
}

/// The names this host answers to besides [`LOOPBACK_NAMES`]: its IPv4
/// LAN addresses, its host name and `<host name>.local`. Kept for
/// `HOST_ALLOW_CACHE_S` measured on the context's monotonic clock, so an
/// address the host gains is accepted within that time, without a
/// restart.
pub struct Hosts {
    cache: Mutex<Option<(Instant, Arc<BTreeSet<String>>)>>,
}

impl Default for Hosts {
    fn default() -> Self {
        Hosts::new()
    }
}

impl Hosts {
    pub fn new() -> Hosts {
        Hosts {
            cache: Mutex::new(None),
        }
    }

    /// True when `name` (lowercase) names this host. A loopback name is
    /// answered at once; any other may run `ip`, so this blocks.
    pub fn allows(&self, ctx: &Ctx, name: &str) -> bool {
        if LOOPBACK_NAMES.contains(&name) {
            return true;
        }
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let now = ctx.clock.monotonic();
        let fresh =
            matches!(&*cache, Some((at, _)) if now.saturating_duration_since(*at) < HOSTS_MAX_AGE);
        if !fresh {
            *cache = Some((now, Arc::new(names(ctx))));
        }
        cache.as_ref().is_some_and(|(_, set)| set.contains(name))
    }
}

/// True for a name [`Hosts::allows`] answers without a lookup.
pub fn is_loopback(name: &str) -> bool {
    LOOPBACK_NAMES.contains(&name)
}

/// The host's name in lower case; empty when it is none that reads.
pub fn host_name() -> String {
    rustix::system::uname()
        .nodename()
        .to_str()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn names(ctx: &Ctx) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = lan_addresses(ctx).iter().map(|a| a.to_string()).collect();
    let name = host_name();
    if !name.is_empty() {
        out.insert(format!("{name}.local"));
        out.insert(name);
    }
    out
}

/// The host's global IPv4 addresses, from `ip -4 -o addr show scope
/// global`. A missing `ip`, no answer or an error exit is no address,
/// with a log line: LAN names are then refused until the next look.
pub fn lan_addresses(ctx: &Ctx) -> Vec<Ipv4Addr> {
    let cmd = Cmd::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .timeout(IP_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => parse_addresses(&out),
        Outcome::Ran { status, err, .. } => {
            log::warn!("ip exited with {status}: {}", err.trim());
            Vec::new()
        }
        Outcome::NoAnswer => {
            log::warn!("ip did not answer");
            Vec::new()
        }
        Outcome::NotFound => {
            log::warn!("ip is not installed: LAN addresses are unknown");
            Vec::new()
        }
    }
}

/// The address after each `inet` word of `ip -o` output.
fn parse_addresses(out: &str) -> Vec<Ipv4Addr> {
    out.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            words.find(|w| *w == "inet")?;
            words.next()?.split('/').next()?.parse().ok()
        })
        .collect()
}

/// An `Origin`, if sent, names the host the request came to: same name,
/// same port (80 for http and a Host without port, 443 for https).
/// `null`, a malformed value or a second Origin header is refused. The
/// scheme only picks the default port and is not compared: an `https`
/// Origin with this host and port passes as equal to the http Host. No
/// page of another site follows from that, as name and port are this
/// service's, which serves plain http only.
pub fn origin(headers: &HeaderMap, host: &Authority) -> Result<(), Refusal> {
    let mut all = headers.get_all(ORIGIN).iter();
    let Some(value) = all.next() else {
        return Ok(());
    };
    let same = all.next().is_none()
        && value
            .to_str()
            .ok()
            .and_then(origin_authority)
            .is_some_and(|(a, port)| a.name == host.name && port == host.port.unwrap_or(80));
    if same {
        Ok(())
    } else {
        Err(refuse(
            Code::BadOrigin,
            "the Origin header names another site than this host",
        ))
    }
}

fn origin_authority(origin: &str) -> Option<(Authority, u16)> {
    let (scheme, rest) = origin.split_once("://")?;
    let default = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    if rest.contains(['/', '@', '?', '#']) {
        return None;
    }
    let a = authority(rest)?;
    let port = a.port.unwrap_or(default);
    Some((a, port))
}

/// What the transport knows of a TCP connection, gathered once when it is
/// accepted and kept for its requests: the peer's address and the address
/// it arrived on, both canonical (an IPv4-mapped IPv6 address is its IPv4
/// address), and the uid owning the peer's socket. `owner` is None when it
/// was not looked up (a peer that is not on loopback) or could not be read.
/// Nothing of it comes from a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub addr: SocketAddr,
    pub local: Option<SocketAddr>,
    pub owner: Option<u32>,
}

impl Peer {
    /// The peer's address and the one it arrived on are both loopback.
    pub fn loopback(&self) -> bool {
        self.addr.ip().to_canonical().is_loopback()
            && self
                .local
                .is_some_and(|l| l.ip().to_canonical().is_loopback())
    }
}

/// Parts (1) and (2) of [`local_rule`]: loopback on both ends, and the
/// peer's socket belongs to `own_uid`, the service's own user. An owner
/// that was not read is not the user.
pub fn local_peer(peer: &Peer, own_uid: u32) -> bool {
    peer.loopback() && peer.owner == Some(own_uid)
}

/// Part (4) of [`local_rule`]: the Host (one, already parsed) is a loopback
/// name, and an Origin, if sent, names it ([`origin`]). A request that
/// `changes` state must send an Origin: a browser sends one on every POST,
/// PATCH and DELETE, so a request without it did not come from the page.
/// Refuses 421 `wrong_host` for the Host, 403 `bad_origin` for the Origin.
pub fn local_request(headers: &HeaderMap, host: &Authority, changes: bool) -> Result<(), Refusal> {
    if !is_loopback(&host.name) {
        return Err(refuse(
            Code::WrongHost,
            "a local session answers on a loopback name only",
        ));
    }
    if changes && !headers.contains_key(ORIGIN) {
        return Err(refuse(
            Code::BadOrigin,
            "a local session's change needs an Origin header",
        ));
    }
    origin(headers, host)
}

/// How [`local_rule`] judged a TCP request.
#[derive(Debug)]
pub enum Verdict {
    /// The person at this desktop: every route, the local-only ones too.
    Local,
    /// Judged as a device caller: a token, or nothing.
    Device,
    /// A live local session in a request that breaks part (4).
    Refused(Refusal),
}

/// The caller rule for a TCP request. It is local only when all four hold:
///
/// 1. its peer address and the address it arrived on are loopback;
/// 2. the peer's socket belongs to `own_uid` (`peer.owner`, looked up once
///    per connection; not found or not readable is not the user);
/// 3. it carries a live session in the cookie `podstage_local` (`live`
///    answers for the values);
/// 4. its Host is a loopback name and its Origin equals the Host, an
///    Origin being required on a request that changes state (any method
///    but GET).
///
/// Failing (1), (2) or (3) it is judged as a device caller, as every other
/// TCP request is: a reverse proxy of the same user and a process in a
/// session container (both loopback and the user's own uid) carry no live
/// session, and a device's token on loopback stays a device. (1) and (2)
/// are judged before the cookie is looked at, so a peer that cannot be
/// local learns nothing of the sessions. A live session that fails (4) is
/// refused: it is the person's browser, sent by another site's page or
/// through a name that resolves to loopback.
///
/// Limit: a browser scopes a cookie by host, not by port, so a server on
/// another port of 127.0.0.1 that the person opens in the same browser
/// receives the session value. Part (2) stops such a server of another
/// user from using it; a server of the same user (a process in a session
/// container reaching loopback included) is not stopped.
///
/// A page on another port of 127.0.0.1 is same-site, so `SameSite=Strict`
/// does not keep the cookie off the GETs it makes the browser send, and a
/// GET without an Origin passes (4). That is harmless only while no GET
/// route changes state (`test_no_get_route_changes_state` pins it from the
/// route table); a GET handler that writes would be reached silently.
pub fn local_rule(
    peer: &Peer,
    own_uid: u32,
    headers: &HeaderMap,
    host: &Authority,
    method: &hyper::Method,
    live: impl FnOnce(&[&str]) -> bool,
) -> Verdict {
    if !local_peer(peer, own_uid) {
        return Verdict::Device;
    }
    let values = auth::local_cookies(headers);
    if values.is_empty() || !live(&values) {
        return Verdict::Device;
    }
    match local_request(headers, host, method != hyper::Method::GET) {
        Ok(()) => Verdict::Local,
        Err(refusal) => Verdict::Refused(refusal),
    }
}

/// The announced body length. A request with a body states it once, as
/// digits; chunked bodies are not taken (411 `length_required`).
pub fn content_length(headers: &HeaderMap) -> Result<u64, Refusal> {
    if headers.contains_key(TRANSFER_ENCODING) {
        return Err(refuse(
            Code::LengthRequired,
            "a body needs Content-Length; Transfer-Encoding is not taken",
        ));
    }
    let mut all = headers.get_all(CONTENT_LENGTH).iter();
    let value = all
        .next()
        .ok_or_else(|| refuse(Code::LengthRequired, "a body needs Content-Length"))?;
    // A second line behind the transport, not reached from the wire:
    // hyper refuses a non-numeric or conflicting Content-Length itself (a
    // bare 400) and folds identical repeats into one header. It stays so
    // a change of the HTTP library cannot let such a length through.
    let bad = || refuse(Code::BadLength, "Content-Length is not one decimal number");
    if all.next().is_some() {
        return Err(bad());
    }
    let text = value.to_str().map_err(|_| bad())?;
    if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
        return Err(bad());
    }
    text.parse().map_err(|_| bad())
}

/// The body's type is the route's: `application/json` for a JSON body,
/// `image/png` or `image/jpeg` for an image.
pub fn content_type(headers: &HeaderMap, body: Body) -> Result<(), Refusal> {
    let media = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|m| m.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let ok = match body {
        Body::None => true,
        Body::Json => media == "application/json",
        Body::Image => media == "image/png" || media == "image/jpeg",
    };
    if ok {
        Ok(())
    } else {
        let want = match body {
            Body::Image => "image/png or image/jpeg",
            _ => "application/json",
        };
        Err(refuse(
            Code::UnsupportedType,
            &format!("the body must be {want}"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_authority_forms() {
        let a = |s| authority(s).map(|a| (a.name, a.port));
        assert_eq!(a("LocalHost"), Some(("localhost".into(), None)));
        assert_eq!(a("[::1]:47900"), Some(("::1".into(), Some(47900))));
        assert_eq!(
            a("192.168.1.50:80"),
            Some(("192.168.1.50".into(), Some(80)))
        );
        for bad in [
            "", ":80", "a:", "a:123456", "a:99999", "::1", "[::1", "a b", "u@a", "a/b",
        ] {
            assert_eq!(a(bad), None, "{bad}");
        }
    }

    #[test]
    fn test_ip_output_parse() {
        let out = "2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n\
                   3: wlan0    inet 10.0.0.7/8 scope global wlan0\n";
        assert_eq!(
            parse_addresses(out),
            [Ipv4Addr::new(192, 168, 1, 50), Ipv4Addr::new(10, 0, 0, 7)]
        );
    }
}

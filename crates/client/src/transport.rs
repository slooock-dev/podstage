//! HTTP/1.1 over a unix socket or a TCP connection: one request per
//! connection, `Connection: close`, bodies framed by `Content-Length` only.
//!
//! An answer this module cannot frame (chunked, no length, a length that is
//! not plain digits, two different lengths, a malformed head, more headers
//! than the contract's limit, a body over the contract's biggest answer) is
//! a `Protocol` error: reading it to the end of the stream would hang on a
//! service that keeps the connection open. A connection that cannot be made,
//! closes without a status line, goes quiet or ends inside its body is
//! `Down`. A call has one deadline, counted from the start of the exchange:
//! the connect (a unix connect runs on a helper thread, see [`connect_unix`])
//! and, before every read and write, the time left as the socket timeout, so
//! a peer that sends a byte now and then cannot hold it. Name resolution of a
//! TCP host is not bounded by it (the system resolver has no timeout); the
//! time it takes counts against the rest.
//! A timeout too long to add to the clock is no deadline: the call waits
//! without end. A body buffer grows with the bytes that arrive, never to the
//! announced length first. [`start_download`] differs in both: a stall
//! timeout per read and write instead of the deadline, and the body left
//! to its caller.

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use podstage_proto::api::limits::{ART_BYTES_MAX, HEADERS_MAX};

use crate::ClientError;

/// The longest header line or status line read.
const LINE_MAX: usize = 8 * 1024;
/// The largest body read: the contract's biggest answer is a game's artwork.
const BODY_MAX: u64 = ART_BYTES_MAX;

/// The port of a host address that names none: the default of the web
/// service's `web.port`, pinned to it by a client test.
const DEFAULT_PORT: u16 = 47800;

/// `http://<host>:<port>` for what a user typed: a name or address, with or
/// without a port, with or without `http://`; the port defaults to
/// `DEFAULT_PORT`, a name reads in lower case. `Protocol` for another
/// scheme, a path, a query, a fragment, credentials or a malformed host or
/// port: kept, such a part would send the token somewhere the user did not
/// mean.
pub fn normalize_host(text: &str) -> Result<String, ClientError> {
    let bad = |why: &str| Err(ClientError::Protocol(format!("not a host address: {why}")));
    let mut rest = text.trim();
    if let Some((scheme, after)) = rest.split_once("://") {
        if !scheme.eq_ignore_ascii_case("http") {
            return bad("only http is supported");
        }
        rest = after;
    }
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.contains(['/', '?', '#', '@']) {
        return bad("no path, query or credentials");
    }
    let (host, port) = match rest.strip_prefix('[') {
        Some(v6) => {
            let Some((address, after)) = v6.split_once(']') else {
                return bad("an unclosed '['");
            };
            let port = match after.strip_prefix(':') {
                Some(port) => Some(port),
                None if after.is_empty() => None,
                None => return bad("text after ']'"),
            };
            let Ok(address) = address.parse::<std::net::Ipv6Addr>() else {
                return bad("not an IPv6 address");
            };
            (format!("[{address}]"), port)
        }
        None => {
            let (host, port) = match rest.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (rest, None),
            };
            let host = host.to_ascii_lowercase();
            let label = |l: &str| {
                !l.is_empty()
                    && l.len() <= 63
                    && !l.starts_with('-')
                    && !l.ends_with('-')
                    && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            };
            if !host
                .strip_suffix('.')
                .unwrap_or(&host)
                .split('.')
                .all(label)
            {
                return bad("not a host name");
            }
            (host, port)
        }
    };
    let port = match port {
        None => DEFAULT_PORT,
        Some(p) => match p.parse::<u16>() {
            Ok(n) if n != 0 && p.bytes().all(|b| b.is_ascii_digit()) => n,
            _ => return bad("not a port"),
        },
    };
    Ok(format!("http://{host}:{port}"))
}

/// Where the service is and how a caller identifies itself: the unix socket
/// needs no token (a socket caller is local), TCP sends the device token as
/// a bearer token. [`Transport::tcp`] is the only way in for a token, so none
/// skips its check; [`Transport::tcp_open`] sends none. `Debug` never prints
/// the token.
#[derive(Clone, PartialEq, Eq)]
pub struct Transport(Kind);

#[derive(Clone, PartialEq, Eq)]
enum Kind {
    Unix(PathBuf),
    Tcp { base: String, token: Option<String> },
}

impl fmt::Debug for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Kind::Unix(path) => f.debug_tuple("Unix").field(path).finish(),
            Kind::Tcp { base, .. } => f
                .debug_struct("Tcp")
                .field("base", base)
                .field("token", &"<hidden>")
                .finish(),
        }
    }
}

impl Transport {
    pub fn unix(path: impl AsRef<Path>) -> Transport {
        Transport(Kind::Unix(path.as_ref().to_path_buf()))
    }

    /// `base` is `host:port`, with or without a leading `http://`. A token
    /// that is empty or holds a byte outside printable ASCII (a control
    /// character, a line break, a space) is `Protocol`: it would add header
    /// lines to every request.
    pub fn tcp(base: &str, token: &str) -> Result<Transport, ClientError> {
        if token.is_empty() || !token.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            return Err(ClientError::Protocol(
                "a token is printable ASCII without spaces".to_owned(),
            ));
        }
        Ok(Transport(Kind::Tcp {
            base: base.to_owned(),
            token: Some(token.to_owned()),
        }))
    }

    /// `base` as for [`Transport::tcp`] without a token: the open routes
    /// (hello, the code sign-in and access requests) before a device has one.
    pub fn tcp_open(base: &str) -> Transport {
        Transport(Kind::Tcp {
            base: base.to_owned(),
            token: None,
        })
    }
}

/// One request: the target (path and query) and an optional body.
pub(crate) struct Request<'a> {
    pub method: &'static str,
    pub target: &'a str,
    pub content_type: Option<&'a str>,
    pub body: &'a [u8],
}

pub(crate) struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// A socket that takes a timeout per operation.
trait Timed {
    fn timeouts(&self, left: Option<Duration>) -> io::Result<()>;
}

impl Timed for UnixStream {
    fn timeouts(&self, left: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(left)?;
        self.set_write_timeout(left)
    }
}

impl Timed for TcpStream {
    fn timeouts(&self, left: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(left)?;
        self.set_write_timeout(left)
    }
}

/// A stream whose every read and write gets the time left until the
/// deadline as its timeout, and fails `TimedOut` once it has passed. No end
/// means no timeout.
struct Deadline<S> {
    stream: S,
    end: Option<Instant>,
}

impl<S: Timed> Deadline<S> {
    fn left(&self) -> io::Result<()> {
        let left = self
            .end
            .map(|end| end.saturating_duration_since(Instant::now()));
        if left.is_some_and(|d| d.is_zero()) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.timeouts(left)
    }
}

/// The time left until `end`, none without a deadline.
fn remaining(end: Option<Instant>) -> Option<Duration> {
    end.map(|end| end.saturating_duration_since(Instant::now()))
}

/// Connects to a unix socket within the deadline. `connect` blocks while the
/// listener's backlog is full, and std has no timeout for it, so it runs on a
/// helper thread and the caller waits for its result. When the wait ends
/// first the thread is left to finish: it ends when the service accepts or
/// refuses, drops the stream it got and holds nothing else. Against a
/// service that never accepts one such thread waits per call, until the
/// service accepts or goes away; a caller that polls such a service
/// accumulates them. No thread to make is `Down`.
fn connect_unix(path: &Path, end: Option<Instant>) -> Result<UnixStream, ClientError> {
    let refused = |e: io::Error| ClientError::Down(format!("{}: {e}", path.display()));
    let Some(left) = remaining(end) else {
        return UnixStream::connect(path).map_err(refused);
    };
    let (tx, rx) = mpsc::channel();
    let target = path.to_path_buf();
    thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(UnixStream::connect(target));
        })
        .map_err(|e| ClientError::Down(format!("no thread to connect with: {e}")))?;
    match rx.recv_timeout(left) {
        Ok(result) => result.map_err(refused),
        Err(_) => Err(ClientError::Down(format!(
            "{}: no connection in time",
            path.display()
        ))),
    }
}

impl<S: Timed + Read> Read for Deadline<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.left()?;
        self.stream.read(buf)
    }
}

impl<S: Timed + Write> Write for Deadline<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.left()?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl Transport {
    pub(crate) fn exchange(
        &self,
        req: &Request<'_>,
        timeout: Duration,
    ) -> Result<Response, ClientError> {
        let end = Instant::now().checked_add(timeout);
        match &self.0 {
            Kind::Unix(path) => {
                let stream = connect_unix(path, end)?;
                talk(Deadline { stream, end }, req, "localhost", None)
            }
            Kind::Tcp { base, token } => {
                let authority = base.strip_prefix("http://").unwrap_or(base);
                let authority = authority.trim_end_matches('/');
                if authority.contains("://") || authority.contains('/') {
                    return Err(ClientError::Protocol(format!(
                        "{base:?} is not a host:port over http"
                    )));
                }
                // Every address gets a try, all within the one deadline.
                let stream = connect_tcp(authority, || remaining(end))?;
                talk(Deadline { stream, end }, req, authority, token.as_deref())
            }
        }
    }
}

/// The first address of `authority` that takes a connection. `limit()` is
/// the time the next try may take: none waits without end, zero stops.
fn connect_tcp(
    authority: &str,
    limit: impl Fn() -> Option<Duration>,
) -> Result<TcpStream, ClientError> {
    let addrs = authority
        .to_socket_addrs()
        .map_err(|e| ClientError::Down(format!("{authority}: {e}")))?;
    let mut last = format!("{authority}: no address");
    for addr in addrs {
        let connected = match limit() {
            Some(left) if left.is_zero() => break,
            Some(left) => TcpStream::connect_timeout(&addr, left),
            None => TcpStream::connect(addr),
        };
        match connected {
            Ok(stream) => return Ok(stream),
            Err(e) => last = format!("{addr}: {e}"),
        }
    }
    Err(ClientError::Down(last))
}

fn down(e: io::Error) -> ClientError {
    ClientError::Down(e.to_string())
}

/// An I/O failure while reading an answer: a timeout or a closed connection
/// is no answer.
fn gone(e: io::Error) -> ClientError {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
            ClientError::Down("no answer in time".to_owned())
        }
        _ => ClientError::Down(e.to_string()),
    }
}

/// Sends the request and reads the answer. When the write fails (the peer
/// refused early and closed, as a service does for a body over its limit),
/// what the peer sent before is read first: its refusal reaches the caller
/// with its code, and only an unreadable answer is `Down`.
fn talk<S: Read + Write>(
    mut stream: S,
    req: &Request<'_>,
    host: &str,
    token: Option<&str>,
) -> Result<Response, ClientError> {
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: application/json, image/*\r\n",
        req.method, req.target
    );
    if let Some(token) = token {
        head.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(kind) = req.content_type {
        head.push_str(&format!("Content-Type: {kind}\r\n"));
    }
    if req.method != "GET" || !req.body.is_empty() {
        head.push_str(&format!("Content-Length: {}\r\n", req.body.len()));
    }
    head.push_str("\r\n");
    let sent = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(req.body))
        .and_then(|()| stream.flush());
    let answer = read_response(BufReader::new(stream));
    match (sent, answer) {
        (_, Ok(response)) => Ok(response),
        (Err(e), Err(_)) => Err(down(e)),
        (Ok(()), Err(e)) => Err(e),
    }
}

/// One line without its break; `None` at the end of the stream before any
/// byte. A line over [`LINE_MAX`] is a protocol error.
fn read_line<R: BufRead>(reader: &mut R) -> Result<Option<String>, ClientError> {
    let mut raw = Vec::new();
    let n = reader
        .by_ref()
        .take(LINE_MAX as u64 + 1)
        .read_until(b'\n', &mut raw)
        .map_err(gone)?;
    if n == 0 {
        return Ok(None);
    }
    if raw.len() > LINE_MAX {
        return Err(ClientError::Protocol(
            "a header line is too long".to_owned(),
        ));
    }
    if !raw.ends_with(b"\n") {
        return Err(ClientError::Down(
            "the answer ended inside its head".to_owned(),
        ));
    }
    let text = String::from_utf8(raw)
        .map_err(|_| ClientError::Protocol("a header line is not text".to_owned()))?;
    Ok(Some(text.trim_end_matches(['\r', '\n']).to_owned()))
}

/// The status and the `Content-Length` of an answer, read up to the end
/// of its head.
fn read_head<R: BufRead>(mut reader: R) -> Result<(u16, Option<u64>), ClientError> {
    let status_line = read_line(&mut reader)?
        .ok_or_else(|| ClientError::Down("the connection closed without an answer".to_owned()))?;
    let mut parts = status_line.split_whitespace();
    let status = match (parts.next(), parts.next()) {
        (Some(version), Some(code)) if version.starts_with("HTTP/1.") => {
            code.parse::<u16>().ok().filter(|c| (100..600).contains(c))
        }
        _ => None,
    }
    .ok_or_else(|| ClientError::Protocol(format!("not an HTTP status line: {status_line:?}")))?;

    let mut length: Option<u64> = None;
    let mut count = 0u64;
    loop {
        let line = read_line(&mut reader)?
            .ok_or_else(|| ClientError::Down("the answer ended inside its head".to_owned()))?;
        if line.is_empty() {
            break;
        }
        count += 1;
        if count > HEADERS_MAX {
            return Err(ClientError::Protocol("too many headers".to_owned()));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(ClientError::Protocol(format!("not a header: {line:?}")));
        };
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(ClientError::Protocol(
                "a chunked answer cannot be framed".to_owned(),
            ));
        }
        if name.eq_ignore_ascii_case("content-length") {
            let digits = value.trim();
            let n = digits
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| digits.parse::<u64>().ok())
                .flatten()
                .ok_or_else(|| ClientError::Protocol(format!("bad Content-Length {value:?}")))?;
            if length.is_some_and(|prev| prev != n) {
                return Err(ClientError::Protocol(
                    "two different Content-Length headers".to_owned(),
                ));
            }
            length = Some(n);
        }
    }
    Ok((status, length))
}

fn read_response<R: BufRead>(mut reader: R) -> Result<Response, ClientError> {
    let (status, length) = read_head(&mut reader)?;
    let length = match length {
        Some(n) => n,
        None if status == 204 || status == 304 => 0,
        None => {
            return Err(ClientError::Protocol(
                "the answer has no Content-Length".to_owned(),
            ));
        }
    };
    if length > BODY_MAX {
        return Err(ClientError::Protocol(format!(
            "an answer of {length} bytes is over the limit"
        )));
    }
    let mut body = Vec::new();
    (&mut reader)
        .take(length)
        .read_to_end(&mut body)
        .map_err(gone)?;
    if (body.len() as u64) < length {
        return Err(ClientError::Down(
            "the connection closed inside the body".to_owned(),
        ));
    }
    Ok(Response { status, body })
}

/// An answer whose body the caller reads as it arrives: a file larger than
/// any API answer. [`Read`] yields the body; past `length` bytes a read
/// waits for the peer to close.
pub struct Download {
    pub status: u16,
    pub length: Option<u64>,
    body: BufReader<TcpStream>,
}

impl Read for Download {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.body.read(buf)
    }
}

/// GETs `target` from `base` (`host:port`, with or without `http://`)
/// without a token, for an open route. Each address gets `connect` to
/// answer; every read and write after that waits at most `stall`, with no
/// deadline over the whole exchange. No redirect is followed and no proxy
/// is used. The head is framed as an API answer's; the body is the
/// caller's to bound.
pub fn start_download(
    base: &str,
    target: &str,
    connect: Duration,
    stall: Duration,
) -> Result<Download, ClientError> {
    let authority = base.strip_prefix("http://").unwrap_or(base);
    let authority = authority.trim_end_matches('/');
    if authority.is_empty() || authority.contains(['/', '@']) {
        return Err(ClientError::Protocol(format!(
            "{base:?} is not a host:port over http"
        )));
    }
    let failed = |e: io::Error| ClientError::Down(format!("{authority}: {e}"));
    let stream = connect_tcp(authority, || Some(connect))?;
    stream.timeouts(Some(stall)).map_err(failed)?;
    let head = format!(
        "GET {target} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nAccept: */*\r\n\r\n"
    );
    (&stream).write_all(head.as_bytes()).map_err(failed)?;
    let mut body = BufReader::new(stream);
    let (status, length) = read_head(&mut body)?;
    Ok(Download {
        status,
        length,
        body,
    })
}

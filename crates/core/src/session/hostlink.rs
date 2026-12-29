//! The service's side of the host contract (`contracts/host-v2.json`): one
//! connection to the streamer of a session on `share_dir(sid)/host.sock`,
//! one JSON object per line, each answer matched to its request by `id`.
//!
//! A start sends `hello` only (design 6.11): compositor and app come up
//! with a launch (`prepare`, which carries the stream keys). The stop sends
//! `stop` before `podman stop`.
//!
//! Before [`Link::prove`] nothing but `hello` goes out (contract note "Peer
//! proof"): the share dir is writable from inside the session. The app
//! sandbox sees it read-only except its app folder, but a process of the
//! session outside the sandbox can still unlink the socket and bind a
//! listener of its own under that name.
//! The proof: the listener was created in the pid namespace of the
//! container's init. The app sandbox runs in a child namespace, another
//! session in its own, the host in the root one. Without the proof a game
//! reads the input key from `prepare`, or answers a stop it never passes
//! on, silently.
//!
//! Waits are real time: a streamer is a process of its own. Every wait
//! has its bound, also against a listener that takes no connection or
//! sends an answer a byte at a time: the stop says `stop` under the
//! session lock, and a link without a bound would hold that lock for
//! good, silently.

use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use podstage_proto::Code;
use podstage_proto::host::{
    self, BrowserAnswer, BrowserPrepareRequest, CONTRACT, CancelRequest, DoneAnswer, ErrorAnswer,
    HelloAnswer, HelloRequest, HostCode, Incoming, LineError, MAX_LINE_BYTES, MessageType,
    PlainRequest, PrepareAnswer, PrepareRequest, Request, SOCKET, read_incoming,
};
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::podman::calls;
use crate::run::Ctx;
use crate::sys::{self, ProcRead};

pub mod no_codec;

/// What a request waits for its answer unless [`Link::set_timeout`] sets
/// another wait.
pub const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// One look of [`Link::connect`] per this while it waits.
const CONNECT_POLL: Duration = Duration::from_millis(50);

/// The `peer` this side names itself in `hello`.
const PEER: &str = "service";

/// The streamer's answer to `hello`: its contract, build, the session it
/// serves and what it can encode.
pub type Hello = HelloAnswer;

/// One connection to a session's streamer.
pub struct Link {
    path: PathBuf,
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    wire: host::Link,
    /// The pid of the listener's creator in this process's pid namespace;
    /// 0 when the kernel cannot name it here.
    peer: u32,
    timeout: Duration,
}

impl Link {
    /// Connects to `share_dir/host.sock`, looking again every 50 ms for
    /// `wait` while nothing takes the connection (no socket, a socket
    /// nobody listens on, a listener whose queue is full); `Duration::ZERO`
    /// looks once. A look never blocks: a blocking connect to a full queue
    /// waits until the listener accepts, which a listener that never does
    /// turns into forever. `Code::NoAnswer` when nothing took it within
    /// `wait`, another failure of the connect at once. The peer's pid is
    /// read here, once.
    pub fn connect(share_dir: &Path, wait: Duration) -> Result<Link> {
        let path = share_dir.join(SOCKET);
        let (stream, reader, peer) = connect(&path, wait, "streamer")?;
        Ok(Link {
            path,
            stream,
            reader,
            wire: host::Link::new(),
            peer,
            timeout: ANSWER_WAIT,
        })
    }

    /// What each later request waits for its answer.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// The pid of the listener's creator as this process names it; 0 when
    /// it lives outside this pid namespace.
    pub fn peer(&self) -> u32 {
        self.peer
    }

    /// Whether [`Link::prove`] passed.
    pub fn proven(&self) -> bool {
        self.wire.proven()
    }

    /// `hello`, the first request on the connection; it carries no secret
    /// and goes to an unproven peer. A streamer of another contract major
    /// (its `contract_mismatch`, or an answer with another `contract`) is
    /// `Code::ImageMissing`: the image carries no streamer this build can
    /// talk to. Any other refusal is `Code::Internal`, a failed start.
    pub fn hello(&mut self) -> Result<Hello> {
        let answer = self.ask(MessageType::Hello, |id| {
            Request::Hello(HelloRequest {
                id,
                contract: CONTRACT,
                peer: Some(PEER.to_owned()),
            })
        })?;
        let hello: Hello = match answer {
            Ok(body) => self.decode(MessageType::Hello, body)?,
            Err(e) if e.error.code == HostCode::ContractMismatch => {
                let theirs = e
                    .contract
                    .map_or_else(|| "another".to_owned(), |c| c.to_string());
                return Err(mismatch(&format!(
                    "the streamer speaks host contract {theirs}, this build {CONTRACT}"
                )));
            }
            // Before the proof the peer may be any listener a game planted:
            // its refusal is a failed start, never the rights or the
            // business it names.
            Err(e) => {
                return Err(Error::new(
                    Code::Internal,
                    format!(
                        "the listener on {} refused hello: {}",
                        self.path.display(),
                        e.error.text
                    ),
                ));
            }
        };
        hello.check().map_err(|why| mismatch(&why))?;
        Ok(hello)
    }

    /// Proves the peer to be the streamer of `container` (this instance's
    /// container id): the listener's creator lives in the pid namespace of
    /// the container's init, which podman names (`State.Pid`). Then every
    /// message may go out. `Code::Forbidden` when it does not hold or
    /// cannot be read: a peer outside this pid namespace (pid 0), no init,
    /// another namespace, an unreadable one. A pid reused since the listen
    /// passes only when its new process runs in that namespace too: a
    /// process of the session outside the app sandbox.
    pub fn prove(&mut self, ctx: &Ctx, container: &str) -> Result<()> {
        let path = self.path.display().to_string();
        let not = |why: String| {
            Error::new(
                Code::Forbidden,
                format!(
                    "the listener on {path} is not proven to be the streamer of {container}: {why}"
                ),
            )
            .with("path", path.clone())
        };
        listener_proof(ctx, self.peer, container).map_err(not)?;
        self.wire.prove();
        Ok(())
    }

    /// `prepare`: a launch, or a resume of the running stream session. The
    /// id of `req` is replaced. Needs the proof: it carries the input key.
    pub fn prepare(&mut self, mut req: PrepareRequest) -> Result<PrepareAnswer> {
        let answer = self.ask(MessageType::Prepare, |id| {
            req.id = id;
            Request::Prepare(req)
        })?;
        match answer {
            Ok(body) => self.decode(MessageType::Prepare, body),
            Err(e) => Err(refused(MessageType::Prepare, &e)),
        }
    }

    /// `browser.prepare`: a ticket for the browser stream. The id of `req`
    /// is replaced. Needs the proof: the answer's token admits its holder
    /// to the stream, and no error or log line carries it.
    pub fn browser_prepare(&mut self, mut req: BrowserPrepareRequest) -> Result<BrowserAnswer> {
        let answer = self.ask(MessageType::BrowserPrepare, |id| {
            req.id = id;
            Request::BrowserPrepare(req)
        })?;
        match answer {
            Ok(body) => self.decode(MessageType::BrowserPrepare, body),
            Err(e) => Err(refused(MessageType::BrowserPrepare, &e)),
        }
    }

    /// `cancel`: ends the stream session and its app; the container stays.
    /// With `device`, only a launch, resume or stream session of that
    /// device ends; another device's runs on.
    pub fn cancel(&mut self, device: Option<&str>) -> Result<()> {
        let device = device.map(str::to_owned);
        self.done(MessageType::Cancel, |id| {
            Request::Cancel(CancelRequest { id, device })
        })
    }

    /// `stop`: the streamer answers, then ends; the container ends with it.
    pub fn stop(&mut self) -> Result<()> {
        self.done(MessageType::Stop, |id| Request::Stop(PlainRequest { id }))
    }

    fn done(&mut self, message: MessageType, build: impl FnOnce(u64) -> Request) -> Result<()> {
        match self.ask(message, build)? {
            Ok(body) => self.decode::<DoneAnswer>(message, body).map(drop),
            Err(e) => Err(refused(message, &e)),
        }
    }

    /// Sends the request `build` makes with a new id and reads lines until
    /// its answer: the answer object, or the streamer's failure. Events and
    /// answers to other ids are skipped; so is a line that does not read,
    /// with a log line, once the link is proven. Before the proof such a
    /// line fails at once (`Code::Internal`): the streamer of this build
    /// never sends one, and a planted listener would otherwise hold a
    /// launch for the whole wait. An error for a request the proof does not allow
    /// (`Code::Internal`: a caller defect), a write that fails, a line past
    /// the limit (the framing is lost), the connection closed, or no
    /// answer within the timeout (`Code::NoAnswer`).
    fn ask(
        &mut self,
        message: MessageType,
        build: impl FnOnce(u64) -> Request,
    ) -> Result<std::result::Result<Value, ErrorAnswer>> {
        let id = self
            .wire
            .send(message)
            .map_err(|why| Error::new(Code::Internal, why))?;
        let mut line = serde_json::to_vec(&build(id)).map_err(|e| {
            Error::new(
                Code::Internal,
                format!("cannot encode {}: {e}", message.as_str()),
            )
        })?;
        line.push(b'\n');
        let deadline = Instant::now().checked_add(self.timeout);
        self.stream
            .set_write_timeout(Some(self.timeout).filter(|t| !t.is_zero()))
            .and_then(|()| self.stream.write_all(&line))
            .map_err(|e| self.broken(message, &e))?;
        loop {
            let text = self.read_line(message, deadline)?;
            match read_incoming(&text) {
                Ok(Incoming::Answer { id: got, body }) if got == id => {
                    self.wire.answered(id);
                    return Ok(Ok(body));
                }
                Ok(Incoming::Failed(e)) if e.id == id || e.id == 0 => {
                    self.wire.answered(id);
                    return Ok(Err(e));
                }
                Ok(Incoming::Answer { id: other, .. }) => self.late(other),
                Ok(Incoming::Failed(e)) => self.late(e.id),
                Ok(Incoming::Event(_) | Incoming::UnknownEvent(_)) => {}
                Err(LineError::TooLong) => {
                    return Err(Error::new(
                        Code::Internal,
                        format!(
                            "the streamer on {} sent a line longer than {MAX_LINE_BYTES} bytes",
                            self.path.display()
                        ),
                    ));
                }
                Err(LineError::Unread(why)) if !self.wire.proven() => {
                    return Err(Error::new(
                        Code::Internal,
                        format!(
                            "the listener on {} answered {} with a line that does not read: {why}",
                            self.path.display(),
                            message.as_str()
                        ),
                    ));
                }
                Err(LineError::Unread(why)) => {
                    log::warn!("{}: a line that does not read: {why}", self.path.display());
                }
            }
        }
    }

    /// An answer to an id this request does not wait on: logged, skipped.
    fn late(&mut self, id: u64) {
        let what = match self.wire.answered(id) {
            Some(m) => format!("a late answer to {}", m.as_str()),
            None => "an answer no request waits on".to_owned(),
        };
        log::info!("{}: {what} (id {id}), skipped", self.path.display());
    }

    /// One line without its LF, read by `deadline` ([`read_line`]).
    fn read_line(&mut self, message: MessageType, deadline: Option<Instant>) -> Result<String> {
        let mut buf = Vec::new();
        match read_line(&mut self.reader, &mut buf, deadline) {
            Ok(Line::Text(text)) => Ok(text),
            Ok(Line::Late) => Err(self.silent(message)),
            Ok(Line::Closed) => Err(Error::new(
                Code::NoAnswer,
                format!(
                    "the streamer on {} closed the connection before it answered {}",
                    self.path.display(),
                    message.as_str()
                ),
            )),
            Ok(Line::Cut) => Err(Error::new(
                Code::NoAnswer,
                format!(
                    "the streamer on {} closed the connection in the middle of a line",
                    self.path.display()
                ),
            )),
            Err(e) => Err(self.broken(message, &e)),
        }
    }

    fn decode<T: DeserializeOwned>(&self, message: MessageType, body: Value) -> Result<T> {
        serde_json::from_value(body).map_err(|e| {
            Error::new(
                Code::Internal,
                format!(
                    "the streamer on {} answered {} with what does not read: {e}",
                    self.path.display(),
                    message.as_str()
                ),
            )
        })
    }

    fn silent(&self, message: MessageType) -> Error {
        Error::new(
            Code::NoAnswer,
            format!(
                "the streamer on {} gave no answer to {} within {} s",
                self.path.display(),
                message.as_str(),
                self.timeout.as_secs_f32()
            ),
        )
    }

    fn broken(&self, message: MessageType, e: &std::io::Error) -> Error {
        Error::new(
            Code::NoAnswer,
            format!(
                "the connection to the streamer on {} broke at {}: {e}",
                self.path.display(),
                message.as_str()
            ),
        )
    }
}

/// Connects to the socket at `path` as [`Link::connect`] says, `who`
/// naming the listener in a refusal: the stream, its reader and the pid of
/// the listener's creator as this process names it (0 outside this pid
/// namespace).
pub(super) fn connect(
    path: &Path,
    wait: Duration,
    who: &str,
) -> Result<(UnixStream, BufReader<UnixStream>, u32)> {
    let deadline = Instant::now().checked_add(wait);
    let stream = loop {
        match connect_once(path) {
            Ok(stream) => break stream,
            Err(e) => {
                let left = deadline.map_or(wait, |d| d.saturating_duration_since(Instant::now()));
                if !matches!(
                    e.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::WouldBlock
                ) {
                    return Err(Error::io("connect to", path, &e));
                }
                if left.is_zero() {
                    let what = match e.kind() {
                        ErrorKind::WouldBlock => "takes the connection",
                        _ => "listens",
                    };
                    return Err(Error::new(
                        Code::NoAnswer,
                        format!("no {who} {what} on {}: {e}", path.display()),
                    ));
                }
                thread::sleep(left.min(CONNECT_POLL));
            }
        }
    };
    let peer =
        sys::peer_pid(stream.as_fd()).map_err(|e| Error::io("read the peer of", path, &e))?;
    let reader = stream
        .try_clone()
        .map(BufReader::new)
        .map_err(|e| Error::io("open", path, &e))?;
    Ok((stream, reader, peer))
}

/// What [`read_line`] read.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Line {
    /// One line without its LF. Longer than [`MAX_LINE_BYTES`] when the
    /// framing is lost: read as a line, the contract's reader refuses it as
    /// too long.
    Text(String),
    /// The peer closed the connection before the first byte of a line.
    Closed,
    /// The peer closed the connection in the middle of a line.
    Cut,
    /// `deadline` passed; the bytes of the line read so far stay in `buf`.
    Late,
}

/// One line from `reader` by `deadline`, continuing the bytes `buf` holds
/// from a read that ran late. Each read waits only for the time left, so
/// bytes that trickle in do not stretch the deadline; a line is cut one
/// byte past the limit and its LF, so a peer that never sends a LF cannot
/// grow `buf`. An I/O error other than a timeout is returned as it is.
pub(super) fn read_line(
    reader: &mut BufReader<UnixStream>,
    buf: &mut Vec<u8>,
    deadline: Option<Instant>,
) -> io::Result<Line> {
    // Past the limit by one byte and its LF: read as a line, it is
    // refused as too long.
    let limit = MAX_LINE_BYTES.saturating_add(2);
    let ended = loop {
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if left.is_some_and(|l| l.is_zero()) {
            return Ok(Line::Late);
        }
        reader.get_ref().set_read_timeout(left)?;
        let room = limit.saturating_sub(buf.len());
        let read = reader.fill_buf().map(|chunk| {
            let end = chunk.iter().position(|&b| b == b'\n');
            let take = end.map_or(chunk.len(), |i| i + 1).min(room);
            buf.extend_from_slice(&chunk[..take]);
            (chunk.is_empty(), take, end.is_some_and(|i| i < room))
        });
        match read {
            Ok((true, _, _)) => {
                if buf.is_empty() {
                    return Ok(Line::Closed);
                }
                break false;
            }
            Ok((false, take, done)) => {
                reader.consume(take);
                if done {
                    break true;
                }
                if buf.len() >= limit {
                    break false;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Ok(Line::Late);
            }
            Err(e) => return Err(e),
        }
    };
    let mut bytes = std::mem::take(buf);
    if ended {
        bytes.pop();
    }
    if bytes.len() > MAX_LINE_BYTES {
        return Ok(Line::Text(String::from_utf8_lossy(&bytes).into_owned()));
    }
    if !ended {
        return Ok(Line::Cut);
    }
    Ok(Line::Text(String::from_utf8(bytes).unwrap_or_else(|e| {
        String::from_utf8_lossy(e.as_bytes()).into_owned()
    })))
}

/// One connect to `path` that does not wait: the socket is non-blocking
/// for it, so a full queue answers `WouldBlock` at once; the stream is
/// blocking afterwards, its waits bounded by timeouts. Close-on-exec.
pub(super) fn connect_once(path: &Path) -> io::Result<UnixStream> {
    let fd = rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )?;
    rustix::net::connect(&fd, &SocketAddrUnix::new(path)?)?;
    let stream = UnixStream::from(fd);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// Why the proof fails before podman is asked: a `peer` of 0 lives outside
/// this pid namespace.
pub(super) fn visible(peer: u32) -> std::result::Result<(), String> {
    match peer {
        0 => Err("its process lives outside this pid namespace".to_owned()),
        _ => Ok(()),
    }
}

/// Why the listener of the process `peer` is not proven to live in the pid
/// namespace of the init of `container` (its `State.Pid` by id). A process
/// that binds a socket in the share or runtime folder is heard as far as
/// this answers Ok: the streamer's and the head's proof are this one.
pub(super) fn listener_proof(
    ctx: &Ctx,
    peer: u32,
    container: &str,
) -> std::result::Result<(), String> {
    visible(peer)?;
    let Some(init) = calls::init_pid(ctx, container) else {
        return Err("podman names no running init process".to_owned());
    };
    match (ctx.procs.pid_ns(peer), ctx.procs.pid_ns(init)) {
        (ProcRead::Found(theirs), ProcRead::Found(session)) if theirs == session => Ok(()),
        (ProcRead::Found(_), ProcRead::Found(_)) => Err(format!(
            "process {peer} runs in another pid namespace than the init {init}"
        )),
        _ => Err(format!(
            "the pid namespace of process {peer} or of the init {init} cannot be read"
        )),
    }
}

/// The image carries no streamer this build can talk to.
pub(super) fn mismatch(why: &str) -> Error {
    Error::new(
        Code::ImageMissing,
        format!("{why}; the session image does not fit this podstage, rebuild it"),
    )
}

/// The streamer refused `message`: `in_use` is `Code::Busy`,
/// `launch_failed` `Code::SessionDied`, any other code (this side's
/// request it did not read, a code this build does not know) is
/// `Code::Internal`. The streamer's text goes along as it is.
fn refused(message: MessageType, e: &ErrorAnswer) -> Error {
    let code = match e.error.code.known() {
        Some(HostCode::InUse) => Code::Busy,
        Some(HostCode::LaunchFailed) => Code::SessionDied,
        _ => Code::Internal,
    };
    Error::new(
        code,
        format!(
            "the streamer refused {}: {}",
            message.as_str(),
            e.error.text
        ),
    )
}

//! The host's side of the head socket (contract note "Head socket"): one
//! connection to the head on `Paths::head_socket`, one JSON object per
//! line. A calling action opens a [`Head`] for one exchange and never
//! subscribes; the service subscribes one ([`Head::subscribe`]) and reads
//! the head's calls from it ([`Calls`]).
//!
//! Before the proof nothing but `hello` goes out and no request of the
//! other side is answered (note "Head peer rule"): the listener must live
//! in the pid namespace of this instance's head container's init. A
//! listener in another's place would read the input key of every launch
//! from the answers, or take `devices.set` and change who may pair,
//! silently.
//!
//! Every wait has its bound, also against a head that takes no
//! connection or trickles its answer a byte at a time.

use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use podstage_proto::host::{
    self, AppsSetRequest, CONTRACT, Capabilities, DevicesSetRequest, DoneAnswer, ErrorAnswer,
    Failure, FromHead, HeadApp, HeadCall, HeadDevice, HeadLine, HeadRequest, HelloAnswer,
    HelloRequest, HostCode, MAX_LINE_BYTES, MessageType, PairDone, PairPinRequest, Pending,
    PendingAnswer, PlainRequest, PrepareAnswer, read_from_head,
};
use podstage_proto::{Code, Sid};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::hostlink::{Line, connect, listener_proof, mismatch, read_line, visible};
use crate::error::{Error, Result};
use crate::podman::calls;
use crate::run::Ctx;

/// What a request waits for its answer unless [`Head::set_timeout`] sets
/// another wait.
pub const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// What a write of an answer to a call waits: a head that reads nothing
/// must not hold the thread that answers.
const WRITE_WAIT: Duration = Duration::from_secs(10);

/// What [`probe`] waits for the answer to `hello`.
const PROBE_WAIT: Duration = Duration::from_secs(1);

/// The `peer` this side names itself in `hello`.
const PEER: &str = "service";

/// One connection to the head, proven ([`Head::connect`]).
pub struct Head {
    path: PathBuf,
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    wire: host::Link,
    peer: u32,
    timeout: Duration,
    capabilities: Capabilities,
}

impl Head {
    /// Connects to the head socket (looking again every 50 ms for `wait`
    /// while nothing takes the connection), says `hello` and proves the
    /// listener to be this instance's head. `Code::NoAnswer` when nothing
    /// listens within `wait` or the head does not answer;
    /// `Code::ImageMissing` for a head of another contract major;
    /// `Code::Forbidden` when the listener is no head: its `hello` names
    /// another session than `_head`, or the proof fails.
    pub fn connect(ctx: &Ctx, wait: Duration) -> Result<Head> {
        let mut head = Head::greeted(ctx, wait, ANSWER_WAIT)?;
        head.prove(ctx)?;
        Ok(head)
    }

    /// The connection with `hello` answered, not proven.
    fn greeted(ctx: &Ctx, wait: Duration, answer: Duration) -> Result<Head> {
        let path = ctx.paths.head_socket();
        let (stream, reader, peer) = connect(&path, wait, "head")?;
        let mut head = Head {
            path,
            stream,
            reader,
            wire: host::Link::new(),
            peer,
            timeout: answer,
            capabilities: Capabilities {
                codecs: 0,
                hdr: false,
                pyrowave: false,
            },
        };
        let hello: HelloAnswer = head.call(MessageType::Hello, |id| {
            HeadRequest::Hello(HelloRequest {
                id,
                contract: CONTRACT,
                peer: Some(PEER.to_owned()),
            })
        })?;
        hello.check().map_err(|why| mismatch(&why))?;
        if hello.session != Sid::HEAD {
            return Err(Error::new(
                Code::Forbidden,
                format!(
                    "the listener on {} names the session {}, not the head",
                    head.path.display(),
                    hello.session
                ),
            ));
        }
        head.capabilities = hello.capabilities;
        Ok(head)
    }

    /// The capabilities the head's `hello` named: its caps file.
    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    /// What each later request waits for its answer.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// The listener's creator lives in the pid namespace of the init of
    /// this instance's head container ([`calls::head`], then its
    /// `State.Pid` by id). `Code::Forbidden` when that does not hold or
    /// cannot be read.
    fn prove(&mut self, ctx: &Ctx) -> Result<()> {
        let path = self.path.display().to_string();
        let not = |why: String| {
            Error::new(
                Code::Forbidden,
                format!("the listener on {path} is not proven to be the head: {why}"),
            )
            .with("path", path.clone())
        };
        visible(self.peer).map_err(not)?;
        let row = calls::head(ctx)?.filter(calls::HeadRow::live);
        let Some(row) = row else {
            return Err(not("no head container of this instance runs".to_owned()));
        };
        listener_proof(ctx, self.peer, &row.id).map_err(not)?;
        self.wire.prove();
        Ok(())
    }

    /// `devices.set`: the head's whole device list. `Code::TooMany` when
    /// the line would pass the contract's limit; nothing is sent then and
    /// the head keeps its list (a longer line would be refused and close
    /// the connection).
    pub fn devices_set(&mut self, devices: Vec<HeadDevice>) -> Result<()> {
        self.call::<DoneAnswer>(MessageType::DevicesSet, |id| {
            HeadRequest::DevicesSet(DevicesSetRequest { id, devices })
        })
        .map(drop)
    }

    /// `apps.set`: the head's whole app list.
    pub fn apps_set(&mut self, apps: Vec<HeadApp>) -> Result<()> {
        self.call::<DoneAnswer>(MessageType::AppsSet, |id| {
            HeadRequest::AppsSet(AppsSetRequest { id, apps })
        })
        .map(drop)
    }

    /// `pair.pin`: hands `pin` to the pairing request `request`, waits
    /// `wait` for the handshake. `Code::NoPending` when that request is
    /// gone, `Code::PairFailed` when the handshake failed.
    pub fn pair_pin(&mut self, request: &str, pin: &str, wait: Duration) -> Result<PairDone> {
        let before = self.timeout;
        self.timeout = wait;
        let done = self.call(MessageType::PairPin, |id| {
            HeadRequest::PairPin(PairPinRequest {
                id,
                request: request.to_owned(),
                pin: pin.to_owned(),
            })
        });
        self.timeout = before;
        done
    }

    /// `pair.pending`: the pairings that wait for a PIN.
    pub fn pair_pending(&mut self) -> Result<Vec<Pending>> {
        let answer: PendingAnswer = self.call(MessageType::PairPending, |id| {
            HeadRequest::PairPending(PlainRequest { id })
        })?;
        Ok(answer.pending)
    }

    /// `subscribe`: from its answer on, the head sends its calls on this
    /// connection, which then serves nothing else.
    pub fn subscribe(mut self) -> Result<Calls> {
        self.call::<DoneAnswer>(MessageType::Subscribe, |id| {
            HeadRequest::Subscribe(PlainRequest { id })
        })?;
        let Head {
            path,
            stream,
            reader,
            wire,
            ..
        } = self;
        Ok(Calls {
            path,
            reader,
            buf: Vec::new(),
            wire,
            replier: Replier {
                stream: Arc::new(Mutex::new(stream)),
            },
        })
    }

    /// Sends the request `build` makes and reads its answer as `T`. A
    /// failure answer is [`refused`]; an id-0 failure answers this request
    /// too (a line the head could not read).
    fn call<T: DeserializeOwned>(
        &mut self,
        message: MessageType,
        build: impl FnOnce(u64) -> HeadRequest,
    ) -> Result<T> {
        let id = self
            .wire
            .send(message)
            .map_err(|why| Error::new(Code::Internal, why))?;
        let line = encode(&build(id), message)?;
        let deadline = Instant::now().checked_add(self.timeout);
        write_line(&self.stream, &line, self.timeout)
            .map_err(|e| self.broken(message, &e.to_string()))?;
        loop {
            let mut buf = Vec::new();
            let text = match read_line(&mut self.reader, &mut buf, deadline) {
                Ok(Line::Text(text)) => text,
                Ok(Line::Late) => {
                    return Err(Error::new(
                        Code::NoAnswer,
                        format!(
                            "the head on {} gave no answer to {} within {} s",
                            self.path.display(),
                            message.as_str(),
                            self.timeout.as_secs_f32()
                        ),
                    ));
                }
                Ok(Line::Closed | Line::Cut) => {
                    return Err(self.broken(message, "the head closed the connection"));
                }
                Err(e) => return Err(self.broken(message, &e.to_string())),
            };
            match read_from_head(&self.wire, &text) {
                FromHead::Line(HeadLine::Answer { id: got, body }) if got == id => {
                    self.wire.answered(id);
                    return self.decode(message, body);
                }
                FromHead::Line(HeadLine::Failed(e)) if e.id == id || e.id == 0 => {
                    self.wire.answered(id);
                    return Err(refused(message, &e));
                }
                FromHead::Line(HeadLine::Answer { id: other, .. }) => self.late(other),
                FromHead::Line(HeadLine::Failed(e)) => self.late(e.id),
                FromHead::Line(HeadLine::UnknownEvent(_)) => {}
                FromHead::Line(HeadLine::Unread(why)) => {
                    log::warn!("{}: a line that does not read: {why}", self.path.display());
                }
                // A call reaches only a subscribed connection: here it is
                // answered `not_subscribed` by the rule below.
                FromHead::Line(HeadLine::Request(call)) => {
                    log::warn!(
                        "{}: {} on a connection that did not subscribe",
                        self.path.display(),
                        call.call().as_str()
                    );
                }
                FromHead::Answer(refusal) => {
                    let closes = refusal.closes();
                    let answer = encode(&refusal.into_answer(), message)?;
                    let _ = write_line(&self.stream, &answer, self.timeout);
                    if closes {
                        return Err(self.broken(message, "the head sent a line past the limit"));
                    }
                }
                // Before the proof: a request line from a listener that
                // may be no head gets nothing, and the connection ends.
                FromHead::Silent => {
                    return Err(Error::new(
                        Code::Forbidden,
                        format!(
                            "the listener on {} sent a request before it was proven to be the head",
                            self.path.display()
                        ),
                    ));
                }
            }
        }
    }

    fn decode<T: DeserializeOwned>(&self, message: MessageType, body: Value) -> Result<T> {
        serde_json::from_value(body).map_err(|e| {
            Error::new(
                Code::Internal,
                format!(
                    "the head on {} answered {} with what does not read: {e}",
                    self.path.display(),
                    message.as_str()
                ),
            )
        })
    }

    fn late(&mut self, id: u64) {
        let what = match self.wire.answered(id) {
            Some(m) => format!("a late answer to {}", m.as_str()),
            None => "an answer no request waits on".to_owned(),
        };
        log::info!("{}: {what} (id {id}), skipped", self.path.display());
    }

    fn broken(&self, message: MessageType, why: &str) -> Error {
        Error::new(
            Code::NoAnswer,
            format!(
                "the connection to the head on {} broke at {}: {why}",
                self.path.display(),
                message.as_str()
            ),
        )
    }
}

/// Whether a head answers `hello` on the head socket as a head of this
/// contract (the CLI's and the state's `host.up`). Sends nothing but
/// `hello` and asks podman nothing: no proof, so a true here is no
/// reason to send anything more.
pub fn probe(ctx: &Ctx, wait: Duration) -> bool {
    Head::greeted(ctx, wait, PROBE_WAIT).is_ok()
}

/// Whether `devices.set` with `devices` fits the contract's line limit.
/// A pairing that would pass it is refused before the handshake: past
/// the limit no list reaches the head.
pub fn devices_fit(devices: &[HeadDevice]) -> bool {
    let probe = HeadRequest::DevicesSet(DevicesSetRequest {
        id: u64::MAX,
        devices: devices.to_vec(),
    });
    serde_json::to_vec(&probe).is_ok_and(|line| line.len() <= MAX_LINE_BYTES)
}

/// The subscribed connection: the head's calls, one at a time, from the
/// one thread that reads ([`Calls::next`]); answers go out through
/// [`Calls::answer`] or a [`Replier`] from any thread.
pub struct Calls {
    path: PathBuf,
    reader: BufReader<UnixStream>,
    /// The bytes of a line [`Calls::next`] has not read to its end.
    buf: Vec<u8>,
    wire: host::Link,
    replier: Replier,
}

impl Calls {
    /// The next call within `wait` (None when none came). An answer, an
    /// event or a line that does not read is logged and skipped; a request
    /// line that does not read is answered as the contract says. An error
    /// when the head closed the connection or sent a line past the limit,
    /// after which the connection serves nothing: subscribe anew.
    pub fn next(&mut self, wait: Duration) -> Result<Option<HeadCall>> {
        let deadline = Instant::now().checked_add(wait);
        loop {
            let text = match read_line(&mut self.reader, &mut self.buf, deadline) {
                Ok(Line::Text(text)) => text,
                Ok(Line::Late) => return Ok(None),
                Ok(Line::Closed | Line::Cut) => {
                    return Err(self.ended("the head closed the connection"));
                }
                Err(e) => return Err(self.ended(&e.to_string())),
            };
            match read_from_head(&self.wire, &text) {
                FromHead::Line(HeadLine::Request(call)) => return Ok(Some(call)),
                FromHead::Line(HeadLine::Answer { id, .. }) => {
                    log::info!(
                        "{}: an answer (id {id}) no call waits on",
                        self.path.display()
                    );
                }
                FromHead::Line(HeadLine::Failed(e)) => {
                    log::info!(
                        "{}: a failure (id {}) no call waits on: {}",
                        self.path.display(),
                        e.id,
                        e.error.text
                    );
                }
                FromHead::Line(HeadLine::UnknownEvent(_)) => {}
                FromHead::Line(HeadLine::Unread(why)) => {
                    log::warn!("{}: a line that does not read: {why}", self.path.display());
                }
                FromHead::Answer(refusal) => {
                    let closes = refusal.closes();
                    self.replier.send(&refusal.into_answer());
                    if closes {
                        return Err(self.ended("the head sent a line past the limit"));
                    }
                }
                FromHead::Silent => {
                    return Err(self.ended("a request on a connection that is not proven"));
                }
            }
        }
    }

    /// Answers the call `id` of `head.launch` or `head.resume`.
    pub fn answer(&self, id: u64, answer: std::result::Result<PrepareAnswer, Failure>) {
        self.replier.answer(id, answer);
    }

    /// A handle that answers calls of this connection from another thread.
    pub fn replier(&self) -> Replier {
        self.replier.clone()
    }

    fn ended(&self, why: &str) -> Error {
        Error::new(
            Code::NoAnswer,
            format!(
                "the subscribed connection to the head on {} ended: {why}",
                self.path.display()
            ),
        )
    }
}

/// Writes answers on the subscribed connection, one whole line at a time.
/// A write that fails or waits past its bound is one log line: the head
/// answers Moonlight itself once its own wait ends.
#[derive(Clone)]
pub struct Replier {
    stream: Arc<Mutex<UnixStream>>,
}

impl Replier {
    /// Answers `head.launch` or `head.resume` `id`.
    pub fn answer(&self, id: u64, answer: std::result::Result<PrepareAnswer, Failure>) {
        match answer {
            Ok(mut ok) => {
                ok.id = id;
                self.send(&ok);
            }
            Err(error) => self.fail(id, error),
        }
    }

    /// Answers `head.cancel` `id`.
    pub fn done(&self, id: u64, done: std::result::Result<(), Failure>) {
        match done {
            Ok(()) => self.send(&DoneAnswer::new(id)),
            Err(error) => self.fail(id, error),
        }
    }

    fn fail(&self, id: u64, error: Failure) {
        self.send(&ErrorAnswer {
            id,
            ok: false,
            error,
            contract: None,
        });
    }

    fn send(&self, answer: &impl Serialize) {
        let line = match serde_json::to_vec(answer) {
            Ok(mut line) => {
                line.push(b'\n');
                line
            }
            Err(e) => {
                log::error!("an answer to the head does not encode: {e}");
                return;
            }
        };
        let stream = self.stream.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(e) = write_line(&stream, &line, WRITE_WAIT) {
            log::warn!("an answer to the head was not sent: {e}");
        }
    }
}

/// `value` as one line with its LF. `Code::TooMany` past the contract's
/// limit: the head would refuse the line and close the connection.
fn encode(value: &impl Serialize, message: MessageType) -> Result<Vec<u8>> {
    let mut line = serde_json::to_vec(value).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("cannot encode {}: {e}", message.as_str()),
        )
    })?;
    if line.len() > MAX_LINE_BYTES {
        return Err(Error::new(
            Code::TooMany,
            format!(
                "{} would be {} bytes, past the head socket's limit of {MAX_LINE_BYTES}",
                message.as_str(),
                line.len()
            ),
        ));
    }
    line.push(b'\n');
    Ok(line)
}

fn write_line(mut stream: &UnixStream, line: &[u8], wait: Duration) -> std::io::Result<()> {
    stream.set_write_timeout(Some(wait).filter(|t| !t.is_zero()))?;
    stream.write_all(line)
}

/// The head refused `message`. `contract_mismatch` is
/// `Code::ImageMissing`, `no_pending` and `pair_failed` their codes,
/// anything else `Code::Internal`; the head's text goes
/// along.
fn refused(message: MessageType, e: &ErrorAnswer) -> Error {
    let code = match e.error.code.known() {
        Some(HostCode::ContractMismatch) => {
            let theirs = e
                .contract
                .map_or_else(|| "another".to_owned(), |c| c.to_string());
            return mismatch(&format!(
                "the head speaks host contract {theirs}, this build {CONTRACT}"
            ));
        }
        Some(HostCode::NoPending) => Code::NoPending,
        Some(HostCode::PairFailed) => Code::PairFailed,
        _ => Code::Internal,
    };
    Error::new(
        code,
        format!("the head refused {}: {}", message.as_str(), e.error.text),
    )
}

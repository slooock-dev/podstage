//! Framing of the host contract: the streamer's reading of a request, the
//! service's reading of a streamer line, both sides' reading of a
//! `head.sock` line, and the service's side of one connection ([`Link`]).

use std::collections::BTreeMap;
use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{
    CallType, ErrorAnswer, EventType, HeadCall, HeadRequest, HostCode, MAX_LINE_BYTES, MessageType,
    Request, StreamEvent,
};

/// A request line the streamer does not run: the answer to send, and
/// whether the framing still holds. The two cases are two variants so the
/// caller does not measure the line again.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// Longer than [`MAX_LINE_BYTES`]: the framing is lost. Send the answer
    /// (id 0), then close the connection.
    TooLong(ErrorAnswer),
    /// Within the limit: send the answer; the connection stays open.
    Refused(ErrorAnswer),
}

impl Refusal {
    pub fn answer(&self) -> &ErrorAnswer {
        match self {
            Refusal::TooLong(a) | Refusal::Refused(a) => a,
        }
    }

    pub fn into_answer(self) -> ErrorAnswer {
        match self {
            Refusal::TooLong(a) | Refusal::Refused(a) => a,
        }
    }

    /// The connection closes after the answer.
    pub fn closes(&self) -> bool {
        matches!(self, Refusal::TooLong(_))
    }
}

/// The streamer reads one request line. `Err` holds the answer to send:
/// `id` 0 when the line is too long, no JSON object or has no id from 1;
/// `unknown_message` for a `type` the streamer does not run (a head
/// message included); `bad_request` for a body that does not read, a key
/// the message does not know or null for an optional field, nested objects
/// included. Only a line over the limit closes.
pub fn decode_request(line: &str) -> Result<Request, Refusal> {
    if line.len() > MAX_LINE_BYTES {
        return Err(too_long());
    }
    let sent: Value = serde_json::from_str(line)
        .map_err(|e| Refusal::Refused(bad(0, format!("no JSON: {e}"))))?;
    request_from(sent, |name| runs(MessageType::SESSION, name)).map_err(Refusal::Refused)
}

/// The answer to a line over the limit: id 0, then the connection closes.
fn too_long() -> Refusal {
    let text = format!("line longer than {MAX_LINE_BYTES} bytes");
    Refusal::TooLong(bad(0, text))
}

fn bad(id: u64, text: String) -> ErrorAnswer {
    ErrorAnswer::new(id, HostCode::BadRequest, text)
}

/// Whether a reader that runs `messages` runs the message `name`.
fn runs(messages: &[MessageType], name: &str) -> bool {
    messages.iter().any(|m| m.as_str() == name)
}

/// A request from its JSON value, for a reader that runs the messages
/// `known` accepts; `Err` is the answer to send.
fn request_from<R: DeserializeOwned + Serialize>(
    sent: Value,
    known: impl Fn(&str) -> bool,
) -> Result<R, ErrorAnswer> {
    let id = sent
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0)
        .ok_or_else(|| bad(0, "no request id, an integer from 1".to_owned()))?;
    let Some(name) = sent.get("type").and_then(Value::as_str) else {
        return Err(bad(id, "no message type".to_owned()));
    };
    if !known(name) {
        let text = format!("unknown message {name}");
        return Err(ErrorAnswer::new(id, HostCode::UnknownMessage, text));
    }
    let request: R = serde_json::from_value(sent.clone()).map_err(|e| bad(id, e.to_string()))?;
    let read = serde_json::to_value(&request)
        .map_err(|e| ErrorAnswer::new(id, HostCode::Internal, e.to_string()))?;
    let mut unknown = Vec::new();
    unknown_keys(&sent, &read, "", &mut unknown);
    if unknown.is_empty() {
        Ok(request)
    } else {
        Err(bad(
            id,
            format!("unknown key or null: {}", unknown.join(", ")),
        ))
    }
}

/// Keys of `sent` that the request read back does not write: unknown to
/// the type, or null for a field it leaves out when unset.
fn unknown_keys(sent: &Value, read: &Value, at: &str, out: &mut Vec<String>) {
    match (sent, read) {
        (Value::Object(s), Value::Object(r)) => {
            for (k, v) in s {
                let path = if at.is_empty() {
                    k.clone()
                } else {
                    format!("{at}.{k}")
                };
                match r.get(k) {
                    Some(rv) => unknown_keys(v, rv, &path, out),
                    None => out.push(path),
                }
            }
        }
        (Value::Array(s), Value::Array(r)) => {
            for (i, (v, rv)) in s.iter().zip(r).enumerate() {
                unknown_keys(v, rv, &format!("{at}[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// A line the streamer sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// `ok` true: read `body` as the answer object of the request `id` names.
    Answer {
        id: u64,
        body: Value,
    },
    Failed(ErrorAnswer),
    Event(StreamEvent),
    /// An event this build does not know, by name: ignored, the connection
    /// stays open.
    UnknownEvent(String),
}

/// A streamer line the service does not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineError {
    /// Longer than [`MAX_LINE_BYTES`]: the framing is lost; close the
    /// connection.
    TooLong,
    /// Within the limit but no line of this contract: log it and read the
    /// next line; the connection stays open.
    Unread(String),
}

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LineError::TooLong => write!(f, "line longer than {MAX_LINE_BYTES} bytes"),
            LineError::Unread(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for LineError {}

/// Reads one line from the streamer; unknown keys are ignored, and so are
/// enum values this build does not know. `TooLong` closes the connection;
/// `Unread` (no JSON object, neither event nor answer, or a known event or
/// a failure whose fields do not read) is logged and skipped.
pub fn read_incoming(line: &str) -> Result<Incoming, LineError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(LineError::TooLong);
    }
    read_line(line).map_err(LineError::Unread)
}

/// [`read_incoming`] for a line within the limit.
fn read_line(line: &str) -> Result<Incoming, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("no JSON: {e}"))?;
    if let Some(event) = v.get("event") {
        let name = event_name(event)?;
        if !EventType::ALL.iter().any(|e| e.as_str() == name) {
            return Ok(Incoming::UnknownEvent(name.to_owned()));
        }
        return serde_json::from_value(v)
            .map(Incoming::Event)
            .map_err(|e| format!("event: {e}"));
    }
    answer_from(v)
}

fn event_name(event: &Value) -> Result<&str, String> {
    event
        .as_str()
        .ok_or_else(|| "an event name that is no text".to_owned())
}

/// An answer line: an id and `ok`; a failure's fields must read.
fn answer_from(v: Value) -> Result<Incoming, String> {
    let Some(id) = v.get("id").and_then(Value::as_u64) else {
        return Err("a line with neither event nor id".to_owned());
    };
    match v.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(Incoming::Answer { id, body: v }),
        Some(false) => serde_json::from_value(v)
            .map(Incoming::Failed)
            .map_err(|e| format!("failure answer: {e}")),
        None => Err(format!("answer {id} without ok")),
    }
}

/// A line on `head.sock` as one side reads it (contract note "Head
/// socket"): a request of the other side, an answer to one of its own
/// requests, or an event. `R` is what the reader runs: [`HeadCall`] for the
/// service, [`HeadRequest`] for the head.
#[derive(Debug, Clone, PartialEq)]
pub enum HeadLine<R> {
    /// Run it and answer by its id.
    Request(R),
    /// `ok` true: read `body` as the answer object of the request `id`
    /// names.
    Answer {
        id: u64,
        body: Value,
    },
    Failed(ErrorAnswer),
    /// `head.sock` carries no event at this level: ignored, the connection
    /// stays open.
    UnknownEvent(String),
    /// An answer or event whose fields do not read: logged and skipped,
    /// never answered. Its id is one of the reader's own requests, so an
    /// answer to it would be matched against the other side's requests.
    Unread(String),
}

/// What a caller of `head.sock` does with one line from the head (contract
/// note "Head socket"), from [`read_from_head`] and [`Link::accept`].
#[derive(Debug, Clone, PartialEq)]
pub enum FromHead {
    /// Handle it as [`HeadLine`] says. A [`HeadLine::Request`] here is a
    /// call on a proven connection that sent `subscribe`: run it.
    Line(HeadLine<HeadCall>),
    /// Send this answer, and close the connection after
    /// [`Refusal::TooLong`]: a request line that does not read, a call this
    /// build lacks, or a call on a proven connection that did not send
    /// `subscribe` (`not_subscribed`).
    Answer(Refusal),
    /// A request line, read or not, on a connection whose peer is not
    /// proven to be the head: send nothing and close the connection (notes
    /// "Peer proof", "Head peer rule"). An answer would go to a listener
    /// that may have taken the head's place, and nobody would notice: keep
    /// this outcome.
    Silent,
}

/// A caller reads one line from the head on `link`. The answer to send is
/// the one [`decode_request`] gives (`unknown_message` for a call this
/// build lacks and for any request but a call), or `not_subscribed`
/// ([`Link::accept`]); on an unproven link nothing is sent.
pub fn read_from_head(link: &Link, line: &str) -> FromHead {
    let read = read_head_line(line, |name| {
        CallType::ALL.iter().any(|c| c.as_str() == name)
    });
    match read {
        Ok(HeadLine::Request(call)) => link.accept(call),
        Ok(other) => FromHead::Line(other),
        Err(_) if !link.proven() => FromHead::Silent,
        Err(refusal) => FromHead::Answer(refusal),
    }
}

/// The head reads one line from the service. `Err` holds the answer to
/// send, as [`decode_request`] gives it: `unknown_message` for a message
/// the head does not run (a session message, a call).
pub fn read_from_service(line: &str) -> Result<HeadLine<HeadRequest>, Refusal> {
    read_head_line(line, |name| runs(MessageType::HEAD, name))
}

/// A `head.sock` line: one with `event` is an event, else one with `ok` an
/// answer, else a request of the other side, read as the streamer reads
/// one.
fn read_head_line<R: DeserializeOwned + Serialize>(
    line: &str,
    known: impl Fn(&str) -> bool,
) -> Result<HeadLine<R>, Refusal> {
    if line.len() > MAX_LINE_BYTES {
        return Err(too_long());
    }
    let sent: Value = serde_json::from_str(line)
        .map_err(|e| Refusal::Refused(bad(0, format!("no JSON: {e}"))))?;
    if let Some(event) = sent.get("event") {
        return Ok(match event_name(event) {
            Ok(name) => HeadLine::UnknownEvent(name.to_owned()),
            Err(why) => HeadLine::Unread(why),
        });
    }
    if sent.get("ok").is_some() {
        return Ok(match answer_from(sent) {
            Ok(Incoming::Answer { id, body }) => HeadLine::Answer { id, body },
            Ok(Incoming::Failed(e)) => HeadLine::Failed(e),
            Ok(other) => HeadLine::Unread(format!("not an answer: {other:?}")),
            Err(why) => HeadLine::Unread(why),
        });
    }
    request_from(sent, known)
        .map(HeadLine::Request)
        .map_err(Refusal::Refused)
}

/// The caller's side of one connection, to a streamer or to the head:
/// request ids, the requests still waiting for an answer, the peer proof
/// (contract note "Peer proof") and whether `subscribe` went out. Before
/// [`Link::prove`] only `hello` is sent and no request is answered: a peer
/// that is not proven to be the session's streamer or the head may be a
/// listener bound in its place, and `prepare` carries the input key. One
/// `Link` per connection: a connection of a calling action that never
/// sends `subscribe` leaves the service's subscribed one as it is.
#[derive(Debug, Default)]
pub struct Link {
    proven: bool,
    subscribed: bool,
    last: u64,
    pending: BTreeMap<u64, MessageType>,
}

impl Link {
    pub fn new() -> Self {
        Self::default()
    }

    /// The peer is proven to be this session's streamer, or the head.
    pub fn prove(&mut self) {
        self.proven = true;
    }

    pub fn proven(&self) -> bool {
        self.proven
    }

    /// The id of a new request of `message`, from 1 and unique among the
    /// unanswered ones. `Err` for anything but `hello` before the proof.
    pub fn send(&mut self, message: MessageType) -> Result<u64, String> {
        if !self.proven && message != MessageType::Hello {
            return Err(format!(
                "{} not sent: the peer is not proven to be the session's streamer or the head",
                message.as_str()
            ));
        }
        loop {
            self.last = self.last.wrapping_add(1).max(1);
            if !self.pending.contains_key(&self.last) {
                break;
            }
        }
        self.pending.insert(self.last, message);
        self.subscribed |= message == MessageType::Subscribe;
        Ok(self.last)
    }

    /// A call of the head runs only on a connection that sent `subscribe`
    /// (which needs the proof). A proven connection that did not send it
    /// answers `not_subscribed`; an unproven one answers nothing
    /// ([`FromHead::Silent`]).
    pub fn accept(&self, call: HeadCall) -> FromHead {
        if !self.proven {
            return FromHead::Silent;
        }
        if self.subscribed {
            return FromHead::Line(HeadLine::Request(call));
        }
        let text = format!(
            "{} on a connection that did not send subscribe",
            call.call().as_str()
        );
        let answer = ErrorAnswer::new(call.id(), HostCode::NotSubscribed, text);
        FromHead::Answer(Refusal::Refused(answer))
    }

    /// The request the answer `id` answers, which then waits no more. None
    /// for an id no request waits on (never sent, or answered before): the
    /// caller logs the line and ignores it; the connection stays open.
    pub fn answered(&mut self, id: u64) -> Option<MessageType> {
        self.pending.remove(&id)
    }
}

//! `head.sock`: the service's and the calling actions' connections. Every
//! connection greets with `hello`; the head sends its calls on the
//! connection that subscribed last and is still open, so a calling action
//! (pairing from the CLI, a probe) neither receives a call nor ends the
//! service's subscription.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use podstage_proto::host::{
    CONTRACT, Capabilities, DoneAnswer, ErrorAnswer, Failure, HeadCall, HeadLine, HeadRequest,
    HelloAnswer, HelloRequest, HostCode, MAX_LINE_BYTES, compatible, read_from_service,
};
use podstage_proto::ids::Sid;
use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};

use super::apps::Apps;
use super::pairing;
use super::register::Register;

/// Lines waiting for one connection's writer; a reader that cannot hand
/// over its answer stops reading until the peer reads.
const OUTBOX: usize = 64;

/// Why a call got no answer to relay.
#[derive(Debug)]
pub enum CallError {
    /// No connection subscribed, or it closed before it answered.
    NotSubscribed,
    /// No answer within the wait.
    Timeout,
    /// The service refused: status and text go to Moonlight.
    Failed(Failure),
}

/// What the connections share: the head's state and the open connections.
pub struct Hub {
    pub register: Register,
    pub apps: Apps,
    capabilities: Capabilities,
    conns: Mutex<Conns>,
}

#[derive(Default)]
struct Conns {
    next_conn: u64,
    next_call: u64,
    next_subscription: u64,
    open: HashMap<u64, Conn>,
}

struct Conn {
    outbox: mpsc::Sender<String>,
    /// The order of its `subscribe` among all connections, if it sent one.
    subscribed: Option<u64>,
    calls: HashMap<u64, oneshot::Sender<Result<Value, Failure>>>,
}

impl Hub {
    pub fn new(register: Register, capabilities: Capabilities) -> Hub {
        Hub {
            register,
            apps: Apps::default(),
            capabilities,
            conns: Mutex::new(Conns::default()),
        }
    }

    fn conns(&self) -> std::sync::MutexGuard<'_, Conns> {
        self.conns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends the call `make` builds from its id on the subscribed
    /// connection and waits up to `wait` for the answer object.
    pub async fn call(
        &self,
        make: impl FnOnce(u64) -> HeadCall,
        wait: Duration,
    ) -> Result<Value, CallError> {
        let (tx, rx) = oneshot::channel();
        let (conn, id, outbox) = {
            let mut conns = self.conns();
            let Some((&conn, _)) = conns
                .open
                .iter()
                .filter(|(_, c)| c.subscribed.is_some())
                .max_by_key(|(_, c)| c.subscribed)
            else {
                return Err(CallError::NotSubscribed);
            };
            conns.next_call += 1;
            let id = conns.next_call;
            let Some(open) = conns.open.get_mut(&conn) else {
                return Err(CallError::NotSubscribed);
            };
            open.calls.insert(id, tx);
            (conn, id, open.outbox.clone())
        };
        let line = to_line(&make(id));
        let answered = async {
            outbox
                .send(line)
                .await
                .map_err(|_| CallError::NotSubscribed)?;
            match rx.await {
                Ok(Ok(body)) => Ok(body),
                Ok(Err(failure)) => Err(CallError::Failed(failure)),
                // The connection closed and dropped the call.
                Err(_) => Err(CallError::NotSubscribed),
            }
        };
        let result = tokio::time::timeout(wait, answered)
            .await
            .unwrap_or(Err(CallError::Timeout));
        if result.is_err()
            && let Some(open) = self.conns().open.get_mut(&conn)
        {
            open.calls.remove(&id);
        }
        result
    }

    fn open(&self, outbox: mpsc::Sender<String>) -> u64 {
        let mut conns = self.conns();
        conns.next_conn += 1;
        let id = conns.next_conn;
        conns.open.insert(
            id,
            Conn {
                outbox,
                subscribed: None,
                calls: HashMap::new(),
            },
        );
        id
    }

    /// Forgets the connection; its waiting calls end as not subscribed.
    fn close(&self, conn: u64) {
        self.conns().open.remove(&conn);
    }

    fn subscribe(&self, conn: u64) {
        let mut conns = self.conns();
        conns.next_subscription += 1;
        let order = conns.next_subscription;
        if let Some(open) = conns.open.get_mut(&conn)
            && open.subscribed.is_none()
        {
            open.subscribed = Some(order);
        }
    }

    /// Hands an answer to the call it names; an answer to no waiting call is
    /// logged and dropped.
    fn answered(&self, conn: u64, id: u64, result: Result<Value, Failure>) {
        let waiting = self
            .conns()
            .open
            .get_mut(&conn)
            .and_then(|c| c.calls.remove(&id));
        match waiting {
            Some(tx) => {
                let _ = tx.send(result);
            }
            None => tracing::info!("head.sock: an answer to no waiting call (id {id})"),
        }
    }

    fn hello(&self, hello: &HelloRequest) -> Result<String, String> {
        if compatible(hello.contract) {
            return Ok(to_line(&HelloAnswer {
                id: hello.id,
                ok: true,
                contract: CONTRACT,
                build: format!("podstage-host {}", env!("CARGO_PKG_VERSION")),
                session: Sid::HEAD,
                capabilities: self.capabilities,
                addresses: Vec::new(),
                probe: None,
            }));
        }
        let text = format!(
            "the head speaks host contract {CONTRACT}, the caller {}",
            hello.contract
        );
        let mut refused = ErrorAnswer::new(hello.id, HostCode::ContractMismatch, text);
        refused.contract = Some(CONTRACT);
        Err(to_line(&refused))
    }
}

/// Binds `path` with mode 0600. A socket file no head listens on is
/// replaced; a live one, or a file that is no socket, is refused. The
/// parent folder is not created: it is the mount point the service chose.
pub fn bind(path: &Path) -> Result<UnixListener, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            if std::os::unix::net::UnixStream::connect(path).is_ok() {
                return Err(format!("another head listens on {}", path.display()));
            }
            fs::remove_file(path).map_err(|e| format!("remove {}: {e}", path.display()))?;
        }
        Ok(_) => return Err(format!("{} exists and is no socket", path.display())),
        Err(_) => {}
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("chmod {}: {e}", path.display()))?;
    Ok(listener)
}

/// Removes the socket at exit, if it is still a socket.
pub fn unbind(path: &Path) {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        let _ = fs::remove_file(path);
    }
}

/// Accepts connections until the task is dropped.
pub async fn serve(listener: UnixListener, hub: Arc<Hub>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(connection(stream, hub.clone()));
            }
            Err(e) => {
                tracing::warn!("head.sock: accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// One line as read: the text, a line over the limit, or the end.
enum Read {
    Line(String),
    TooLong,
    End,
}

async fn read_line(reader: &mut BufReader<OwnedReadHalf>, buf: &mut Vec<u8>) -> Read {
    buf.clear();
    let limit = MAX_LINE_BYTES as u64 + 1;
    match reader.take(limit).read_until(b'\n', buf).await {
        Ok(0) | Err(_) => Read::End,
        Ok(_) if buf.last() == Some(&b'\n') => {
            buf.pop();
            Read::Line(String::from_utf8_lossy(buf).into_owned())
        }
        // The limit cut the line: its framing is lost.
        Ok(_) if buf.len() as u64 >= limit => Read::TooLong,
        // The peer closed in the middle of a line.
        Ok(_) => Read::End,
    }
}

async fn connection(stream: UnixStream, hub: Arc<Hub>) {
    let (read, write) = stream.into_split();
    let (outbox, inbox) = mpsc::channel(OUTBOX);
    let writer = tokio::spawn(write_lines(write, inbox));
    let conn = hub.open(outbox.clone());
    let mut reader = BufReader::new(read);
    let mut buf = Vec::new();
    let mut greeted = false;
    loop {
        let line = match read_line(&mut reader, &mut buf).await {
            Read::Line(line) => line,
            Read::TooLong => {
                let text = format!("line longer than {MAX_LINE_BYTES} bytes");
                let refused = ErrorAnswer::new(0, HostCode::BadRequest, text);
                let _ = outbox.send(to_line(&refused)).await;
                break;
            }
            Read::End => break,
        };
        let request = match read_from_service(&line) {
            Ok(HeadLine::Request(request)) => request,
            Ok(HeadLine::Answer { id, body }) => {
                hub.answered(conn, id, Ok(body));
                continue;
            }
            Ok(HeadLine::Failed(failed)) => {
                hub.answered(conn, failed.id, Err(failed.error));
                continue;
            }
            Ok(HeadLine::UnknownEvent(name)) => {
                tracing::info!("head.sock: ignored event {name}");
                continue;
            }
            Ok(HeadLine::Unread(why)) => {
                tracing::info!("head.sock: skipped a line: {why}");
                continue;
            }
            Err(refusal) => {
                let closes = refusal.closes();
                let _ = outbox.send(to_line(refusal.answer())).await;
                if closes {
                    break;
                }
                continue;
            }
        };
        let id = request.id();
        let answer = match request {
            HeadRequest::Hello(hello) => match hub.hello(&hello) {
                Ok(answer) => {
                    greeted = true;
                    answer
                }
                Err(refused) => {
                    let _ = outbox.send(refused).await;
                    break;
                }
            },
            _ if !greeted => {
                let refused = ErrorAnswer::new(id, HostCode::BadRequest, "hello first");
                let _ = outbox.send(to_line(&refused)).await;
                break;
            }
            HeadRequest::Subscribe(_) => {
                hub.subscribe(conn);
                to_line(&DoneAnswer::new(id))
            }
            HeadRequest::DevicesSet(set) => done_or_bad(id, hub.register.set(set.devices)),
            HeadRequest::AppsSet(set) => done_or_bad(id, hub.apps.set(set.apps)),
            HeadRequest::PairPending(_) => to_line(&pairing::pending(hub.register.clients(), id)),
            HeadRequest::PairPin(pin) => {
                // The answer comes once the handshake ended; the connection
                // reads on meanwhile, so answers may pass each other.
                let (hub, outbox) = (hub.clone(), outbox.clone());
                tokio::spawn(async move {
                    let answer =
                        pairing::pin(hub.register.clients(), id, &pin.request, &pin.pin).await;
                    let _ = outbox.send(answer).await;
                });
                continue;
            }
        };
        if outbox.send(answer).await.is_err() {
            break;
        }
    }
    hub.close(conn);
    drop(outbox);
    let _ = writer.await;
}

async fn write_lines(mut write: OwnedWriteHalf, mut inbox: mpsc::Receiver<String>) {
    while let Some(mut line) = inbox.recv().await {
        line.push('\n');
        if write.write_all(line.as_bytes()).await.is_err() {
            break;
        }
    }
    let _ = write.shutdown().await;
}

fn done_or_bad(id: u64, result: Result<(), String>) -> String {
    match result {
        Ok(()) => to_line(&DoneAnswer::new(id)),
        Err(text) => to_line(&ErrorAnswer::new(id, HostCode::BadRequest, text)),
    }
}

/// One JSON line. The contract's types always serialize; a failure would
/// be a bug, answered as `internal`.
pub fn to_line(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| {
        r#"{"id":0,"ok":false,"error":{"code":"internal","status":500,"text":"an answer did not serialize"}}"#
            .to_owned()
    })
}

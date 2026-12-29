//! A stand-in for the head: its side of the head socket
//! (`contracts/host-v2.json`, note "Head socket"), with no Moonlight
//! behind it. The binary `fake-head --socket PATH --contract N` runs it in
//! the dev image; a test runs it on a thread ([`FakeHead::start`]).
//!
//! It binds the socket (mode 0600) and serves several connections at once.
//! `hello` must come first and names the session `_head`; one with
//! another contract is answered `contract_mismatch` and the connection
//! closes. `subscribe` makes its connection the one the test's calls go
//! out on ([`FakeHead::call`]); `devices.set` and `apps.set` are recorded
//! and answered; `pair.pending` answers the list
//! [`FakeHead::pending_with`] set, or, after [`FakeHead::drop_pending`],
//! closes the connection without an answer. `pair.pin` for a request of
//! that list answers what [`FakeHead::pair_with`] set (`no_pending` by
//! default), and a pairing that ended, well or not, takes the request off
//! the list; for any other request it answers `no_pending`. While
//! [`FakeHead::hold_pairing`] holds a `pair.pin`, its handshake runs:
//! another PIN for the same request answers `no_pending`.
//! [`FakeHead::hold_pairing_list`] holds the `devices.set` that follows a
//! `pair.pin` on its connection, unrecorded until released. Answers and failures to the calls are
//! recorded by id.

use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use podstage_proto::Sid;
use podstage_proto::host::{
    Capabilities, DoneAnswer, ErrorAnswer, HeadApp, HeadCall, HeadDevice, HeadLine, HeadRequest,
    HelloAnswer, HostCode, MAX_LINE_BYTES, PairDone, Pending, PendingAnswer, read_from_service,
};
use serde_json::Value;

/// How often the accept loop looks at the stop flag.
const POLL: Duration = Duration::from_millis(10);

/// What the stand-in does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub socket: PathBuf,
    /// The contract major it speaks.
    pub contract: u32,
    /// The session its `hello` names; `_head` for a head.
    pub session: Sid,
}

impl Options {
    pub fn new(socket: &Path, contract: u32) -> Options {
        Options {
            socket: socket.to_path_buf(),
            contract,
            session: Sid::HEAD,
        }
    }
}

/// Reads `--socket PATH --contract N`.
pub fn parse_args(args: &[String]) -> Result<Options, String> {
    let (mut socket, mut contract) = (None, None);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--socket" => socket = Some(PathBuf::from(value)),
            "--contract" => {
                contract = Some(
                    value
                        .parse()
                        .map_err(|_| format!("--contract {value}: no number"))?,
                );
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Options::new(
        &socket.ok_or("--socket is missing")?,
        contract.ok_or("--contract is missing")?,
    ))
}

/// A request that waits for its PIN, for [`FakeHead::pending_with`];
/// fails the test on an address that does not read.
pub fn waiting(request: &str, name: &str, address: &str) -> Pending {
    Pending {
        request: request.to_owned(),
        name: name.to_owned(),
        address: address
            .parse()
            .unwrap_or_else(|e| crate::fail(format!("address {address}: {e}"))),
        since: 1_797_490_000,
    }
}

/// What a `pair.pin` for a waiting request answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pair {
    Done {
        cert: String,
        sha: String,
        name: String,
    },
    Fails(HostCode),
}

#[derive(Default)]
struct Seen {
    requests: Vec<String>,
    devices: Vec<Vec<HeadDevice>>,
    apps: Vec<Vec<HeadApp>>,
    answers: Vec<(u64, Value)>,
    pins: Vec<(String, String)>,
    subscribed: Option<Arc<Mutex<UnixStream>>>,
    subscribes: u32,
}

struct Shared {
    opts: Options,
    seen: Mutex<Seen>,
    pair: Mutex<Pair>,
    pending: Mutex<Vec<Pending>>,
    drop_pending: AtomicBool,
    /// The next `pair.pin` is answered only once this is false again.
    hold: AtomicBool,
    /// A held `pair.pin` waits.
    handshake: AtomicBool,
    /// The request of the held `pair.pin`.
    held_request: Mutex<Option<String>>,
    /// A pairing's `devices.set` waits while this is true.
    hold_list: AtomicBool,
    list_held: AtomicBool,
    stop: Arc<AtomicBool>,
}

impl Shared {
    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn held_request(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.held_request
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Vec<Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn waits(&self, request: &str) -> bool {
        self.pending().iter().any(|p| p.request == request)
    }

    fn finish(&self, request: &str) {
        self.pending().retain(|p| p.request != request);
    }
}

/// The stand-in on a thread: bound once [`FakeHead::start`] returns,
/// stopped (socket removed) on drop.
pub struct FakeHead {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
}

impl FakeHead {
    /// Starts it; fails the test when it cannot bind.
    pub fn start(opts: Options) -> FakeHead {
        if let Some(dir) = opts.socket.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let listener =
            bind(&opts.socket).unwrap_or_else(|e| crate::fail(format!("fake head: {e}")));
        let shared = Arc::new(Shared {
            opts,
            seen: Mutex::new(Seen::default()),
            pair: Mutex::new(Pair::Fails(HostCode::NoPending)),
            pending: Mutex::new(Vec::new()),
            drop_pending: AtomicBool::new(false),
            hold: AtomicBool::new(false),
            handshake: AtomicBool::new(false),
            held_request: Mutex::new(None),
            hold_list: AtomicBool::new(false),
            list_held: AtomicBool::new(false),
            stop: Arc::new(AtomicBool::new(false)),
        });
        let handle = {
            let shared = shared.clone();
            thread::spawn(move || accept(&listener, &shared))
        };
        FakeHead {
            shared,
            handle: Some(handle),
        }
    }

    /// The type of each request so far, in arrival order.
    pub fn requests(&self) -> Vec<String> {
        self.shared.seen().requests.clone()
    }

    /// The request and PIN of each `pair.pin` so far.
    pub fn pins(&self) -> Vec<(String, String)> {
        self.shared.seen().pins.clone()
    }

    /// Each `devices.set` list so far.
    pub fn devices_sets(&self) -> Vec<Vec<HeadDevice>> {
        self.shared.seen().devices.clone()
    }

    /// Each `apps.set` list so far.
    pub fn apps_sets(&self) -> Vec<Vec<HeadApp>> {
        self.shared.seen().apps.clone()
    }

    /// How many `subscribe` it answered.
    pub fn subscribes(&self) -> u32 {
        self.shared.seen().subscribes
    }

    /// What the next `pair.pin` answers.
    pub fn pair_with(&self, pair: Pair) {
        *self
            .shared
            .pair
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = pair;
    }

    /// What `pair.pending` answers.
    pub fn pending_with(&self, pending: Vec<Pending>) {
        *self
            .shared
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = pending;
    }

    /// Whether `pair.pending` gets no answer: its connection closes.
    pub fn drop_pending(&self, drop: bool) {
        self.shared.drop_pending.store(drop, Ordering::SeqCst);
    }

    /// Holds the answer to the next `pair.pin` until
    /// [`FakeHead::release_pairing`].
    pub fn hold_pairing(&self) {
        self.shared.hold.store(true, Ordering::SeqCst);
    }

    pub fn release_pairing(&self) {
        self.shared.hold.store(false, Ordering::SeqCst);
    }

    /// Waits up to `wait` for a held handshake to run: from then on another
    /// `pair.pin` for its request answers `no_pending`.
    pub fn wait_handshake(&self, wait: Duration) -> bool {
        waited(&self.shared.handshake, wait)
    }

    pub fn hold_pairing_list(&self) {
        self.shared.hold_list.store(true, Ordering::SeqCst);
    }

    /// Waits up to `wait` for a pairing's `devices.set` to be held.
    pub fn wait_list_held(&self, wait: Duration) -> bool {
        waited(&self.shared.list_held, wait)
    }

    pub fn release_pairing_list(&self) {
        self.shared.hold_list.store(false, Ordering::SeqCst);
    }

    /// Sends `call` on the connection that subscribed last; fails the test
    /// without one.
    pub fn call(&self, call: &HeadCall) {
        let line = serde_json::to_vec(call).unwrap_or_default();
        self.send_raw(&line);
    }

    /// Sends `line` (an LF is added) on the subscribed connection.
    pub fn send_raw(&self, line: &[u8]) {
        let Some(stream) = self.shared.seen().subscribed.clone() else {
            crate::fail("fake head: no connection subscribed");
        };
        let mut line = line.to_vec();
        line.push(b'\n');
        let _ = stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write_all(&line);
    }

    /// Ends the subscribed connection, as a head that restarts does.
    pub fn drop_subscribed(&self) {
        if let Some(stream) = self.shared.seen().subscribed.take() {
            let _ = stream
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .shutdown(std::net::Shutdown::Both);
        }
    }

    /// The answer (or failure) to call `id`, waiting up to `wait`.
    pub fn answer(&self, id: u64, wait: Duration) -> Option<Value> {
        let deadline = Instant::now() + wait;
        loop {
            let found = self
                .shared
                .seen()
                .answers
                .iter()
                .find(|(got, _)| *got == id)
                .map(|(_, v)| v.clone());
            if found.is_some() || Instant::now() >= deadline {
                return found;
            }
            thread::sleep(POLL);
        }
    }

    /// Waits up to `wait` for a subscribed connection.
    pub fn wait_subscribed(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        while self.shared.seen().subscribed.is_none() {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(POLL);
        }
        true
    }
}

impl Drop for FakeHead {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.drop_subscribed();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(&self.shared.opts.socket);
    }
}

/// Runs the stand-in in the foreground until `stop` is set; the socket
/// is removed then.
pub fn serve(opts: Options, stop: &Arc<AtomicBool>) -> Result<(), String> {
    let listener = bind(&opts.socket)?;
    let shared = Arc::new(Shared {
        opts,
        seen: Mutex::new(Seen::default()),
        pair: Mutex::new(Pair::Fails(HostCode::NoPending)),
        pending: Mutex::new(Vec::new()),
        drop_pending: AtomicBool::new(false),
        hold: AtomicBool::new(false),
        handshake: AtomicBool::new(false),
        held_request: Mutex::new(None),
        hold_list: AtomicBool::new(false),
        list_held: AtomicBool::new(false),
        stop: stop.clone(),
    });
    accept(&listener, &shared);
    let _ = fs::remove_file(&shared.opts.socket);
    Ok(())
}

fn waited(flag: &AtomicBool, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    while !flag.load(Ordering::SeqCst) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(POLL);
    }
    true
}

fn bind(path: &Path) -> Result<UnixListener, String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        let _ = fs::remove_file(path);
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .and_then(|()| listener.set_nonblocking(true))
        .map_err(|e| format!("set up {}: {e}", path.display()))?;
    Ok(listener)
}

fn accept(listener: &UnixListener, shared: &Arc<Shared>) {
    while !shared.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((conn, _)) => {
                let shared = shared.clone();
                thread::spawn(move || connection(conn, &shared));
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(POLL),
            Err(_) => return,
        }
    }
}

fn connection(conn: UnixStream, shared: &Shared) {
    if conn.set_nonblocking(false).is_err() {
        return;
    }
    let Ok(read_half) = conn.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_half);
    let writer = Arc::new(Mutex::new(conn));
    let send = |value: serde_json::Result<Vec<u8>>| {
        if let Ok(mut line) = value {
            line.push(b'\n');
            let _ = writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .write_all(&line);
        }
    };
    let mut greeted = false;
    let mut pairing = false;
    loop {
        let mut buf = Vec::new();
        let limit = u64::try_from(MAX_LINE_BYTES).unwrap_or(u64::MAX) + 2;
        match (&mut reader).take(limit).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        let line = String::from_utf8_lossy(&buf);
        let request = match read_from_service(&line) {
            Ok(HeadLine::Request(request)) => request,
            Ok(HeadLine::Answer { id, mut body }) => {
                if let Value::Object(map) = &mut body {
                    map.insert("ok".to_owned(), Value::Bool(true));
                }
                shared.seen().answers.push((id, body));
                continue;
            }
            Ok(HeadLine::Failed(e)) => {
                let value = serde_json::to_value(&e).unwrap_or(Value::Null);
                shared.seen().answers.push((e.id, value));
                continue;
            }
            Ok(HeadLine::UnknownEvent(_) | HeadLine::Unread(_)) => continue,
            Err(refusal) => {
                let closes = refusal.closes();
                send(serde_json::to_vec(&refusal.into_answer()));
                if closes {
                    return;
                }
                continue;
            }
        };
        shared
            .seen()
            .requests
            .push(request.message().as_str().to_owned());
        let id = request.id();
        if !greeted && !matches!(request, HeadRequest::Hello(_)) {
            let text = "hello is the first request on a connection";
            send(serde_json::to_vec(&ErrorAnswer::new(
                id,
                HostCode::BadRequest,
                text,
            )));
            return;
        }
        match request {
            HeadRequest::Hello(hello) => {
                if hello.contract != shared.opts.contract {
                    let mut e = ErrorAnswer::new(
                        id,
                        HostCode::ContractMismatch,
                        format!(
                            "the head speaks host contract {}, the caller {}",
                            shared.opts.contract, hello.contract
                        ),
                    );
                    e.contract = Some(shared.opts.contract);
                    send(serde_json::to_vec(&e));
                    return;
                }
                greeted = true;
                send(serde_json::to_vec(&HelloAnswer {
                    id,
                    ok: true,
                    contract: shared.opts.contract,
                    build: "fake-head".to_owned(),
                    session: shared.opts.session.clone(),
                    capabilities: Capabilities {
                        codecs: 1,
                        hdr: false,
                        pyrowave: false,
                    },
                    addresses: Vec::new(),
                    probe: None,
                }));
            }
            HeadRequest::Subscribe(_) => {
                {
                    let mut seen = shared.seen();
                    seen.subscribed = Some(writer.clone());
                    seen.subscribes += 1;
                }
                send(serde_json::to_vec(&DoneAnswer::new(id)));
            }
            HeadRequest::DevicesSet(set) => {
                if pairing && shared.hold_list.load(Ordering::SeqCst) {
                    shared.list_held.store(true, Ordering::SeqCst);
                    while shared.hold_list.load(Ordering::SeqCst)
                        && !shared.stop.load(Ordering::SeqCst)
                    {
                        thread::sleep(POLL);
                    }
                }
                shared.seen().devices.push(set.devices);
                send(serde_json::to_vec(&DoneAnswer::new(id)));
            }
            HeadRequest::AppsSet(set) => {
                shared.seen().apps.push(set.apps);
                send(serde_json::to_vec(&DoneAnswer::new(id)));
            }
            HeadRequest::PairPin(pin) => {
                pairing = true;
                shared
                    .seen()
                    .pins
                    .push((pin.request.clone(), pin.pin.clone()));
                let refuse = |text: &str| {
                    let e = ErrorAnswer::new(id, HostCode::NoPending, text);
                    send(serde_json::to_vec(&e));
                };
                if shared.held_request().as_ref() == Some(&pin.request) {
                    refuse("a handshake runs");
                    continue;
                }
                if !shared.waits(&pin.request) {
                    refuse("this pairing request is gone");
                    continue;
                }
                if shared.hold.load(Ordering::SeqCst) {
                    *shared.held_request() = Some(pin.request.clone());
                    shared.handshake.store(true, Ordering::SeqCst);
                    while shared.hold.load(Ordering::SeqCst) && !shared.stop.load(Ordering::SeqCst)
                    {
                        thread::sleep(POLL);
                    }
                    shared.handshake.store(false, Ordering::SeqCst);
                    *shared.held_request() = None;
                }
                let pair = shared
                    .pair
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                if pair != Pair::Fails(HostCode::NoPending) {
                    shared.finish(&pin.request);
                }
                match pair {
                    Pair::Done { cert, sha, name } => {
                        send(serde_json::to_vec(&PairDone::new(id, cert, sha, name)));
                    }
                    Pair::Fails(code) => {
                        send(serde_json::to_vec(&ErrorAnswer::new(id, code, "scripted")));
                    }
                }
            }
            HeadRequest::PairPending(_) => {
                if shared.drop_pending.load(Ordering::SeqCst) {
                    let conn = writer.lock().unwrap_or_else(PoisonError::into_inner);
                    let _ = conn.shutdown(std::net::Shutdown::Both);
                    return;
                }
                let pending = shared
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                send(serde_json::to_vec(&PendingAnswer::new(id, pending)));
            }
        }
    }
}

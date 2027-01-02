//! Helpers shared by the test targets: the service in process on a test
//! world, a socket that answers only `hello`, and raw socket servers for
//! the framing cases.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use podstage_client::{Client, Transport};
use podstage_proto::api::{API_LEVEL, Hello, ROUTES, Route, StartAnswer, StartRequest};
use podstage_proto::{ApiError, Blocker, Code, Sid};
use podstage_service::routes::{Answer, Refusal, Reply, Req};
use podstage_service::{Running, ServeOpts, Shared};
use podstage_testkit::World;
use serde_json::{Value, json};

pub fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

pub fn route(id: &str) -> &'static Route {
    ROUTES
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("no route {id}"))
}

pub fn start_request(name: &str) -> StartRequest {
    serde_json::from_value(json!({ "sandbox": name })).unwrap()
}

/// The host `podstage` with the one sandbox `stream-a`, whose HOME does not
/// exist: its sizes job measures nothing and runs no program.
const CONFIG: &str = "schema = 1\n\n[host]\nname = \"podstage\"\n\n\
    [[sandbox]]\nname = \"stream-a\"\nsteam = false\nport_base = 52000\n";

/// A 1x1 PNG.
pub const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

/// Where the preview stand-in reads its picture.
fn preview_file(shared: &Shared) -> PathBuf {
    shared.ctx.paths.data_dir.join("preview.png")
}

/// The preview of a live session needs a running container; this answers
/// [`PNG`] for any sandbox.
fn preview(shared: &Shared, _: Req) -> Answer {
    let internal = |e: std::io::Error| Refusal::new(Code::Internal, e.to_string());
    let file = std::fs::File::open(preview_file(shared)).map_err(internal)?;
    Reply::file(file, "image/png").map_err(internal)
}

/// A start held by one blocker with two choices.
fn start_blocked(_: &Shared, _: Req) -> Answer {
    let mut blocker = Blocker::new(
        Code::ResolutionNeeded,
        "The sandbox asks for a resolution.",
        vec![StartAnswer::Resolution],
    );
    blocker.choices = Some(vec!["1280x800".to_owned(), "1920x1080".to_owned()]);
    let mut refusal = ApiError::new(Code::Blocked, "The start is held.");
    refusal.blockers = Some(vec![blocker]);
    Err(refusal.into())
}

/// A recorded answer of the service's page tests, which check it against
/// the contract.
fn recorded(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../service/tests/fixtures/three-sandboxes-one-running")
        .join(format!("{name}.json"));
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A doctor report; the real route answers only after a doctor run.
fn doctor(_: &Shared, _: Req) -> Answer {
    Reply::ok(&recorded("doctor"))
}

/// A list of games with every field filled.
fn games(_: &Shared, _: Req) -> Answer {
    Reply::ok(&recorded("games"))
}

/// Folders to adopt with every field filled.
fn adoptable(_: &Shared, _: Req) -> Answer {
    Reply::ok(&recorded("adoptable"))
}

/// The service on its own test world and a client on its unix socket.
/// Stand-ins answer the routes whose real answer needs a session or a
/// doctor run, and the lists whose real answer would be empty here.
pub struct Service {
    pub client: Client,
    pub running: Running,
    pub world: World,
}

pub fn service() -> Service {
    let world = World::new();
    world.config(CONFIG);
    std::fs::create_dir_all(&world.paths().data_dir).unwrap();
    std::fs::write(world.paths().data_dir.join("preview.png"), PNG).unwrap();
    // The state lists sessions: an empty podman.
    world.run().podman();
    let opts = ServeOpts {
        tcp: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
        stand_ins: vec![
            ("play.preview", preview as _),
            ("play.start", start_blocked as _),
            ("setup.doctor", doctor as _),
            ("games.list", games as _),
            ("sandboxes.adoptable", adoptable as _),
        ],
        ..ServeOpts::default()
    };
    let running = podstage_service::start(world.ctx(), opts).expect("start the service");
    let client =
        Client::new(Transport::unix(running.socket())).with_poll_interval(Duration::from_millis(5));
    Service {
        client,
        running,
        world,
    }
}

/// A socket that answers every request with a `Hello`, until dropped; then
/// nothing listens and the file is gone.
pub struct Answering {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Answering {
    pub fn start(socket: &Path) -> Answering {
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(socket).unwrap();
        let hello = Hello {
            product: "podstage".to_owned(),
            version: "0.0.0".to_owned(),
            api: API_LEVEL,
            auth: "none".to_owned(),
            host: "podstage".to_owned(),
            client: None,
            lang: None,
            access_requests: true,
            stream_page: None,
            api_tls: false,
        };
        let body = serde_json::to_vec(&hello).unwrap();
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        answer.extend_from_slice(&body);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(mut conn) = conn else { return };
                read_head(&mut conn);
                let _ = conn.write_all(&answer);
            }
        });
        Answering {
            socket: socket.to_path_buf(),
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Answering {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept so the thread sees the stop and drops the listener.
        let _ = UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

pub fn read_head(conn: &mut impl Read) -> Vec<u8> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && conn.read(&mut byte).unwrap_or(0) == 1 {
        head.push(byte[0]);
    }
    head
}

/// The `Content-Length` of a request head, 0 without one.
fn content_length(head: &str) -> usize {
    head.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse().ok())
        .unwrap_or(0)
}

/// One relayed exchange: the request head and the answer's body.
struct Exchange {
    head: String,
    body: Vec<u8>,
}

/// Every connection on a loopback port relayed to a unix socket, each
/// exchange kept.
pub struct Relay {
    pub base: String,
    seen: Arc<Mutex<Vec<Exchange>>>,
}

impl Relay {
    pub fn heads(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter().map(|e| e.head.clone()).collect()
    }

    /// The body of the last answer, as JSON.
    pub fn last_answer(&self) -> Value {
        let seen = self.seen.lock().unwrap();
        serde_json::from_slice(&seen.last().expect("an answer").body).unwrap()
    }
}

pub fn relay(socket: &Path) -> Relay {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (socket, log) = (socket.to_path_buf(), seen.clone());
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut tcp) = conn else { return };
            let head = read_head(&mut tcp);
            let text = String::from_utf8_lossy(&head).into_owned();
            let mut body = vec![0u8; content_length(&text)];
            tcp.read_exact(&mut body).unwrap();
            let mut unix = UnixStream::connect(&socket).unwrap();
            unix.write_all(&head).unwrap();
            unix.write_all(&body).unwrap();
            let mut answer = Vec::new();
            unix.read_to_end(&mut answer).unwrap();
            // Logged before the client gets the answer, so a test reads it
            // as soon as its call returns.
            let split = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            log.lock().unwrap().push(Exchange {
                head: text,
                body: answer[split + 4..].to_vec(),
            });
            tcp.write_all(&answer).unwrap();
        }
    });
    Relay { base, seen }
}

/// A server that sends `answer` to every request and keeps the connection open.
pub fn one_shot(dir: &Path, answer: &'static [u8]) -> PathBuf {
    let socket = dir.join("raw.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { return };
            read_head(&mut conn);
            let _ = conn.write_all(answer);
            thread::sleep(Duration::from_secs(30));
        }
    });
    socket
}

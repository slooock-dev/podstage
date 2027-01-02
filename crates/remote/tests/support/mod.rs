//! A host that answers from a closure, a stand-in for `podstage-play` and
//! the client's folders in a temporary directory.

#![allow(dead_code)]

pub mod client;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use podstage_client::{Client, Transport};
use podstage_core::run::{Cmd, Outcome, Runner, Stream, SystemRunner};
use podstage_proto::Mac;
use podstage_proto::api::{API_LEVEL, StreamMode};
use podstage_remote::paths::Dirs;
use podstage_remote::play::Player;
use podstage_remote::screens::Env;
use podstage_testkit::contract::answer_off;
use podstage_testkit::tls::{Conn, Identity};
use serde_json::{Value, json};

/// The bound of every wait of a test.
pub const WAIT: Duration = podstage_testkit::wait::LIVENESS;
pub const PAUSE: Duration = Duration::from_millis(10);

const TICKET: &str = include_str!("../../../play/tests/fixtures/ticket.json");

#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    pub path: String,
    /// Behind the "?", empty without one.
    pub query: String,
    pub auth: Option<String>,
    pub body: Value,
    /// It came over TLS.
    pub tls: bool,
}

pub struct Answer {
    pub status: u16,
    pub headers: String,
    pub body: Vec<u8>,
}

pub fn ok(body: Value) -> Answer {
    reply(200, body)
}

pub fn reply(status: u16, body: Value) -> Answer {
    Answer {
        status,
        headers: String::new(),
        body: serde_json::to_vec(&body).expect("json"),
    }
}

pub fn refuse(status: u16, code: &str, extra: Value) -> Answer {
    let mut error = json!({"code": code, "detail": "refused by the test"});
    if let (Some(all), Value::Object(extra)) = (error.as_object_mut(), extra) {
        all.extend(extra);
    }
    reply(status, json!({ "error": error }))
}

/// What a TLS client meets: none is a host that speaks http alone.
type Shown = Arc<Mutex<Option<Arc<Identity>>>>;

pub struct FakeHost {
    pub base: String,
    identity: Shown,
    /// TLS clients a host without an identity met.
    turned_away: Arc<AtomicUsize>,
    log: Arc<Mutex<Vec<Req>>>,
    /// Success answers off the contract; reported when the host goes, as a
    /// panic of its server thread would be lost.
    off: Arc<Mutex<Vec<String>>>,
}

impl Drop for FakeHost {
    fn drop(&mut self) {
        let off = self.off.lock().expect("off").join("\n");
        if !off.is_empty() && !std::thread::panicking() {
            panic!("{off}");
        }
    }
}

impl FakeHost {
    pub fn start(answer: impl Fn(&Req) -> Answer + Send + Sync + 'static) -> FakeHost {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let log: Arc<Mutex<Vec<Req>>> = Arc::default();
        let off: Arc<Mutex<Vec<String>>> = Arc::default();
        let (seen, found) = (log.clone(), off.clone());
        let answer = Arc::new(answer);
        let (identity, turned_away) = (Shown::default(), Arc::new(AtomicUsize::new(0)));
        let (shown, away) = (identity.clone(), turned_away.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (seen, found, answer) = (seen.clone(), found.clone(), answer.clone());
                let (shown, away) = (shown.clone(), away.clone());
                std::thread::spawn(move || {
                    let shown = shown.lock().expect("identity").clone();
                    if let Some(conn) = accept(stream, shown.as_deref(), &away) {
                        serve(conn, &seen, &found, answer.as_ref());
                    }
                });
            }
        });
        FakeHost {
            base,
            identity,
            turned_away,
            log,
            off,
        }
    }

    /// TLS clients meet `identity` from now on.
    pub fn show(&self, identity: Option<&Arc<Identity>>) {
        *self.identity.lock().expect("identity") = identity.cloned();
    }

    pub fn turned_away(&self) -> usize {
        self.turned_away.load(Ordering::SeqCst)
    }

    /// The requests that came in plain http.
    pub fn plain(&self) -> Vec<Req> {
        self.requests().into_iter().filter(|r| !r.tls).collect()
    }

    pub fn requests(&self) -> Vec<Req> {
        self.log.lock().expect("log").clone()
    }

    pub fn count(&self, path: &str) -> usize {
        self.requests().iter().filter(|r| r.path == path).count()
    }

    pub fn last(&self, path: &str) -> Req {
        let all = self.requests();
        all.into_iter()
            .rev()
            .find(|r| r.path == path)
            .unwrap_or_else(|| panic!("no request of {path}"))
    }

    pub fn client(&self) -> Client {
        Client::new(Transport::tcp(&self.base, "test-token").expect("transport"))
            .with_poll_interval(PAUSE)
    }
}

/// The connection as the web port takes it; a TLS client of a host that
/// speaks http alone gets that one's bare 400.
fn accept(stream: TcpStream, identity: Option<&Identity>, away: &AtomicUsize) -> Option<Conn> {
    let _ = stream.set_read_timeout(Some(WAIT));
    let mut first = [0u8; 1];
    let tls = stream
        .peek(&mut first)
        .is_ok_and(|n| n == 1 && first[0] == 0x16);
    if tls && identity.is_none() {
        away.fetch_add(1, Ordering::SeqCst);
        let mut stream = stream;
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        let _ = stream.read_to_end(&mut Vec::new());
        return None;
    }
    Conn::accept(stream, identity).ok()
}

fn serve(
    mut conn: Conn,
    log: &Mutex<Vec<Req>>,
    off: &Mutex<Vec<String>>,
    answer: &dyn Fn(&Req) -> Answer,
) {
    let tls = conn.is_tls();
    let mut reader = BufReader::new(&mut conn);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return;
    };
    let (method, path) = (method.to_owned(), path.to_owned());
    let (mut length, mut auth) = (0usize, None);
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse().unwrap_or(0),
                "authorization" => auth = Some(value.trim().to_owned()),
                _ => {}
            }
        }
    }
    let mut body = vec![0; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let (path, query) = path.split_once('?').unwrap_or((&path, ""));
    let request = Req {
        method,
        path: path.to_owned(),
        query: query.to_owned(),
        auth,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        tls,
    };
    log.lock().expect("log").push(request.clone());
    let a = answer(&request);
    // Status 0: the host drops the request.
    if a.status == 0 {
        return;
    }
    if request.path.starts_with("/api/")
        && let Ok(body) = serde_json::from_slice::<Value>(&a.body)
        && let Some(found) = answer_off(&request.method, &request.path, a.status, &body)
    {
        off.lock().expect("off").push(found);
    }
    let head = format!(
        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
        a.status,
        a.body.len(),
        a.headers
    );
    let _ = conn.write_all(head.as_bytes());
    let _ = conn.write_all(&a.body);
    conn.finish();
}

pub fn sandbox(name: &str, allowed: bool, blockers: Value) -> Value {
    json!({
        "name": name, "steam": true, "surface": "bigpicture",
        "resolution": "1280x800@60", "dynamic_resolution": false,
        "status": "ready", "blockers": blockers, "allowed": allowed, "steam_login": false,
    })
}

pub fn session(name: &str) -> Value {
    json!({
        "sandbox": name, "container": format!("podstage-{name}"), "foreign": false,
        "status": "running", "kind": "library", "origin": "device", "since": 1,
        "surface": "bigpicture", "steam": true, "resolution": "1280x800@60",
        "game": null, "perf": null, "preview": "off", "desktop_steam": false,
        "desktop_games": [], "refused": [], "saves_elsewhere": [], "login": false,
        "stream": null, "quality": null, "first_frame": false, "launch": null,
        "mouse_keyboard": true, "lan": null,
    })
}

pub fn state(sessions: Vec<Value>, sandboxes: Vec<Value>) -> Value {
    json!({
        "sessions": sessions, "sandboxes": sandboxes, "jobs": [], "config_rev": 1,
        "limits": {"max_sessions": 2, "running": 0},
        "host": {"name": "podstage", "load": null, "up": true, "port": 47800,
                 "mouse_keyboard": true, "fps_millihz": false, "library": false,
                 "own_guide": false, "sealed": false, "beside": false,
                 "steam_orders": false, "hdr": false, "stream_game": false},
        "old_config_present": false, "hint": false, "caller": "device",
        "right": "manage",
    })
}

pub fn hello() -> Value {
    json!({
        "product": "podstage", "version": "0.11.0", "api": API_LEVEL, "auth": "token",
        "host": "podstage", "client": null, "lang": "en", "access_requests": false,
    })
}

pub fn done_job() -> Value {
    json!({
        "id": "j1", "lane": "session:stream-a", "kind": "play.start",
        "sandbox": "stream-a", "state": "done", "progress": null, "log": [],
        "result": {}, "blockers": [], "error": null, "code": null, "extra": {},
        "started": 1, "finished": 2,
    })
}

pub fn ticket() -> Value {
    serde_json::from_str(TICKET).expect("fixture")
}

pub const FINISH: &str = "/api/v1/session/finish-login";

pub const CHECK: &str = "/api/v1/session/check";

/// `play.check` for a sandbox whose Steam is signed in, or not yet.
pub fn check(signed_in: bool) -> Value {
    let blockers = if signed_in {
        json!([])
    } else {
        json!([{"code": "no_login", "detail": "", "answers": []}])
    };
    json!({ "blockers": blockers })
}

/// The routes of a host where `stream-a` starts and streams; `running`
/// says whether its session already runs.
pub fn plain(running: bool) -> impl Fn(&Req) -> Answer + Send + Sync + 'static {
    move |r| {
        let sessions = if running {
            vec![session("stream-a")]
        } else {
            vec![]
        };
        match r.path.as_str() {
            "/api/v1/hello" => ok(hello()),
            "/api/v1/state" => ok(state(sessions, vec![sandbox("stream-a", true, json!([]))])),
            CHECK => ok(check(true)),
            "/api/v1/session/start" | "/api/v1/session/stop" | "/api/v1/session/login" => {
                reply(202, json!({"job": "j1"}))
            }
            // The session is a regular one.
            FINISH => refuse(409, "not_running", json!({})),
            "/api/v1/jobs/j1" => ok(done_job()),
            "/api/v1/session/stream" => ok(ticket()),
            _ => refuse(404, "not_found", json!({})),
        }
    }
}

/// [`plain`] with a running login session of `stream-a`: the state marks
/// it `login` until `finish`, which answers `finish-login`, takes the job,
/// as the host replaces the login session then.
pub fn login_plain(
    finish: impl Fn() -> Answer + Send + Sync + 'static,
) -> impl Fn(&Req) -> Answer + Send + Sync + 'static {
    let finished = AtomicBool::new(false);
    move |r| match r.path.as_str() {
        FINISH => {
            let answer = finish();
            if answer.status == 202 {
                finished.store(true, Ordering::Release);
            }
            answer
        }
        "/api/v1/state" => {
            let mut entry = session("stream-a");
            entry["login"] = json!(!finished.load(Ordering::Acquire));
            ok(state(
                vec![entry],
                vec![sandbox("stream-a", true, json!([]))],
            ))
        }
        _ => plain(true)(r),
    }
}

/// Starts nothing: the sign-in page's host search finds no `avahi-browse`.
pub struct NoPrograms;

impl Runner for NoPrograms {
    fn run_lines(&self, _: &Cmd, _: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        Outcome::NotFound
    }

    fn spawn_detached(&self, _: &Cmd) -> Result<u32, podstage_core::error::Error> {
        Err(podstage_core::error::Error::new(
            podstage_proto::Code::NotFound,
            "nothing starts in a test",
        ))
    }
}

/// The client's folders and its `podstage-play`, in a temporary directory.
pub struct Home {
    dir: tempfile::TempDir,
    /// The magic packets its clients sent, by the address each is for.
    pub woken: Arc<Mutex<Vec<Mac>>>,
}

impl Home {
    /// `script` is what the stand-in runs, with `$2` the ticket file and
    /// `$dir` the folder of this script.
    pub fn new(script: &str) -> Home {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("run")).expect("run folder");
        std::fs::create_dir_all(dir.path().join("bin")).expect("bin folder");
        std::fs::write(dir.path().join("run/play.sh"), script).expect("script");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/podstage-play");
        std::os::unix::fs::symlink(fixture, dir.path().join("bin/podstage-play")).expect("link");
        Home {
            dir,
            woken: Arc::default(),
        }
    }

    /// The folder the script is in.
    pub fn run(&self) -> PathBuf {
        self.dir.path().join("run")
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.run().join(name)).unwrap_or_default()
    }

    pub fn dirs(&self) -> Dirs {
        let run = self.run();
        Dirs::new(self.dir.path(), None, None, run.to_str())
    }

    pub fn player(&self) -> Player {
        Player::new(
            Some(self.dir.path().join("bin/podstage-play")),
            Arc::new(SystemRunner),
            self.dirs().runtime,
        )
    }

    pub fn env(&self) -> Env {
        let woken = self.woken.clone();
        Env {
            dirs: self.dirs(),
            runner: Arc::new(NoPrograms),
            player: self.player(),
            mode: StreamMode {
                width: 1280,
                height: 800,
                fps: 60,
            },
            fps_millihz: None,
            hdr: false,
            lang: "en".to_owned(),
            device_name: "tablet".to_owned(),
            pause: PAUSE,
            home: self.dir.path().join("home"),
            appimage: None,
            applications: None,
            steams_pad: false,
            by_steam: false,
            mdns: None,
            wake: Box::new(move |mac| woken.lock().expect("woken").push(mac)),
        }
    }
}

/// The lines of a stream that ends for `reason`.
pub fn ends(reason: &str) -> String {
    format!(
        "echo '{{\"event\":\"connected\"}}'\necho '{{\"event\":\"ended\",\"reason\":\"{reason}\",\"detail\":\"\"}}'\n"
    )
}

/// Polls `ready` until it holds, within the liveness bound.
pub fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < end, "waited too long: {what}");
        std::thread::sleep(PAUSE);
    }
}

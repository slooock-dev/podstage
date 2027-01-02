//! A small HTTP server over the `web/` folder of the tree with canned API
//! answers, and headless Chromium that loads a page from it and returns the
//! rendered document. It serves the product CSP, so a page that breaks it
//! fails here as in the product. Script errors end up in the document as
//! `data-errors`; `Page::dom` panics on them.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use podstage_service::server::CSP;
use podstage_testkit::browser::dump_dom;
use podstage_testkit::contract::{answer_off, request_off};
use serde_json::{Value, json};

fn on_contract(method: &str, path: &str, status: u16, body: &Value) {
    if let Some(off) = answer_off(method, path, status, body) {
        panic!("{off}");
    }
}

/// The `web/` folder of this tree.
fn web_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web")
}

/// A recorded answer under `tests/fixtures`; [`Site::answer`] checks what
/// it serves against the contract. The client's tests read three of them
/// too (`three-sandboxes-one-running/{doctor,games,adoptable}.json`, in
/// `crates/client/tests/support`): a rename here fails them.
pub fn fixture(scenario: &str, name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tests/fixtures/{scenario}/{name}.json"));
    serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture json")
}

#[derive(Default)]
struct Shared {
    routes: HashMap<String, (u16, Value)>,
    queued: HashMap<String, Vec<(u16, Value)>>,
    script: String,
    signed_out: bool,
    log: Vec<(String, String, String)>,
    /// Requests the page sent off the contract; reported when the site
    /// goes, as a panic of its server thread would be lost.
    off: Vec<String>,
}

pub struct Site {
    port: u16,
    shared: Arc<Mutex<Shared>>,
}

impl Drop for Site {
    fn drop(&mut self) {
        let off = lock(&self.shared).off.join("\n");
        if !off.is_empty() && !thread::panicking() {
            panic!("{off}");
        }
    }
}

fn lock(s: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Site {
    /// `hello` of the one-sandbox scenario; `state` of `scenario`.
    pub fn new(scenario: &str) -> Site {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let served = shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let served = served.clone();
                thread::spawn(move || handle(stream, &served));
            }
        });
        let site = Site { port, shared };
        site.answer("GET", "/api/v1/hello", 200, fixture("one-sandbox", "hello"));
        site.answer("GET", "/api/v1/state", 200, fixture(scenario, "state"));
        site
    }

    /// What `path` answers; one with a query is asked before the one without.
    /// Panics on a success body that is no object of the route's answer: a
    /// page tested over such a body proves nothing about the product.
    pub fn answer(&self, method: &str, path: &str, status: u16, body: Value) {
        let route = path.split('?').next().unwrap_or(path);
        on_contract(method, route, status, &body);
        self.answer_partial(method, path, status, body);
    }

    /// An answer that holds only what a test needs.
    pub fn answer_partial(&self, method: &str, path: &str, status: u16, body: Value) {
        lock(&self.shared)
            .routes
            .insert(format!("{method} {path}"), (status, body));
    }

    /// Answers in order; the last one repeats.
    pub fn answer_queue(&self, method: &str, path: &str, answers: Vec<(u16, Value)>) {
        for (status, body) in &answers {
            on_contract(method, path, *status, body);
        }
        lock(&self.shared)
            .queued
            .insert(format!("{method} {path}"), answers);
    }

    /// Script run on every page before its modules (an external file, so
    /// the CSP lets it in). `after(ms, selector)` clicks, once the selector
    /// matches; see [`PRELUDE`].
    pub fn script(&self, script: &str) {
        lock(&self.shared).script = script.to_owned();
    }

    /// `/` redirects to the sign-in page, as for a browser without a session.
    pub fn signed_out(&self) {
        lock(&self.shared).signed_out = true;
    }

    /// Requests seen, as `(method, path with query, body)`.
    pub fn requests(&self) -> Vec<(String, String, String)> {
        lock(&self.shared).log.clone()
    }

    /// The bodies sent to `method path`, as JSON.
    pub fn sent(&self, method: &str, path: &str) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|(m, p, _)| m == method && p == path)
            .map(|(_, _, b)| serde_json::from_str(&b).unwrap_or(json!(null)))
            .collect()
    }

    /// The address of `path` on this site, for a live page.
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// The document of `path` after `budget_ms` of virtual time.
    pub fn dom(&self, path: &str, budget_ms: u32) -> String {
        let dom = dump_dom(&format!("http://127.0.0.1:{}{path}", self.port), budget_ms);
        assert!(dom.contains("<body"), "no document: {dom}");
        if let Some(at) = dom.find("data-errors=\"") {
            panic!("script errors: {}", &dom[at..(at + 400).min(dom.len())]);
        }
        if let Some(at) = dom.find("data-waiting=\"") {
            panic!("a step never found {}", &dom[at..(at + 200).min(dom.len())]);
        }
        dom
    }
}

/// Virtual time stands still while a fetch is pending and otherwise runs
/// with the real time the page works (module compile, rendering): a step
/// offset alone is a real-time bound, and a stalled page is not drawn yet
/// when it passes. A hold is a fetch of [`HOLD`] that the fixture answers
/// after a few real milliseconds; while one is pending the page works and
/// no timer moves. The page holds until its modules ran and no fetch of
/// its own is in flight for `QUIET` rounds; each step (`after`, and every
/// `setTimeout` of the test's script) holds that way after it ran, and
/// `after` first holds until its selector matches. A hold gives up after
/// `ROUNDS` rounds (seconds of real time) and virtual time runs on: a
/// control that only an app timer draws then still appears, and one that
/// never appears stays in `data-waiting`, which `dom` fails on.
const PRELUDE: &str = r#"
function note(e) {
  const root = document.documentElement;
  root.dataset.errors = (root.dataset.errors || "") + String(e) + "; ";
}
window.addEventListener("error", (e) => note(e.message));
document.addEventListener("securitypolicyviolation", (e) => note(`CSP ${e.violatedDirective}`));
window.addEventListener("unhandledrejection", (e) => note(e.reason));
const appFetch = window.fetch.bind(window);
let inflight = 0;
window.fetch = (...args) => {
  inflight++;
  const answer = appFetch(...args);
  const done = () => { inflight--; };
  answer.then(done, done);
  return answer;
};
const ROUNDS = 1000, QUIET = 3;
async function settle(busy) {
  let quiet = 0;
  for (let i = 0; i < ROUNDS; i++) {
    if (busy() || inflight > 0) quiet = 0;
    else if (++quiet > QUIET) return true;
    await appFetch("/__hold", { cache: "no-store" });
  }
  return false;
}
settle(() => document.readyState !== "complete");
const step = (fn, ms) => setTimeout(async () => { fn(); await settle(() => false); }, ms);
window.after = (ms, selector) => setTimeout(async () => {
  const found = () => document.querySelector(selector);
  const root = document.documentElement;
  if (!await settle(() => !found())) {
    root.dataset.waiting = selector;
    while (!found()) await new Promise((r) => setTimeout(r, 50));
    delete root.dataset.waiting;
  }
  found().click();
  await settle(() => false);
}, ms);
"#;

/// The path of a hold, see [`PRELUDE`]; not logged as a request.
const HOLD: &str = "/__hold";

fn handle(stream: TcpStream, shared: &Mutex<Shared>) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
            break;
        }
        if let Some((k, v)) = header.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    let _ = reader.read_exact(&mut body);
    let (status, mime, bytes) = respond(shared, &method, &target, &body);
    let mut out = stream;
    let location = if status == 302 {
        "Location: /login\r\n"
    } else {
        ""
    };
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n{location}\
         Content-Security-Policy: {CSP}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    let _ = out.write_all(head.as_bytes());
    let _ = out.write_all(&bytes);
}

fn respond(
    shared: &Mutex<Shared>,
    method: &str,
    target: &str,
    body: &[u8],
) -> (u16, &'static str, Vec<u8>) {
    let path = target.split('?').next().unwrap_or(target);
    if path == HOLD {
        thread::sleep(std::time::Duration::from_millis(10));
        return (204, "text/plain", Vec::new());
    }
    let mut s = lock(shared);
    s.log.push((
        method.to_owned(),
        target.to_owned(),
        String::from_utf8_lossy(body).into_owned(),
    ));
    if path.starts_with("/api/") {
        if let Some(off) = request_off(method, path, body) {
            s.off.push(off);
        }
        let key = format!("{method} {path}");
        let queued = s.queued.get_mut(&key).map(|q| {
            if q.len() > 1 {
                q.remove(0)
            } else {
                q[0].clone()
            }
        });
        let (status, value) = queued
            .or_else(|| s.routes.get(&format!("{method} {target}")).cloned())
            .or_else(|| s.routes.get(&key).cloned())
            .unwrap_or((404, json!({"error": {"code": "not_found", "detail": ""}})));
        return (status, "application/json", value.to_string().into_bytes());
    }
    if path == "/__test.js" {
        let js = format!("{PRELUDE}{{ const setTimeout = step;\n{}\n}}", s.script);
        return (200, "text/javascript", js.into_bytes());
    }
    if path == "/" && s.signed_out {
        return (302, "text/plain", Vec::new());
    }
    let file = match path {
        "/" => "index.html".to_owned(),
        "/login" | "/local" => "login.html".to_owned(),
        p if p.starts_with("/i/") => "invite.html".to_owned(),
        p => p.strip_prefix("/static/").unwrap_or("").to_owned(),
    };
    let Ok(bytes) = std::fs::read(web_dir().join(&file)) else {
        return (404, "text/plain", Vec::new());
    };
    let mime = match file.rsplit_once('.').map(|(_, e)| e) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css",
        Some("mjs") => "text/javascript",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    };
    if file.ends_with(".html") {
        let text = String::from_utf8_lossy(&bytes)
            .replace("{{code}}", "ABCD2345")
            .replace("{{host}}", "192.168.1.50:47800")
            .replacen("<head>", "<head><script src=\"/__test.js\"></script>", 1);
        return (200, mime, text.into_bytes());
    }
    (200, mime, bytes)
}

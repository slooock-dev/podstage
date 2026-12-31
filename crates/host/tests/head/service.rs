//! A stand-in for the service on `head.sock`: blocking JSON lines, its own
//! request ids, the head's calls queued as they arrive.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub struct Service {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next: u64,
    calls: VecDeque<Value>,
}

impl Service {
    /// Connects (waiting for the socket) and sends no line.
    pub fn raw(socket: &Path) -> Service {
        let until = podstage_testkit::wait::deadline();
        let conn = loop {
            match UnixStream::connect(socket) {
                Ok(conn) => break conn,
                Err(e) if Instant::now() < until => {
                    let _ = e;
                    thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("connect {}: {e}", socket.display()),
            }
        };
        let writer = conn.try_clone().unwrap();
        Service {
            reader: BufReader::new(conn),
            writer,
            next: 0,
            calls: VecDeque::new(),
        }
    }

    /// Connects and greets: the answer must name the session `_head`.
    pub fn connect(socket: &Path) -> Service {
        let mut s = Service::raw(socket);
        let hello = s.request("hello", json!({"contract": 3, "peer": "service"}));
        assert_eq!(hello["ok"], true, "{hello}");
        assert_eq!(hello["session"], "_head", "{hello}");
        s
    }

    /// Connects, greets and subscribes.
    pub fn subscribed(socket: &Path) -> Service {
        let mut s = Service::connect(socket);
        let done = s.request("subscribe", json!({}));
        assert_eq!(done["ok"], true, "{done}");
        s
    }

    pub fn send_line(&mut self, line: &str) {
        self.writer.write_all(line.as_bytes()).unwrap();
        self.writer.write_all(b"\n").unwrap();
    }

    /// [`Service::send_line`] for a line the head closes on before it is
    /// written whole (one over the limit): a write that meets the closed
    /// socket ends the send, the head's answer stays readable.
    pub fn send_cut_line(&mut self, line: &str) {
        for part in [line.as_bytes(), b"\n"] {
            match self.writer.write_all(part) {
                Err(e) if e.kind() == ErrorKind::BrokenPipe => return,
                written => written.unwrap(),
            }
        }
    }

    /// Sends one request and returns its answer; calls that arrive first are
    /// queued for [`Service::next_call`].
    pub fn request(&mut self, kind: &str, body: Value) -> Value {
        self.next += 1;
        let id = self.next;
        let mut line = body;
        line["id"] = json!(id);
        line["type"] = json!(kind);
        self.send_line(&line.to_string());
        self.answer_to(id, Duration::from_secs(90))
            .unwrap_or_else(|| panic!("no answer to {kind}"))
    }

    /// The answer with `id`, queuing calls; None when the connection closes
    /// or `wait` passes.
    pub fn answer_to(&mut self, id: u64, wait: Duration) -> Option<Value> {
        let until = Instant::now() + wait;
        loop {
            let left = until.checked_duration_since(Instant::now())?;
            let line = self.read_line(left)?;
            if line.get("type").is_some() && line.get("ok").is_none() {
                self.calls.push_back(line);
            } else if line["id"] == id {
                return Some(line);
            }
        }
    }

    pub fn devices(&mut self, devices: Vec<Value>) -> Value {
        self.request("devices.set", json!({ "devices": devices }))
    }

    pub fn apps(&mut self, apps: Vec<Value>) -> Value {
        self.request("apps.set", json!({ "apps": apps }))
    }

    /// The next call of the head within `wait`.
    pub fn next_call(&mut self, wait: Duration) -> Option<Value> {
        if let Some(call) = self.calls.pop_front() {
            return Some(call);
        }
        let until = Instant::now() + wait;
        loop {
            let left = until.checked_duration_since(Instant::now())?;
            let line = self.read_line(left)?;
            if line.get("type").is_some() && line.get("ok").is_none() {
                return Some(line);
            }
        }
    }

    pub fn reply(&mut self, answer: Value) {
        self.send_line(&answer.to_string());
    }

    /// One line within `wait`, as JSON; None on timeout or a closed connection.
    pub fn read_line(&mut self, wait: Duration) -> Option<Value> {
        self.reader
            .get_ref()
            .set_read_timeout(Some(wait.max(Duration::from_millis(1))))
            .unwrap();
        let mut buf = String::new();
        match self.reader.read_line(&mut buf) {
            Ok(0) => None,
            Ok(_) => Some(serde_json::from_str(&buf).unwrap_or_else(|e| panic!("{e}: {buf}"))),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => None,
            Err(e) => panic!("read: {e}"),
        }
    }

    /// Whether the head closed the connection (EOF within `wait`).
    pub fn closed(&mut self, wait: Duration) -> bool {
        self.reader.get_ref().set_read_timeout(Some(wait)).unwrap();
        let mut buf = String::new();
        matches!(self.reader.read_line(&mut buf), Ok(0))
    }
}

/// A `HeadDevice` with every app or the listed ones.
pub fn device(id: &str, name: &str, ml: &super::moonlight::Moonlight, apps: Value) -> Value {
    json!({
        "id": id,
        "name": name,
        "cert_sha256": ml.fingerprint,
        "cert": ml.cert_pem,
        "apps": apps,
    })
}

/// A `HeadApp`, streamed by `streaming` (a certificate fingerprint) if set.
pub fn app(app_id: i32, title: &str, streaming: Option<&str>) -> Value {
    let mut app = json!({"app_id": app_id, "title": title, "running": streaming.is_some()});
    if let Some(device) = streaming {
        app["streaming"] = json!(device);
    }
    app
}

/// A successful `PrepareAnswer` to `call`.
pub fn prepared(call: &Value, rtsp_port: u16) -> Value {
    json!({"id": call["id"], "ok": true, "rtsp_port": rtsp_port, "resumed": false})
}

/// A failure answer to `call`.
pub fn failed(call: &Value, code: &str, status: u16, text: &str) -> Value {
    json!({
        "id": call["id"],
        "ok": false,
        "error": {"code": code, "status": status, "text": text},
    })
}

//! Helpers shared by the test targets.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use podstage_client::{Client, Transport};
use podstage_proto::Sid;
use podstage_proto::api::StartRequest;
use podstage_testkit::fixture_service::Running;
use serde_json::json;

pub fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

/// A fixture service of `scenario` and a client on its socket.
pub struct Fixture {
    pub _dir: tempfile::TempDir,
    pub service: Running,
    pub client: Client,
}

pub fn fixture(scenario: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("api.sock");
    let service = Running::start(&socket, scenario).unwrap();
    let client = Client::new(Transport::unix(&socket)).with_poll_interval(Duration::from_millis(5));
    Fixture {
        _dir: dir,
        service,
        client,
    }
}

pub fn start_request(name: &str) -> StartRequest {
    serde_json::from_value(json!({ "sandbox": name })).unwrap()
}

pub fn read_head(conn: &mut impl Read) -> Vec<u8> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && conn.read(&mut byte).unwrap_or(0) == 1 {
        head.push(byte[0]);
    }
    head
}

/// Relays every connection on a loopback port to `socket`, keeping the
/// request head each connection sent.
pub fn relay(socket: &Path) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (socket, log) = (socket.to_path_buf(), seen.clone());
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut tcp) = conn else { return };
            let head = read_head(&mut tcp);
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&head).into_owned());
            let mut unix = UnixStream::connect(&socket).unwrap();
            unix.write_all(&head).unwrap();
            let mut answer = Vec::new();
            unix.read_to_end(&mut answer).unwrap();
            tcp.write_all(&answer).unwrap();
        }
    });
    (base, seen)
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

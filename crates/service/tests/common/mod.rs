//! Shared by the service tests: a service on a test world, raw HTTP/1.1
//! over TCP or the unix socket, and a device token.
//!
//! The requests are written byte by byte as a client would send them, so
//! a test can send what no well-behaved client library would (two Host
//! headers, a chunked body, a body without a length).

#![allow(dead_code)]

pub mod avahi;
pub mod bus;
pub mod calls;
pub mod invites;
pub mod jobs;
pub mod local_session;
pub mod manage;
pub mod tls;
pub mod tray;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use podstage_core::ops::devices::{self, Ask};
use podstage_core::run::Caller;
use podstage_proto::api::DeviceRight;
use podstage_proto::contract::check_sample;
use podstage_service::routes::{Answer as Reply, Req, ReqBody};
use podstage_service::{Running, ServeOpts, Shared};
use podstage_testkit::{World, contract};
use serde_json::{Value, json};

/// The Content-Security-Policy every answer carries.
pub const CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; object-src 'none'; \
                       base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// Fails unless `answer` carries the headers of every answer, and no
/// `Access-Control-*` header.
pub fn assert_frame_headers(answer: &Answer) {
    assert_eq!(answer.header("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(answer.header("X-Frame-Options"), Some("DENY"));
    assert_eq!(answer.header("Content-Security-Policy"), Some(CSP));
    assert_eq!(answer.header("Referrer-Policy"), Some("no-referrer"));
    assert!(
        !answer
            .headers
            .iter()
            .any(|(n, _)| n.to_ascii_lowercase().starts_with("access-control-")),
        "{answer:?}"
    );
}

/// A config with LAN access on, so the service opens its TCP listener.
pub const LAN_ON: &str = "schema = 1\n\n[web]\nlan = true\n";

/// Options of a test service: TCP on a free loopback port.
pub fn opts() -> ServeOpts {
    ServeOpts {
        tcp: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
        ..ServeOpts::default()
    }
}

/// A service on `world` with LAN access on.
pub fn start(world: &World) -> Running {
    world.config(LAN_ON);
    start_with(world, opts())
}

pub fn start_with(world: &World, opts: ServeOpts) -> Running {
    // The state's builder lists sessions; an empty podman unless the test
    // declares its own.
    world.run().podman();
    podstage_service::start(world.ctx(), opts).expect("start the service")
}

/// The routes [`echo`] stands in for: a JSON body route and the image
/// upload, both served by later tasks.
pub const BODY_ROUTES: [&str; 2] = ["auth.logout", "games.art_store"];

/// A stand-in handler: 200 `{"bytes": n}` with the body's length, so a
/// test reaches the body guards of a route this version does not serve.
pub fn echo(_: &Shared, req: Req) -> Reply {
    let bytes = match &req.body {
        ReqBody::None => 0,
        ReqBody::Json(map) => serde_json::to_vec(map).map_or(0, |v| v.len()),
        ReqBody::Image(bytes) => bytes.len(),
    };
    podstage_service::routes::Reply::ok(&json!({ "bytes": bytes }))
}

/// A service on `world` with LAN access on and [`echo`] on [`BODY_ROUTES`].
pub fn start_body(world: &World) -> Running {
    world.config(LAN_ON);
    start_with(
        world,
        ServeOpts {
            stand_ins: BODY_ROUTES.iter().map(|id| (*id, echo as _)).collect(),
            ..opts()
        },
    )
}

/// The token of a signed-in device that manages: what most routes ask.
pub fn token(world: &World) -> String {
    signed_in(world, "steamdeck", DeviceRight::Manage)
}

/// The token of a new web device `name` with the right `right`.
pub fn signed_in(world: &World, name: &str, right: DeviceRight) -> String {
    let ctx = world.ctx();
    let ask = Ask {
        right: Some(right),
        sandboxes: None,
    };
    let invite = devices::invite(&ctx, Caller::Local, false, ask).expect("invite");
    devices::pair(&ctx, invite.code.as_str(), name)
        .expect("pair")
        .into_string()
}

/// One request as raw bytes. `Host: localhost` and `Connection: close`
/// unless the test sets its own headers with `bare`.
pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn new(method: &str, target: &str) -> Request {
        Request {
            method: method.to_owned(),
            target: target.to_owned(),
            headers: vec![
                ("Host".to_owned(), "localhost".to_owned()),
                ("Connection".to_owned(), "close".to_owned()),
            ],
            body: Vec::new(),
        }
    }

    pub fn get(target: &str) -> Request {
        Request::new("GET", target)
    }

    /// A JSON body with its length and type.
    pub fn post(target: &str, body: &str) -> Request {
        Request::new("POST", target)
            .header("Content-Type", "application/json")
            .body(body.as_bytes())
    }

    /// No default headers at all.
    pub fn bare(method: &str, target: &str) -> Request {
        Request {
            method: method.to_owned(),
            target: target.to_owned(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Request {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Replaces every header of `name`.
    pub fn set(mut self, name: &str, value: &str) -> Request {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        self.header(name, value)
    }

    pub fn without(mut self, name: &str) -> Request {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        self
    }

    pub fn bearer(self, token: &str) -> Request {
        self.header("Authorization", &format!("Bearer {token}"))
    }

    /// The body with a matching `Content-Length`.
    pub fn body(mut self, body: &[u8]) -> Request {
        self.body = body.to_vec();
        self.set("Content-Length", &body.len().to_string())
    }

    /// The body without touching the headers.
    pub fn raw_body(mut self, body: &[u8]) -> Request {
        self.body = body.to_vec();
        self
    }

    pub fn head_bytes(&self) -> Vec<u8> {
        let mut out = format!("{} {} HTTP/1.1\r\n", self.method, self.target);
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out.into_bytes()
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut out = self.head_bytes();
        out.extend_from_slice(&self.body);
        out
    }
}

/// A parsed answer.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn parse(raw: &[u8]) -> Answer {
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap_or_else(|| panic!("no end of head in {:?}", String::from_utf8_lossy(raw)));
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap();
        let status = status_line
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("status line {status_line:?}"));
        let headers = lines
            .map(|l| {
                let (n, v) = l.split_once(':').unwrap();
                (n.trim().to_owned(), v.trim().to_owned())
            })
            .collect();
        Answer {
            status,
            headers,
            body: raw[split + 4..].to_vec(),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "{e}: status {} body {:?}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    /// The `error.code` of an error body.
    pub fn code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("no error code in {}", self.json()))
            .to_owned()
    }

    /// Fails unless the answer has `status` and the error body `code`.
    pub fn refused(&self, status: u16, code: &str) {
        assert_eq!(self.status, status, "{self:?}");
        assert_eq!(self.code(), code, "{}", self.json());
    }
}

/// The JSON of a 200, checked against the contract's `object`.
pub fn sample(answer: &Answer, object: &str) -> Value {
    assert_eq!(answer.status, 200, "{answer:?}");
    let value = answer.json();
    check_sample(contract::client(), object, &value)
        .unwrap_or_else(|e| panic!("{object}: {e} {value}"));
    value
}

/// A POST of `body` as JSON.
pub fn post(target: &str, body: Value) -> Request {
    Request::post(target, &body.to_string())
}

const READ_TIMEOUT: Duration = podstage_testkit::wait::LIVENESS;

/// Sends `req` over TCP and reads the answer to the end of the connection.
pub fn tcp(addr: SocketAddr, req: &Request) -> Answer {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    exchange(&mut stream, req)
}

/// Sends `req` over the unix socket at `path`.
pub fn unix(path: &Path, req: &Request) -> Answer {
    let mut stream = UnixStream::connect(path).expect("connect to the socket");
    stream.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    exchange(&mut stream, req)
}

fn exchange(stream: &mut (impl Read + Write), req: &Request) -> Answer {
    calls::sent(&req.method, &req.target);
    stream.write_all(&req.bytes()).expect("send");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read the answer");
    Answer::parse(&raw)
}

/// Sends `req` over TCP to the running service.
pub fn send(svc: &Running, req: &Request) -> Answer {
    tcp(svc.tcp_addr().expect("the TCP listener"), req)
}

/// Sends `req` over the running service's unix socket.
pub fn local(svc: &Running, req: &Request) -> Answer {
    unix(svc.socket(), req)
}

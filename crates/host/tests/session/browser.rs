//! The browser stream over a fake engine: `browser.prepare`, the token a
//! page redeems over real WebTransport on loopback, the start it makes and
//! the one-device rule.

use std::net::SocketAddr;
use std::time::Duration;

use podstage_testkit::covers;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::runtime::Runtime;
use wtransport::endpoint::ConnectOptions;
use wtransport::endpoint::endpoint_side::Client as ClientSide;
use wtransport::error::ConnectingError;
use wtransport::tls::Sha256Digest;
use wtransport::{ClientConfig, Connection, Endpoint, RecvStream, SendStream};

use super::harness::{Client, Harness, WAIT};

/// The Android app's asset origin.
pub const ORIGIN: &str = "https://appassets.androidplatform.net";

/// The server's `ready` control message.
pub const READY: u8 = 1;
/// The server's `error` control message.
const ERROR: u8 = 5;

/// A `browser.prepare` line of `device` for a page at `peer`.
fn browser_line(id: u64, device: &str, peer: &str) -> String {
    json!({
        "type": "browser.prepare",
        "id": id,
        "device": device,
        "app_id": 1,
        "mode": { "width": 1280, "height": 800, "fps": 60 },
        "host": "192.168.1.50",
        "peer": peer,
    })
    .to_string()
}

/// A ticket, checked to be one.
pub fn ticket(c: &mut Client, id: u64, device: &str, peer: &str) -> Value {
    let answer = c.ask(&browser_line(id, device, peer));
    assert_eq!(answer["ok"], true, "{answer}");
    answer
}

fn digest(hex: &str) -> Sha256Digest {
    let mut bytes = [0u8; 32];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).expect("hex");
    }
    Sha256Digest::new(bytes)
}

/// A page whose token admitted it: connected, its control stream open,
/// no start sent yet. Its own runtime drives the connection meanwhile.
struct Page {
    runtime: Runtime,
    _endpoint: Endpoint<ClientSide>,
    _connection: Connection,
    send: SendStream,
    recv: RecvStream,
}

impl Page {
    /// Connects to the stream of `ticket` on loopback as a page of
    /// `origin` and opens the control stream; why the connection failed.
    fn connect(port: u16, ticket: &Value, origin: &str) -> Result<Page, ConnectingError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("runtime");
        let (endpoint, connection, send, recv) = runtime.block_on(async {
            let config = ClientConfig::builder()
                .with_bind_address(SocketAddr::from(([127, 0, 0, 1], 0)))
                .with_server_certificate_hashes([digest(ticket["cert_hash"].as_str().unwrap())])
                .build();
            let endpoint = Endpoint::client(config).expect("client endpoint");
            let token = ticket["token"].as_str().unwrap();
            let url = format!("https://127.0.0.1:{port}/stream?token={token}");
            let options = ConnectOptions::builder(url)
                .add_header("origin", origin)
                .build();
            let connection = tokio::time::timeout(WAIT, endpoint.connect(options))
                .await
                .expect("connect in time")?;
            let (send, recv) = tokio::time::timeout(WAIT, async {
                connection
                    .open_bi()
                    .await
                    .expect("open")
                    .await
                    .expect("opened")
            })
            .await
            .expect("a control stream in time");
            Ok::<_, ConnectingError>((endpoint, connection, send, recv))
        })?;
        Ok(Page {
            runtime,
            _endpoint: endpoint,
            _connection: connection,
            send,
            recv,
        })
    }

    /// Sends the start message; the server's first control message, its
    /// payload as JSON or as text.
    fn start(mut self) -> (u8, Value) {
        let (send, recv) = (&mut self.send, &mut self.recv);
        let reply = self.runtime.block_on(async {
            // The page asks for 640x360 and app 99: the ticket's mode and app win.
            let start = json!({
                "application_id": 99, "width": 640, "height": 360, "fps": 30,
                "bitrate_kbps": 10_000, "codecs": ["h264"],
            })
            .to_string();
            let mut message = u32::try_from(start.len() + 1)
                .unwrap()
                .to_le_bytes()
                .to_vec();
            message.push(1);
            message.extend_from_slice(start.as_bytes());
            send.write_all(&message).await.expect("send start");
            tokio::time::timeout(WAIT, async {
                let length = recv.read_u32_le().await.expect("length") as usize;
                let mut body = vec![0u8; length];
                recv.read_exact(&mut body).await.expect("body");
                body
            })
            .await
            .expect("an answer in time")
        });
        let payload = serde_json::from_slice(&reply[1..])
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&reply[1..]).into_owned()));
        (reply[0], payload)
    }
}

/// Opens the stream of `ticket` on loopback as a page of `origin` and
/// sends the start message; the server's first control message, or why
/// the connection failed.
pub fn open(port: u16, ticket: &Value, origin: &str) -> Result<(u8, Value), ConnectingError> {
    Page::connect(port, ticket, origin).map(Page::start)
}

#[test]
fn browser_prepare_answers_url_hash_token() {
    covers!("F-BRS-01");
    let h = Harness::start_browser(ORIGIN);
    let port = h.file.ports.browser.unwrap();
    let mut c = h.greeted();
    let answer = ticket(&mut c, 2, "tablet", "loopback");
    assert_eq!(answer["id"], 2);
    let token = answer["token"].as_str().unwrap();
    assert_eq!(token.len(), 48);
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()), "{token}");
    let hash = answer["cert_hash"].as_str().unwrap();
    assert_eq!(hash.len(), 64);
    assert!(
        hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{hash}"
    );
    assert_eq!(
        answer["url"],
        format!("https://192.168.1.50:{port}/stream?token={token}")
    );
    // The device holds the session until its page connects; nothing
    // starts before the page asks.
    let state = h.until_phase("starting");
    assert_eq!(state.device.as_deref(), Some("tablet"));
    assert!(h.engine.book().calls.is_empty());
    // An IPv6 host goes in brackets.
    let v6 = browser_line(3, "tablet", "loopback").replace("192.168.1.50", "fd00::50");
    let answer = c.ask(&v6);
    let url = answer["url"].as_str().unwrap();
    assert!(
        url.starts_with(&format!("https://[fd00::50]:{port}/stream?token=")),
        "{url}"
    );
    h.finish().expect("streamer");

    // A session without a browser port answers no ticket.
    let h = Harness::start(60);
    let mut c = h.greeted();
    let answer = c.ask(&browser_line(2, "tablet", "loopback"));
    assert_eq!(answer["error"]["code"], "bad_request", "{answer}");
    h.finish().expect("streamer");
}

#[test]
fn browser_token_is_single_use() {
    covers!("F-BRS-02", "F-BRS-03");
    let h = Harness::start_browser(ORIGIN);
    let port = h.file.ports.browser.unwrap();
    let mut c = h.greeted();
    let answer = ticket(&mut c, 2, "tablet", "loopback");
    let page = Page::connect(port, &answer, ORIGIN).expect("the token admits the page");
    // The same token a second time while its ticket still waits: the
    // library took it at the first connection.
    assert!(matches!(
        open(port, &answer, ORIGIN),
        Err(ConnectingError::SessionRejected)
    ));
    let (kind, params) = page.start();
    assert_eq!(kind, READY, "{params}");
    assert_eq!(
        (params["width"].as_u64(), params["height"].as_u64()),
        (Some(1280), Some(800))
    );
    {
        let book = h.engine.book();
        let start = &book.browsers[0];
        assert_eq!(
            (start.mode.width, start.mode.height, start.mode.fps),
            (1280, 800, 60)
        );
        assert_eq!(start.app_id, 1);
        assert_eq!(start.app.command, ["/usr/local/bin/podstage-session-app"]);
        assert_eq!(start.page.width, 640);
    }
    let state = h.until_phase("streaming");
    assert_eq!(state.device.as_deref(), Some("tablet"));
    // Once more after the start: refused before any start.
    assert!(matches!(
        open(port, &answer, ORIGIN),
        Err(ConnectingError::SessionRejected)
    ));
    assert_eq!(h.engine.book().browsers.len(), 1);
    // A new ticket joins the session the page started, at its mode.
    let again = ticket(&mut c, 3, "tablet", "loopback");
    assert_eq!(open(port, &again, ORIGIN).expect("a rejoin").0, READY);
    assert_eq!(h.engine.book().browsers.len(), 2);
    assert_eq!(h.engine.book().launches.len(), 0);
    h.finish().expect("streamer");
}

#[test]
fn only_the_newest_browser_token_from_its_peer_and_origin_starts() {
    covers!("F-BRS-02");
    let h = Harness::start_browser(ORIGIN);
    let port = h.file.ports.browser.unwrap();
    let mut c = h.greeted();
    let rejected = |r: Result<(u8, Value), ConnectingError>| {
        matches!(r, Err(ConnectingError::SessionRejected))
    };
    // A page in the LAN: its token is refused from loopback.
    let lan = ticket(&mut c, 2, "tablet", "192.0.2.60");
    assert!(rejected(open(port, &lan, ORIGIN)));
    let first = ticket(&mut c, 3, "tablet", "loopback");
    let newest = ticket(&mut c, 4, "tablet", "loopback");
    assert!(
        rejected(open(port, &first, ORIGIN)),
        "an older ticket starts nothing"
    );
    // A page of another origin is refused before its token is looked at.
    assert!(rejected(open(port, &newest, "http://192.168.1.50:47800")));
    assert!(rejected(open(
        port,
        &newest,
        "https://appassets.androidplatform.net.example"
    )));
    assert_eq!(open(port, &newest, ORIGIN).expect("newest").0, READY);
    assert_eq!(h.engine.book().browsers.len(), 1);
    // A cancel naming the device drops its ticket.
    let dropped = ticket(&mut c, 5, "tablet", "loopback");
    assert_eq!(
        c.ask(r#"{"type":"cancel","id":6,"device":"tablet"}"#)["ok"],
        true
    );
    assert!(rejected(open(port, &dropped, ORIGIN)));
    h.finish().expect("streamer");
}

/// The token of a page is no way in for another session on the LAN: here
/// loopback stands for the LAN, and the same ticket is good without one.
#[test]
fn a_page_on_the_lan_between_the_sessions_is_refused() {
    covers!("F-SES-10", "F-BRS-02");
    let started = |h: &Harness| {
        let mut c = h.greeted();
        let answer = ticket(&mut c, 2, "tablet", "127.0.0.1");
        open(h.file.ports.browser.unwrap(), &answer, ORIGIN)
    };
    let h = Harness::start_browser(ORIGIN);
    assert_eq!(started(&h).expect("a page of its address").0, READY);
    h.finish().expect("streamer");
    let h = Harness::start_on_lan("127.0.0.2/24", ORIGIN);
    assert!(matches!(started(&h), Err(ConnectingError::SessionRejected)));
    assert!(h.engine.book().browsers.is_empty());
    h.finish().expect("streamer");
}

/// A cancel drops only the ticket of the device it names.
#[test]
fn a_cancel_naming_another_device_keeps_the_ticket() {
    covers!("F-BRS-02");
    let h = Harness::start_browser(ORIGIN);
    let port = h.file.ports.browser.unwrap();
    let mut c = h.greeted();
    let kept = ticket(&mut c, 2, "tablet", "loopback");
    assert_eq!(
        c.ask(r#"{"type":"cancel","id":3,"device":"steamdeck"}"#)["ok"],
        true
    );
    let state = h.until_phase("starting");
    assert_eq!(state.device.as_deref(), Some("tablet"));
    assert_eq!(
        open(port, &kept, ORIGIN).expect("the ticket stays").0,
        READY
    );
    assert_eq!(h.engine.book().browsers.len(), 1);
    h.finish().expect("streamer");
}

/// A page's start names the ticket its token was issued for: a
/// connection that outlived its ticket starts nothing, and the newer
/// ticket of another device stays for that device's page.
#[test]
fn a_redeemed_page_starts_only_its_own_ticket() {
    covers!("F-BRS-02");
    let dir = tempfile::tempdir().expect("temp dir");
    let h = Harness::start_browser_holding(dir, ORIGIN, Duration::from_secs(2));
    let port = h.file.ports.browser.unwrap();
    let mut c = h.greeted();
    let first = ticket(&mut c, 2, "tablet", "loopback");
    let held = Page::connect(port, &first, ORIGIN).expect("the token admits the page");
    // The tablet's ticket runs out while its page holds the connection.
    h.advance(Duration::from_secs(2));
    h.until_phase("idle");
    let newer = ticket(&mut c, 3, "steamdeck", "loopback");
    let (kind, text) = held.start();
    assert_eq!(kind, ERROR, "{text}");
    assert!(
        text.as_str().is_some_and(|t| t.contains("ran out")),
        "{text}"
    );
    assert!(h.engine.book().browsers.is_empty());
    let state = h.until_phase("starting");
    assert_eq!(state.device.as_deref(), Some("steamdeck"));
    assert_eq!(
        open(port, &newer, ORIGIN).expect("the newer ticket").0,
        READY
    );
    let state = h.until_phase("streaming");
    assert_eq!(state.device.as_deref(), Some("steamdeck"));
    h.finish().expect("streamer");
}

#[test]
fn browser_prepare_while_another_device_streams_is_in_use() {
    covers!("F-BRS-03");
    let h = Harness::start_browser(ORIGIN);
    let mut c = h.greeted();
    assert_eq!(h.prepare(&mut c, 2, "steamdeck")["ok"], true);
    h.stream_to_client();
    let answer = c.ask(&browser_line(3, "tablet", "loopback"));
    assert_eq!(answer["error"]["code"], "in_use", "{answer}");
    assert!(answer.get("token").is_none());
    // A page joins only a session a page started: no ticket into the
    // Moonlight session, also not for its own device.
    let answer = c.ask(&browser_line(3, "steamdeck", "loopback"));
    assert_eq!(answer["error"]["code"], "in_use", "{answer}");
    assert_eq!(
        answer["error"]["text"],
        podstage_proto::host::PAGE_JOIN_REFUSED,
        "{answer}"
    );

    // A waiting ticket holds the session for its device as a launch's
    // answer does: a Moonlight prepare of another device is refused.
    assert_eq!(c.ask(r#"{"type":"cancel","id":4}"#)["ok"], true);
    h.until_phase("idle");
    ticket(&mut c, 5, "tablet", "loopback");
    let answer = h.prepare(&mut c, 6, "steamdeck");
    assert_eq!(answer["error"]["code"], "in_use", "{answer}");
    // Its own device's prepare takes the session over from the ticket.
    assert_eq!(h.prepare(&mut c, 7, "tablet")["ok"], true);
    let launches = h.engine.book().launches.len();
    assert_eq!(launches, 2);
    assert_eq!(
        c.ask(r#"{"type":"cancel","id":8,"device":"tablet"}"#)["ok"],
        true
    );
    h.until_phase("idle");
    assert_eq!(h.prepare(&mut c, 9, "steamdeck")["ok"], true);
    h.finish().expect("streamer");
}

/// A ticket's hold ends with the hold of a launch's answer: then any
/// device prepares again, and the old token starts nothing.
#[test]
fn a_browser_ticket_nobody_redeems_frees_the_session() {
    covers!("F-BRS-02");
    let dir = tempfile::tempdir().expect("temp dir");
    let h = Harness::start_browser_holding(dir, ORIGIN, Duration::from_secs(1));
    let port = h.file.ports.browser.unwrap();
    let mut c = h.greeted();
    let answer = ticket(&mut c, 2, "tablet", "loopback");
    h.advance(Duration::from_secs(1));
    h.until_phase("idle");
    assert!(matches!(
        open(port, &answer, ORIGIN),
        Err(ConnectingError::SessionRejected)
    ));
    assert_eq!(h.prepare(&mut c, 3, "steamdeck")["ok"], true);
    h.finish().expect("streamer");
}

//! The client to a host it knows by its certificate: against the service in
//! process, and against a server of the test whose certificate, key and
//! answers it chooses. Each request that arrives is kept with the side it
//! came on, so "nothing was sent" is read there and not off the client.

mod support;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use podstage_client::{Client, ClientError, Fingerprint, Transport};
use podstage_testkit::covers;
use podstage_testkit::tls::{Conn, Identity};
use support::{read_head, service};

const TOKEN: &str = "tok-123";
const SHORT: Duration = Duration::from_secs(5);

/// What arrived: `true` for TLS, and the request's head.
type Seen = Arc<Mutex<Vec<(bool, String)>>>;

/// A host on loopback: `identity` for a TLS client (none: it speaks http
/// only) and one answer for all.
struct Host {
    base: String,
    seen: Seen,
}

fn host(identity: Option<Identity>, answer: impl Into<Vec<u8>>) -> Host {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Seen::default();
    let (log, answer) = (seen.clone(), answer.into());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut conn) = Conn::accept(stream.unwrap(), identity.as_ref()) else {
                continue;
            };
            let head = String::from_utf8_lossy(&read_head(&mut conn)).into_owned();
            if !head.is_empty() {
                log.lock().unwrap().push((conn.is_tls(), head));
            }
            let _ = conn.write_all(&answer);
            conn.finish();
        }
    });
    Host { base, seen }
}

fn ok(body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

impl Host {
    fn client(&self) -> Client {
        Client::new(Transport::tcp(&self.base, TOKEN).unwrap()).with_timeout(SHORT)
    }

    fn pinned(&self, cert: Fingerprint) -> Client {
        let transport = Transport::tcp(&self.base, TOKEN).unwrap().pinned(cert);
        Client::new(transport).with_timeout(SHORT)
    }

    fn seen(&self) -> Vec<(bool, String)> {
        self.seen.lock().unwrap().clone()
    }
}

fn print(identity: &Identity) -> Fingerprint {
    Fingerprint::of(identity.der())
}

/// Against the real service: what the first contact reads is what the pinned
/// client accepts, and the calls answer as over http.
#[test]
fn test_a_pinned_client_calls_the_service_over_tls() {
    covers!("F-CLT-12", "F-SVC-07");
    let s = service();
    let base = s.running.tcp_addr().unwrap().to_string();
    let plain = Client::new(Transport::tcp_open(&base));
    let hello = plain.open_hello().unwrap();
    assert!(hello.api_tls);
    let cert = plain.certificate().unwrap();
    assert_eq!(plain.pinned(), None, "reading it pins nothing");
    let tls = Client::new(Transport::tcp_open(&base).pinned(cert));
    assert_eq!(tls.open_hello().unwrap(), hello);
    let refused = tls.play_state().unwrap_err();
    assert!(
        matches!(&refused, ClientError::Api(e) if e.code == podstage_proto::Code::Unauthorized),
        "{refused:?}"
    );
}

#[test]
fn test_the_pin_reaches_every_clone_and_ends_http_for_them() {
    covers!("F-CLT-12");
    let identity = Identity::new();
    let cert = print(&identity);
    let host = host(Some(identity), ok(b"{}"));
    let client = host.client();
    let running = client.clone().with_timeout(Duration::from_secs(4));
    let _ = client.open_hello();
    client.pin(cert);
    assert_eq!(running.pinned(), Some(cert));
    let _ = running.open_hello();
    let _ = client.open_hello();
    let _ = running.download("/client/podstage.AppImage", SHORT, SHORT);
    let sides: Vec<bool> = host.seen().iter().map(|(tls, _)| *tls).collect();
    assert_eq!(sides, [false, true, true, true]);
    // The first pin stays: another certificate takes another client.
    client.pin(print(&Identity::new()));
    assert_eq!(client.pinned(), Some(cert));
    assert!(
        host.seen()[1]
            .1
            .contains("Authorization: Bearer tok-123\r\n")
    );
}

#[test]
fn test_another_certificate_gets_no_request() {
    covers!("F-CLT-12");
    let other = Identity::new();
    let shown = print(&other);
    let host = host(Some(other), ok(b"{}"));
    let client = host.pinned(print(&Identity::new()));
    assert_eq!(client.play_state(), Err(ClientError::OtherCert(shown)));
    let download = client.download("/client/podstage.AppImage", SHORT, SHORT);
    assert_eq!(download.err(), Some(ClientError::OtherCert(shown)));
    assert_eq!(host.seen(), []);
}

/// The certificate is public: who copied it has no key for it.
#[test]
fn test_the_right_certificate_with_another_key_is_refused() {
    covers!("F-CLT-12");
    let real = Identity::new();
    let host = host(Some(real.copied()), ok(b"{}"));
    let client = host.pinned(print(&real));
    let err = client.play_state().unwrap_err();
    assert!(matches!(&err, ClientError::Down(_)), "{err:?}");
    let err = client.download("/client/podstage.AppImage", SHORT, SHORT);
    assert!(matches!(err, Err(ClientError::Down(_))));
    // Nor is it taken at the first contact, where any certificate is.
    let err = host.client().certificate().unwrap_err();
    assert!(matches!(&err, ClientError::Down(_)), "{err:?}");
    assert_eq!(host.seen(), []);
}

/// podstage 0.11 and before, or a proxy: http alone. The bytes that arrive
/// are a TLS hello, which holds no token.
#[test]
fn test_a_pinned_host_that_speaks_http_only_gets_no_request() {
    covers!("F-CLT-12");
    let host = host(
        None,
        &b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n"[..],
    );
    let client = host.pinned(print(&Identity::new()));
    // The server reads to the end of a head that never comes; its answer
    // is not waited for longer than the call lasts.
    let client = client.with_timeout(Duration::from_millis(500));
    let err = client.play_state().unwrap_err();
    assert!(
        matches!(&err, ClientError::NoTls(_) | ClientError::Down(_)),
        "{err:?}"
    );
    for (_, head) in host.seen() {
        assert!(
            !head.contains(TOKEN) && !head.contains("HTTP/1.1"),
            "{head}"
        );
    }
}

/// A peer that answers a TLS hello in http at once.
#[test]
fn test_an_http_answer_to_the_handshake_is_no_tls() {
    covers!("F-CLT-12");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut some = [0u8; 4096];
            let _ = stream.read(&mut some);
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let transport = Transport::tcp(&base, TOKEN).unwrap();
    let client = Client::new(transport.pinned(print(&Identity::new())));
    for err in [
        client.play_state().map(drop).unwrap_err(),
        client.certificate().map(drop).unwrap_err(),
    ] {
        assert!(matches!(&err, ClientError::NoTls(_)), "{err:?}");
    }
}

/// podstage 0.12: its https side is the stream page alone and answers an
/// API path with a bare 404, under the same certificate.
#[test]
fn test_a_bare_404_over_tls_is_a_host_without_the_api_there() {
    covers!("F-CLT-12");
    let identity = Identity::new();
    let cert = print(&identity);
    let bare = &b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"[..];
    let host = host(Some(identity), bare);
    let err = host.pinned(cert).play_state().unwrap_err();
    assert!(matches!(&err, ClientError::NoTls(_)), "{err:?}");
    assert!(host.seen().iter().all(|(tls, _)| *tls));
    // The same answer over http stays what it is.
    let err = host.client().play_state().unwrap_err();
    assert!(matches!(&err, ClientError::Protocol(_)), "{err:?}");
}

#[test]
fn test_a_download_comes_over_tls_without_the_token() {
    covers!("F-CLT-12");
    let identity = Identity::new();
    let cert = print(&identity);
    let package: Vec<u8> = (0..3_000_000u32).map(|i| i.to_le_bytes()[1]).collect();
    let host = host(Some(identity), ok(&package));
    let mut download = host
        .pinned(cert)
        .download("/client/podstage.AppImage", SHORT, SHORT)
        .unwrap();
    assert_eq!((download.status, download.length), (200, Some(3_000_000)));
    let mut got = Vec::new();
    download.read_to_end(&mut got).unwrap();
    assert!(got == package);
    let seen = host.seen();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].0 && !seen[0].1.contains(TOKEN), "{seen:?}");
}

/// The deadline of a call covers a handshake that never ends and one that
/// trickles.
#[test]
fn test_a_handshake_that_does_not_end_is_down_within_the_deadline() {
    covers!("F-CLT-12");
    for trickle in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = listener.local_addr().unwrap().to_string();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                // A handshake record that announces more than ever comes.
                let _ = stream.write_all(&[0x16, 3, 3, 0x20, 0]);
                while trickle && stream.write_all(&[2]).is_ok() {
                    thread::sleep(Duration::from_millis(50));
                }
                thread::sleep(Duration::from_secs(30));
            }
        });
        let transport = Transport::tcp_open(&base).pinned(print(&Identity::new()));
        let short = Duration::from_millis(400);
        let client = Client::new(transport).with_timeout(short);
        let began = Instant::now();
        let err = client.open_hello().unwrap_err();
        assert!(matches!(&err, ClientError::Down(_)), "{err:?}");
        let err = client.download("/client/podstage.AppImage", SHORT, short);
        assert!(matches!(err, Err(ClientError::Down(_))));
        assert!(began.elapsed() < Duration::from_secs(3), "{trickle}");
    }
}

#[test]
fn test_a_transport_shows_its_pin_and_not_its_token() {
    covers!("F-CLT-12");
    let cert = print(&Identity::new());
    let pinned = Transport::tcp("127.0.0.1:1", TOKEN).unwrap().pinned(cert);
    let shown = format!("{pinned:?}");
    assert!(
        shown.contains(&cert.to_string()) && !shown.contains(TOKEN),
        "{shown}"
    );
    // A socket has no certificate, and a pin changes nothing for it.
    let socket = Transport::unix("/nowhere").pinned(cert);
    assert_eq!(socket.pin_of(), None);
}

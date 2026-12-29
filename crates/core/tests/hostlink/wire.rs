//! The link's own bounds against a peer at `host.sock` that never answers
//! in time: a full listen queue nobody accepts from, and an answer that
//! trickles in one byte at a time. Each ends within its wait; without the
//! bound a farewell under the session lock would hang the stop.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::error::Result;
use podstage_core::session::hostlink::Link;
use podstage_proto::Code;
use podstage_proto::host::SOCKET;
use podstage_testkit::covers;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketType};

/// Runs `f` on a thread of its own and waits `bound` of real time for it:
/// None when it has not returned by then (the thread is left behind).
fn within<T: Send + 'static>(bound: Duration, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(bound).ok()
}

fn code<T>(r: Result<T>) -> Code {
    match r {
        Ok(_) => panic!("succeeded"),
        Err(e) => e.code,
    }
}

#[test]
fn test_connect_to_a_full_listen_queue_ends_within_its_wait() {
    covers!("R-RUN-10");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(SOCKET);
    // A listener with no room in its queue past one connection, which
    // nobody accepts: a blocking connect waits for good.
    let listener = rustix::net::socket(AddressFamily::UNIX, SocketType::STREAM, None).unwrap();
    rustix::net::bind(&listener, &SocketAddrUnix::new(&path).unwrap()).unwrap();
    rustix::net::listen(&listener, 0).unwrap();
    let _queued = UnixStream::connect(&path).unwrap();

    for wait in [Duration::ZERO, Duration::from_millis(200)] {
        let share = dir.path().to_owned();
        let begun = Instant::now();
        let got = within(Duration::from_secs(3), move || {
            code(Link::connect(&share, wait))
        });
        assert_eq!(got, Some(Code::NoAnswer), "wait {wait:?}");
        assert!(begun.elapsed() >= wait, "{:?}", begun.elapsed());
        assert!(begun.elapsed() < wait + Duration::from_secs(1));
    }
    drop(listener);
}

/// A peer that reads the request line, then sends one byte of an answer
/// every 20 ms and never ends the line.
fn drip(path: &Path) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(path).unwrap();
    thread::spawn(move || {
        let Ok((conn, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(conn.try_clone().unwrap());
        let mut request = String::new();
        if reader.read_line(&mut request).is_err() {
            return;
        }
        let mut writer = conn;
        let head = br#"{"id":1,"ok":true,"contract":1,"build":""#;
        for byte in head.iter().chain(std::iter::repeat(&b'x')) {
            if writer.write_all(&[*byte]).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    })
}

#[test]
fn test_answer_wait_is_a_deadline_against_a_peer_that_trickles() {
    covers!("R-RUN-10");
    let dir = tempfile::tempdir().unwrap();
    let peer = drip(&dir.path().join(SOCKET));
    let mut link = Link::connect(dir.path(), Duration::ZERO).unwrap();
    let timeout = Duration::from_millis(300);
    link.set_timeout(timeout);
    let begun = Instant::now();
    let got = within(Duration::from_secs(3), move || code(link.hello()));
    assert_eq!(got, Some(Code::NoAnswer));
    assert!(begun.elapsed() >= timeout, "{:?}", begun.elapsed());
    assert!(begun.elapsed() < timeout + Duration::from_secs(1));
    // The link is gone: the peer's next write fails and it ends.
    peer.join().unwrap();
}

/// A peer that reads the request line, answers it with `answer` and keeps
/// the connection open until the test ends.
fn answers(path: &Path, answer: &'static str) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(path).unwrap();
    thread::spawn(move || {
        let Ok((conn, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(conn.try_clone().unwrap());
        let mut request = String::new();
        if reader.read_line(&mut request).is_err() {
            return;
        }
        let mut writer = conn;
        if writer.write_all(answer.as_bytes()).is_err() {
            return;
        }
        // Held open: only the answer can end the wait.
        let _ = reader.read_line(&mut request);
    })
}

/// A hello answered with a line that does not read, or refused, fails at
/// once as a failed start (`Code::Internal`), never after the whole wait
/// and never as a refusal of rights: before the proof the peer may be any
/// listener a game planted in the share dir.
#[test]
fn test_a_malformed_or_refused_hello_fails_at_once() {
    covers!("R-HST-04");
    for answer in [
        "{\"id\":1,\"ok\":tru\n",
        "{\"id\":1,\"ok\":false,\"error\":{\"code\":\"in_use\",\"status\":409,\"text\":\"busy\"}}\n",
        "{\"id\":1,\"ok\":false,\"error\":{\"code\":\"launch_failed\",\"status\":503,\"text\":\"no\"}}\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let _peer = answers(&dir.path().join(SOCKET), answer);
        let mut link = Link::connect(dir.path(), Duration::ZERO).unwrap();
        link.set_timeout(Duration::from_secs(60));
        let begun = Instant::now();
        let got = within(Duration::from_secs(5), move || code(link.hello()));
        assert_eq!(got, Some(Code::Internal), "{answer}");
        assert!(begun.elapsed() < Duration::from_secs(3), "{answer}");
    }
}

//! The sockets of a [`crate::Transport`]: how each is connected within a
//! limit, and the deadline its reads and writes keep.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::ClientError;

/// A socket that takes a timeout per operation.
pub(crate) trait Timed {
    fn timeouts(&self, left: Option<Duration>) -> io::Result<()>;
}

impl Timed for UnixStream {
    fn timeouts(&self, left: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(left)?;
        self.set_write_timeout(left)
    }
}

impl Timed for TcpStream {
    fn timeouts(&self, left: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(left)?;
        self.set_write_timeout(left)
    }
}

/// A stream whose every read and write gets the time left until the
/// deadline as its timeout, and fails `TimedOut` once it has passed. No end
/// means no timeout.
pub(crate) struct Deadline<S> {
    pub stream: S,
    pub end: Option<Instant>,
}

impl<S: Timed> Deadline<S> {
    fn left(&self) -> io::Result<()> {
        let left = self
            .end
            .map(|end| end.saturating_duration_since(Instant::now()));
        if left.is_some_and(|d| d.is_zero()) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.timeouts(left)
    }
}

/// The time left until `end`, none without a deadline.
pub(crate) fn remaining(end: Option<Instant>) -> Option<Duration> {
    end.map(|end| end.saturating_duration_since(Instant::now()))
}

/// Connects to a unix socket within the deadline. `connect` blocks while the
/// listener's backlog is full, and std has no timeout for it, so it runs on a
/// helper thread and the caller waits for its result. When the wait ends
/// first the thread is left to finish: it ends when the service accepts or
/// refuses, drops the stream it got and holds nothing else. Against a
/// service that never accepts one such thread waits per call, until the
/// service accepts or goes away; a caller that polls such a service
/// accumulates them. No thread to make is `Down`.
pub(crate) fn connect_unix(path: &Path, end: Option<Instant>) -> Result<UnixStream, ClientError> {
    let refused = |e: io::Error| ClientError::Down(format!("{}: {e}", path.display()));
    let Some(left) = remaining(end) else {
        return UnixStream::connect(path).map_err(refused);
    };
    let (tx, rx) = mpsc::channel();
    let target = path.to_path_buf();
    thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(UnixStream::connect(target));
        })
        .map_err(|e| ClientError::Down(format!("no thread to connect with: {e}")))?;
    match rx.recv_timeout(left) {
        Ok(result) => result.map_err(refused),
        Err(_) => Err(ClientError::Down(format!(
            "{}: no connection in time",
            path.display()
        ))),
    }
}

impl<S: Timed + Read> Read for Deadline<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.left()?;
        self.stream.read(buf)
    }
}

impl<S: Timed + Write> Write for Deadline<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.left()?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// The first address of `authority` that takes a connection. `limit()` is
/// the time the next try may take: none waits without end, zero stops.
pub(crate) fn connect_tcp(
    authority: &str,
    limit: impl Fn() -> Option<Duration>,
) -> Result<TcpStream, ClientError> {
    let addrs = authority
        .to_socket_addrs()
        .map_err(|e| ClientError::Down(format!("{authority}: {e}")))?;
    let mut last = format!("{authority}: no address");
    for addr in addrs {
        let connected = match limit() {
            Some(left) if left.is_zero() => break,
            Some(left) => TcpStream::connect_timeout(&addr, left),
            None => TcpStream::connect(addr),
        };
        match connected {
            Ok(stream) => {
                // The request follows the last bytes of a TLS handshake: held
                // back until the host acknowledges those, it waits for the
                // 40 ms a kernel delays an acknowledgement.
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) => last = format!("{addr}: {e}"),
        }
    }
    Err(ClientError::Down(last))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// Only the time a call takes shows it: 40 ms more for each over TLS.
    #[test]
    fn test_a_connection_sends_a_request_behind_the_handshake_at_once() {
        podstage_testkit::covers!("F-CLT-12");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let authority = listener.local_addr().unwrap().to_string();
        for limit in [None, Some(Duration::from_secs(5))] {
            let stream = connect_tcp(&authority, || limit).unwrap();
            assert!(stream.nodelay().unwrap(), "{limit:?}");
        }
    }
}

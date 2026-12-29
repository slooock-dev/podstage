//! `host.sock`: the listener and one connection of the host contract's
//! session messages. JSON lines of at most `MAX_LINE_BYTES`; `hello`
//! first; a line over the limit or another contract closes after its
//! answer. The peer check comes before the first line is read.

use std::fs;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_proto::host::decode_request;
use podstage_proto::host::{
    DoneAnswer, ErrorAnswer, HostCode, MAX_LINE_BYTES, Request, StatusAnswer, StreamEvent,
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::engine::Engine;
use crate::session::{Streamer, peer};

/// The bound `host.sock`, removed by [`Listener::remove`] while it is
/// still this listener's socket.
pub struct Listener {
    inner: tokio::net::UnixListener,
    path: PathBuf,
    ino: u64,
}

impl Listener {
    /// Binds `path` with mode 0600. A socket left there by a streamer that
    /// died is removed first; anything else there (a file, a link) makes
    /// the bind fail, and the streamer exits with the error.
    pub fn bind(path: &Path) -> Result<Listener, String> {
        if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
            let _ = fs::remove_file(path);
        }
        let inner = tokio::net::UnixListener::bind(path)
            .map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("cannot set the mode of {}: {e}", path.display()))?;
        let ino = fs::symlink_metadata(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?
            .ino();
        Ok(Listener {
            inner,
            path: path.to_path_buf(),
            ino,
        })
    }

    pub async fn accept(&self) -> io::Result<UnixStream> {
        self.inner.accept().await.map(|(conn, _)| conn)
    }

    /// Removes the socket at exit, unless another one took its name.
    pub fn remove(self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|m| m.ino() == self.ino) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// One line read: whole, over the limit, or the end of the connection.
enum Line {
    Whole,
    TooLong,
    End,
}

/// Reads up to the next newline into `buf` (without it). Cancel safe:
/// what was read stays in `buf` and the next call goes on.
async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R, buf: &mut Vec<u8>) -> Line {
    loop {
        let available = match reader.fill_buf().await {
            Ok([]) | Err(_) => return Line::End,
            Ok(bytes) => bytes,
        };
        if let Some(i) = available.iter().position(|b| *b == b'\n') {
            buf.extend_from_slice(&available[..i]);
            reader.consume(i + 1);
            return Line::Whole;
        }
        let n = available.len();
        buf.extend_from_slice(available);
        reader.consume(n);
        if buf.len() > MAX_LINE_BYTES {
            return Line::TooLong;
        }
    }
}

/// Serves one connection until it ends, it breaks the framing, or `stop`
/// was answered. A peer the check refuses gets no answer.
pub async fn connection<E: Engine>(streamer: Arc<Streamer<E>>, conn: UnixStream) {
    if !peer::admitted(conn.as_fd()) {
        tracing::warn!("host.sock: a peer the peer check refuses was dropped without an answer");
        return;
    }
    let (read, mut write) = conn.into_split();
    let mut reader = BufReader::new(read);
    let mut buf = Vec::new();
    let mut greeted = false;
    let mut events = None;
    loop {
        let line = tokio::select! {
            line = read_line(&mut reader, &mut buf) => line,
            changed = next_change(&mut events) => {
                let Some(state) = changed else { return };
                if send(&mut write, serde_json::to_string(&StreamEvent::new(state))).await {
                    continue;
                }
                return;
            }
        };
        let text = match line {
            Line::End => return,
            Line::Whole => String::from_utf8_lossy(&buf).into_owned(),
            // decode_request answers any line over the limit with the
            // contract's refusal (id 0, then close); the rest is not read.
            Line::TooLong => "x".repeat(MAX_LINE_BYTES + 1),
        };
        buf.clear();
        let request = match decode_request(&text) {
            Ok(request) => request,
            Err(refusal) => {
                let closes = refusal.closes();
                if !send(&mut write, serde_json::to_string(refusal.answer())).await || closes {
                    return;
                }
                continue;
            }
        };
        let id = request.id();
        if !greeted && !matches!(request, Request::Hello(_)) {
            let e = ErrorAnswer::new(
                id,
                HostCode::BadRequest,
                "hello is the first request on a connection",
            );
            send(&mut write, serde_json::to_string(&e)).await;
            return;
        }
        let answer = match request {
            Request::Hello(hello) => match hello.check() {
                Ok(()) => {
                    greeted = true;
                    serde_json::to_string(&streamer.hello(id))
                }
                Err(e) => {
                    send(&mut write, serde_json::to_string(&e)).await;
                    return;
                }
            },
            Request::Prepare(prepare) => streamer.prepare(prepare).await,
            Request::BrowserPrepare(browser) => streamer.browser_prepare(browser).await,
            Request::Cancel(cancel) => streamer.cancel(id, cancel.device).await,
            Request::Status(_) => serde_json::to_string(&StatusAnswer::new(id, streamer.state())),
            Request::Subscribe(_) => {
                let mut rx = streamer.subscribe();
                let now = rx.borrow_and_update().clone();
                events = Some(rx);
                serde_json::to_string(&StatusAnswer::new(id, now))
            }
            Request::Stop(_) => {
                send(&mut write, serde_json::to_string(&DoneAnswer::new(id))).await;
                streamer.stopped();
                return;
            }
        };
        if !send(&mut write, answer).await {
            return;
        }
    }
}

/// The next stream state of a subscribed connection; never without a
/// subscription, `None` once the streamer is gone.
async fn next_change(
    events: &mut Option<tokio::sync::watch::Receiver<podstage_proto::host::StreamState>>,
) -> Option<podstage_proto::host::StreamState> {
    match events {
        Some(rx) => {
            rx.changed().await.ok()?;
            Some(rx.borrow_and_update().clone())
        }
        None => std::future::pending().await,
    }
}

/// Writes one line; false when the connection is gone. An answer that did
/// not serialize goes out as `internal`.
async fn send(
    write: &mut tokio::net::unix::OwnedWriteHalf,
    line: serde_json::Result<String>,
) -> bool {
    let mut line = match line {
        Ok(line) => line,
        Err(e) => {
            tracing::warn!("an answer did not serialize: {e}");
            let fallback = ErrorAnswer::new(0, HostCode::Internal, "the answer did not serialize");
            match serde_json::to_string(&fallback) {
                Ok(line) => line,
                Err(_) => return false,
            }
        }
    };
    line.push('\n');
    write.write_all(line.as_bytes()).await.is_ok()
}

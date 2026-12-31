//! One accepted connection: which of the two things on the web port it
//! gets, and the http/1.1 exchange itself.
//!
//! The first byte decides, looked at and left in the stream: a TLS client
//! starts with a handshake record and gets the stream page ([`page`]),
//! every other one the web UI and the API ([`pipeline`]). A client that
//! sends nothing, or a TLS hello that never ends, holds its slot no longer
//! than a slow request head does: all of it falls under one
//! `SOCKET_TIMEOUT_S` counted from the accept.

use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, UnixStream};
use tokio::time::{Instant, timeout_at};

use super::deadline::WriteDeadline;
use super::{STOP_GRACE, Shared, Transport, page, pipeline};
use crate::guards::Peer;
use crate::local;
use crate::routes::Body;

/// Header lines hyper parses at most. Past it hyper answers a bare 431
/// itself; up to it the service's own guard answers with its error body.
const PARSED_HEADERS_MAX: usize = 256;

/// The record type a TLS client starts with: a handshake. No request line
/// begins with this byte.
const TLS_HANDSHAKE: u8 = 0x16;

/// Serves one connection of the unix socket.
pub(super) async fn unix(shared: Arc<Shared>, stream: UnixStream) {
    let limit = shared.limits.socket_timeout;
    let io = WriteDeadline::new(stream, limit);
    api(shared, io, Transport::Socket, limit).await;
}

/// Serves one TCP connection from `peer`: the stream page to a TLS client,
/// the web UI and the API to any other.
pub(super) async fn tcp(shared: Arc<Shared>, stream: TcpStream, peer: SocketAddr) {
    let limit = shared.limits.socket_timeout;
    let until = Instant::now() + limit;
    let peer = tcp_peer(&shared, peer, stream.local_addr().ok()).await;
    let mut stop = shared.stop.subscribe();
    let mut first = [0u8; 1];
    let read = tokio::select! {
        r = timeout_at(until, stream.peek(&mut first)) => r,
        _ = stop.wait_for(|s| *s) => return,
    };
    // Nothing came in time, or the client left.
    let Ok(Ok(1..)) = read else {
        return;
    };
    let io = WriteDeadline::new(stream, limit);
    if first[0] != TLS_HANDSHAKE {
        let left = until.saturating_duration_since(Instant::now());
        api(shared, io, Transport::Tcp(peer), left).await;
        return;
    }
    let Some(acceptor) = page::acceptor(&shared).await else {
        return;
    };
    let tls = tokio::select! {
        r = timeout_at(until, acceptor.accept(io)) => r,
        _ = stop.wait_for(|s| *s) => return,
    };
    match tls {
        Ok(Ok(tls)) => {
            let left = until.saturating_duration_since(Instant::now());
            let serving = shared.clone();
            let arrived = peer.local.map(|a| a.ip());
            http(&shared, tls, left, move |req| {
                page::answer(serving.clone(), arrived, req)
            })
            .await;
        }
        // A browser that does not know the certificate ends here, too.
        Ok(Err(e)) => log::debug!("TLS connection ended: {e}"),
        Err(_) => log::debug!("TLS connection ended: no handshake in time"),
    }
}

/// The web UI and the API on `stream`; the head must come within `head`.
async fn api<S>(shared: Arc<Shared>, stream: S, transport: Transport, head: Duration)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let serving = shared.clone();
    http(&shared, stream, head, move |req| {
        pipeline::answer(serving.clone(), transport, req)
    })
    .await;
}

/// The facts of a TCP connection, once, at its accept: the owner of the
/// peer's socket is looked up (on the blocking pool) only when both ends
/// are loopback; for any other peer it stays unread, which is not the user.
async fn tcp_peer(shared: &Arc<Shared>, peer: SocketAddr, local: Option<SocketAddr>) -> Peer {
    let mut facts = Peer {
        addr: local::canonical(peer),
        local: local.map(local::canonical),
        owner: None,
    };
    if let (true, Some(at)) = (facts.loopback(), facts.local) {
        let lookup = shared.owner.clone();
        let addr = facts.addr;
        facts.owner = tokio::task::spawn_blocking(move || lookup(addr, at))
            .await
            .ok()
            .flatten();
    }
    facts
}

/// One request and its answer on `stream`, then the connection closes. The
/// request's head must be there within `head`.
async fn http<S, F, R>(shared: &Arc<Shared>, stream: S, head: Duration, answer: F)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Fn(Request<Incoming>) -> R,
    R: Future<Output = Response<Body>>,
{
    let mut stop = shared.stop.subscribe();
    let service = service_fn(move |req| {
        let answer = answer(req);
        async move { Ok::<_, Infallible>(answer.await) }
    });
    let conn = http1::Builder::new()
        .keep_alive(false)
        .max_headers(PARSED_HEADERS_MAX)
        .timer(TokioTimer::new())
        .header_read_timeout(head)
        .serve_connection(TokioIo::new(stream), service);
    let mut conn = std::pin::pin!(conn);
    let ended = tokio::select! {
        r = conn.as_mut() => Some(r),
        _ = stop.wait_for(|s| *s) => None,
    };
    let ended = match ended {
        Some(r) => r,
        None => {
            conn.as_mut().graceful_shutdown();
            tokio::time::timeout(STOP_GRACE, conn)
                .await
                .unwrap_or(Ok(()))
        }
    };
    if let Err(e) = ended {
        log::debug!("connection ended: {e}");
    }
}

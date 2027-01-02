//! The play routes: state, the game library, start check, start and stop (jobs), preview,
//! logs, the stream ticket, Moonlight's connect facts and the streamed
//! login with its finish (jobs).
//!
//! The start gates judge the request's own caller: a token is a device,
//! the socket, the page of a local session and the calls in process are at
//! the host. A body never names its caller (R-SRV-09). A sandbox the
//! device may not open is refused `forbidden` before a lane is looked at:
//! a busy answer would name the job of a sandbox it may not open.
//!
//! The stream ticket is answered here, never as a job: a job's result is
//! readable by every caller of `jobs.get`, and the ticket carries the
//! session keys.

use std::net::{IpAddr, Ipv4Addr};

use hyper::header::{CACHE_CONTROL, ETAG, HeaderValue, IF_NONE_MATCH};
use hyper::{HeaderMap, StatusCode};
use podstage_core::auth::rights;
use podstage_core::fsx;
use podstage_core::ops::{handover, host, play};
use podstage_core::podman::argv::Listen;
use podstage_proto::Code;
use podstage_proto::api::{
    ConnectRequest, FinishLogin, LogQuery, LoginRequest, PreviewQuery, StartRequest, State,
    StopRequest, StreamRequest,
};
use sha2::{Digest, Sha256};

use super::{Answer, Body, Handler, Refusal, Reply, Req, client_sid};
use crate::guards;
use crate::jobs::Spec;
use crate::server::Shared;
use crate::static_files::matches_etag;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("play.state", state),
    ("play.library", library),
    ("play.check", check),
    ("play.start", start),
    ("play.stop", stop),
    ("play.preview", preview),
    ("play.logs", logs),
    ("play.stream", stream),
    ("play.connect", connect),
    ("play.login", login),
    ("play.finish_login", finish_login),
];

/// `GET /api/v1/state`, as the caller reads it: a device sees a job of
/// a local-only route without its progress ([`Snapshot::for_reader`]). The
/// codes of a handover are added for the device they are meant for, and the
/// address that wakes this host for every device that reached an armed
/// network card: both over TLS only, and neither enters the shared state.
///
/// [`Snapshot::for_reader`]: crate::snapshot::Snapshot::for_reader
pub fn state(shared: &Shared, req: Req) -> Answer {
    let state = shared
        .snapshot
        .for_reader(&shared.ctx, &shared.jobs, req.caller.as_ref())?;
    if let (true, Some(caller)) = (req.tls, &req.caller) {
        let offers = handover::offers(&shared.ctx, caller);
        let wake = (shared.wake)(arrival(&req));
        if !offers.is_empty() || wake.is_some() {
            let mut state = State::clone(&state);
            state.offers = (!offers.is_empty()).then_some(offers);
            state.wake = wake;
            return Reply::ok(&state);
        }
    }
    Reply::ok(&*state)
}

/// `GET /api/v1/library`, cut to the caller's sandboxes where it only
/// plays.
fn library(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&play::library(&shared.ctx, req.caller()?)?)
}

/// A start request with a sandbox a client may name.
fn start_body(req: &Req) -> Result<StartRequest, Refusal> {
    let body: StartRequest = req.json()?;
    client_sid("sandbox", body.sandbox.clone())?;
    Ok(body)
}

fn check(shared: &Shared, req: Req) -> Answer {
    let body = start_body(&req)?;
    let found = play::start_check(&shared.ctx, req.caller()?, body)?;
    Reply::ok(&found)
}

fn start(shared: &Shared, req: Req) -> Answer {
    let body = start_body(&req)?;
    let caller = req.caller()?;
    play::start_request(&shared.ctx, &caller, &body)?;
    let spec = Spec::for_route(&req.route, Some(body.sandbox.clone()))?.by(&caller);
    let ctx = shared.ctx.clone();
    let (gated, gate_as) = (body.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        || play::start_gate(&shared.ctx, gate_as, gated),
        move |job| play::start(&ctx, caller, body, job),
    )?;
    Reply::started(id)
}

/// The runtime session is stopped by its name.
fn stop(shared: &Shared, req: Req) -> Answer {
    let body: StopRequest = req.json()?;
    let caller = req.caller()?;
    rights::require(&shared.ctx, &caller, &body.sandbox)?;
    let spec = Spec::for_route(&req.route, Some(body.sandbox.clone()))?.by(&caller);
    let ctx = shared.ctx.clone();
    let (gated, gate_as) = (body.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        || play::stop_gate(&shared.ctx, &gate_as, &gated),
        move |_| play::stop(&ctx, caller, body),
    )?;
    Reply::started(id)
}

/// The PNG with an ETag of its bytes: a page asks every few seconds and
/// revalidates, `private, no-cache`.
fn preview(shared: &Shared, req: Req) -> Answer {
    let query: PreviewQuery = req.query_as(&["sandbox"], &[], &[])?;
    let png = play::preview(&shared.ctx, req.caller()?, query)?;
    let etag = format!("\"{}\"", fsx::hex(&Sha256::digest(&png)[..16]));
    let fresh = req
        .headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| matches_etag(v, &etag));
    let tag = HeaderValue::from_str(&etag)
        .map_err(|e| Refusal::new(Code::Internal, format!("the ETag is no header: {e}")))?;
    let reply = if fresh {
        Reply {
            status: StatusCode::NOT_MODIFIED,
            headers: HeaderMap::new(),
            body: Body::Bytes(None),
        }
    } else {
        Reply::bytes(StatusCode::OK, "image/png", png)
    };
    Ok(reply
        .header(ETAG, tag)
        .header(CACHE_CONTROL, HeaderValue::from_static("private, no-cache")))
}

fn logs(shared: &Shared, req: Req) -> Answer {
    let query: LogQuery = req.query_as(&["sandbox", "cursor", "limit"], &["limit"], &[])?;
    let page = play::logs(&shared.ctx, req.caller()?, query)?;
    Reply::ok(&page)
}

/// The host's address the request arrived on: the TCP connection's local
/// end, 127.0.0.1 on the unix socket.
fn arrival(req: &Req) -> IpAddr {
    req.peer
        .as_ref()
        .and_then(|p| p.local)
        .map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |l| l.ip().to_canonical())
}

/// The client's address: the TCP connection's remote end, 127.0.0.1 on
/// the unix socket (a client on this host, sent to 127.0.0.1).
fn client(req: &Req) -> IpAddr {
    req.peer
        .as_ref()
        .map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |p| {
            p.addr.ip().to_canonical()
        })
}

/// The ticket, answered synchronously (see the module); the streamer
/// takes its handshake from the client the connection's peer names
/// (`play::stream_ticket`): from that address for a client elsewhere,
/// from the address pasta hands it in from for a client on the host.
fn stream(shared: &Shared, req: Req) -> Answer {
    let body: StreamRequest = req.json()?;
    client_sid("sandbox", body.sandbox.clone())?;
    let (address, from) = (arrival(&req), client(&req));
    let ticket = play::stream_ticket(&shared.ctx, req.caller()?, body, address, from)?;
    Reply::ok(&ticket)
}

/// The arrival address first (unless it is loopback), then the LAN's; none
/// while the head's ports are closed.
fn connect(shared: &Shared, req: Req) -> Answer {
    let body: ConnectRequest = req.json()?;
    client_sid("sandbox", body.sandbox.clone())?;
    let addresses = || {
        let listen = host::listen(&shared.ctx, shared.lan_bound());
        if listen.is_ok_and(|on| on == Listen::Closed) {
            return Vec::new();
        }
        let mut all: Vec<IpAddr> = vec![arrival(&req)];
        all.retain(|a| !a.is_loopback());
        all.extend(
            guards::lan_addresses(&shared.ctx)
                .into_iter()
                .map(IpAddr::V4),
        );
        all
    };
    let info = play::connect(&shared.ctx, req.caller()?, body, addresses)?;
    Reply::ok(&info)
}

fn login(shared: &Shared, req: Req) -> Answer {
    let body: LoginRequest = req.json()?;
    client_sid("sandbox", body.sandbox.clone())?;
    let caller = req.caller()?;
    play::login_request(&shared.ctx, &caller, &body)?;
    let spec = Spec::for_route(&req.route, Some(body.sandbox.clone()))?.by(&caller);
    let ctx = shared.ctx.clone();
    let (gated, gate_as) = (body.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        || play::login_gate(&shared.ctx, gate_as, &gated),
        move |job| play::login(&ctx, caller, body, job),
    )?;
    Reply::started(id)
}

fn finish_login(shared: &Shared, req: Req) -> Answer {
    let body: FinishLogin = req.json()?;
    client_sid("sandbox", body.sandbox.clone())?;
    let caller = req.caller()?;
    rights::require(&shared.ctx, &caller, &body.sandbox)?;
    let spec = Spec::for_route(&req.route, Some(body.sandbox.clone()))?.by(&caller);
    let ctx = shared.ctx.clone();
    let (gated, gate_as) = (body.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        || play::finish_gate(&shared.ctx, gate_as, &gated),
        move |job| play::finish_login(&ctx, caller, body, job),
    )?;
    Reply::started(id)
}

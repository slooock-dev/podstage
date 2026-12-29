//! One request through the guards, in this order:
//!
//! 1. header count (431 `too_many_headers`);
//! 2. Host, exactly once and a name of this host (421 `wrong_host`);
//! 3. route: path unknown 404 `not_found`, method not on the path 405
//!    `method_not_allowed` with `Allow`;
//! 4. caller, over TCP: a socket route is 403 `local_only` at once;
//!    then the local rule (`guards::local_rule`): a local web session is
//!    the local caller, one that breaks the Host or Origin rule is
//!    refused (421, 403); everyone else needs a token on every route that
//!    is not open (401 `unauthorized`; a page sends the browser to
//!    `/login` instead);
//! 5. caller: a local route for a caller that is not local is 403
//!    `local_only`;
//! 6. query: an `/api/` route takes only declared parameters (400
//!    `invalid`); pages and files ignore the query;
//! 7. handler: a route this version does not serve is 404 `not_found`;
//! 8. body, on a route that takes one: framing, size and type (411, 413,
//!    415), Origin equal to Host (403 `bad_origin`), then the read (400
//!    `short_body`, 408 `timeout`) and the JSON object (400 `bad_json`);
//! 9. the handler, within `handler_s` (408 `timeout`, `opts::handler_limit`;
//!    job routes and the quit are not bounded): the connection's slot
//!    comes back in bounded time while the work runs on.
//!
//! The token is checked before a byte of the body is read, so an
//! anonymous client cannot make the service buffer a body. A body that is
//! not read (refused, or sent where none is taken) is drained in the
//! background up to `DRAIN_BODY_FACTOR` times the route's cap or for
//! `DRAIN_S`, with `Connection: close`: the client gets to read the answer
//! instead of a reset, and the connection's slot comes back in bounded
//! time. A body read that failed (`short_body`, `timeout`) closes the
//! connection as well: what is left of the body is unknown.
//!
//! What the transport itself cannot parse (the request line, the header
//! syntax, the length header, a transfer coding other than chunked, a
//! head past its bounds) never reaches this pipeline: hyper answers a
//! bare 400 or 431 and closes, without the error body and these headers.

use std::collections::BTreeMap;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use hyper::body::{Body as _, Incoming};
use hyper::header::{ALLOW, CACHE_CONTROL, CONNECTION, HeaderName, HeaderValue, WWW_AUTHENTICATE};
use hyper::http::request::Parts;
use hyper::{Request, Response, StatusCode};
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::{
    Body as BodyKind, Caller as RouteCaller, ErrorBody, Media, Method, Route,
};
use serde_json::Value;

use super::opts::handler_limit;
use super::{Limits, Shared, Transport, call};
use crate::auth;
use crate::guards::{self, Authority, Verdict};
use crate::routes::request::visible_headers;
use crate::routes::{self, Body, Found, Refusal, Reply, Req, ReqBody};

/// The Content-Security-Policy of every answer.
pub const CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; object-src 'none'; \
                       base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// The answer to one request; never fails, a refusal is an answer.
pub(crate) async fn answer(
    shared: Arc<Shared>,
    transport: Transport,
    req: Request<Incoming>,
) -> Response<Body> {
    let (parts, body) = req.into_parts();
    let api = parts.uri.path().starts_with("/api/");
    let mut body = Some(body);
    let mut cap = shared.limits.body_json;
    let mut close = false;
    let mut route = None;
    let reply = match guarded(&shared, transport, &parts, &mut body, &mut cap, &mut route).await {
        Ok(reply) => reply,
        Err(e) => {
            close = closes_connection(e.code);
            refusal(e, route)
        }
    };
    let mut response = Response::new(reply.body);
    *response.status_mut() = reply.status;
    *response.headers_mut() = reply.headers;
    if let Some(body) = body
        && !body.is_end_stream()
    {
        let limits = &shared.limits;
        drain(body, cap.saturating_mul(limits.drain_factor), limits.drain);
        close = true;
    }
    if close {
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
    }
    frame_headers(response.headers_mut(), api);
    response
}

async fn guarded(
    shared: &Arc<Shared>,
    transport: Transport,
    parts: &Parts,
    body: &mut Option<Incoming>,
    cap: &mut u64,
    route_id: &mut Option<&'static str>,
) -> Result<Reply, Refusal> {
    let headers = &parts.headers;
    guards::header_count(headers, shared.limits.headers_max)?;
    let host = guards::host(headers)?;
    if !guards::is_loopback(&host.name) {
        let (s, name) = (shared.clone(), host.name.clone());
        if !blocking(move || s.hosts.allows(&s.ctx, &name)).await? {
            return Err(Refusal::new(
                Code::WrongHost,
                "the Host header does not name this host",
            ));
        }
    }
    let (route, handler, captures) =
        match shared.router.find(parts.method.as_str(), parts.uri.path()) {
            Found::Route {
                route,
                handler,
                captures,
            } => (*route, handler, captures),
            Found::Method(allow) => return Err(method_not_allowed(&allow)),
            Found::None => return Err(Refusal::new(Code::NotFound, "no such route")),
        };
    *route_id = Some(route.id);
    if route.body == BodyKind::Image {
        *cap = shared.limits.body_image;
    }
    // A socket route mints what makes a local caller: nothing on TCP
    // reaches it, whatever the request carries.
    if route.caller == RouteCaller::Socket && matches!(transport, Transport::Tcp(_)) {
        return Err(Refusal::new(
            Code::LocalOnly,
            "this route answers only on the local socket",
        ));
    }
    let token = match transport {
        Transport::Socket => None,
        Transport::Tcp(_) => auth::presented(headers),
    };
    let caller = match transport {
        Transport::Socket => Some(Caller::Local),
        Transport::Tcp(peer) => {
            let verdict =
                guards::local_rule(&peer, shared.uid, headers, &host, &parts.method, |values| {
                    shared.local.live(&shared.ctx, values.iter().copied())
                });
            match verdict {
                Verdict::Local => Some(Caller::Local),
                Verdict::Refused(refusal) => return Err(refusal),
                Verdict::Device if route.caller == RouteCaller::Open => None,
                Verdict::Device => {
                    let s = shared.clone();
                    let presented = token.clone();
                    let device =
                        blocking(move || auth::device(&s.ctx, presented.as_ref())).await??;
                    match device {
                        Some(id) => Some(Caller::Device(id)),
                        None if route.method == Method::Get && route.media == Media::Html => {
                            return Ok(Reply::redirect("/login"));
                        }
                        None => return Err(unauthorized()),
                    }
                }
            }
        }
    };
    if route.caller.refuses_devices() && caller != Some(Caller::Local) {
        return Err(Refusal::new(
            Code::LocalOnly,
            "this route answers a local caller only",
        ));
    }
    let query = query_for(&route, parts.uri.query())?;
    let handler =
        handler.ok_or_else(|| Refusal::new(Code::NotFound, "not served by this version"))?;
    let req_body = match route.body {
        BodyKind::None => ReqBody::None,
        kind => read_body(&shared.limits, headers, &host, kind, *cap, body).await?,
    };
    let req = Req {
        route,
        caller,
        peer: match transport {
            Transport::Socket => None,
            Transport::Tcp(peer) => Some(peer),
        },
        token,
        captures,
        query,
        body: req_body,
        headers: visible_headers(headers),
    };
    let s = shared.clone();
    let run = blocking(move || call::run_handler(&s, handler, req));
    let Some(limit) = handler_limit(&shared.limits, &route) else {
        return run.await?;
    };
    tokio::time::timeout(limit, run).await.map_err(|_| {
        log::warn!(
            "{} ran past {} s: answered timeout, its work runs on",
            route.id,
            limit.as_secs_f32()
        );
        Refusal::new(
            Code::Timeout,
            format!(
                "the request took longer than {} s; what it started runs on",
                limit.as_secs_f32()
            ),
        )
    })??
}

/// The query of `route`. Only a GET route with a request object declares
/// parameters; there the handler decodes them. A page with a request object
/// (`/local`) gets its query too, without a refusal for one that does not
/// decode: it answers a page, never an error body. Other pages and the
/// files ignore the query.
fn query_for(route: &Route, query: Option<&str>) -> Result<BTreeMap<String, String>, Refusal> {
    let api = route.path.starts_with("/api/");
    if !api && route.request.is_none() {
        return Ok(BTreeMap::new());
    }
    let params = match query.map(routes::parse_query) {
        None => BTreeMap::new(),
        Some(Ok(params)) => params,
        Some(Err(_)) if !api => BTreeMap::new(),
        Some(Err(name)) => return Err(routes::invalid(&name, "the value does not decode")),
    };
    if (route.method != Method::Get || route.request.is_none())
        && let Some(name) = params.keys().next()
    {
        return Err(routes::invalid(name, "not a parameter of this route"));
    }
    Ok(params)
}

async fn read_body(
    limits: &Limits,
    headers: &hyper::HeaderMap,
    host: &Authority,
    kind: BodyKind,
    cap: u64,
    body: &mut Option<Incoming>,
) -> Result<ReqBody, Refusal> {
    let length = guards::content_length(headers)?;
    if length > cap {
        return Err(Refusal::new(
            Code::TooLarge,
            format!("the body is over {cap} bytes"),
        ));
    }
    guards::content_type(headers, kind)?;
    guards::origin(headers, host)?;
    let incoming = body
        .take()
        .ok_or_else(|| Refusal::new(Code::Internal, "the body was taken twice"))?;
    let read = read_exactly(incoming, length, limits.socket_timeout);
    let bytes = tokio::time::timeout(limits.body_total, read)
        .await
        .map_err(|_| {
            Refusal::new(
                Code::Timeout,
                format!(
                    "the body took longer than {} s",
                    limits.body_total.as_secs_f32()
                ),
            )
        })??;
    match kind {
        BodyKind::Image => Ok(ReqBody::Image(bytes.into())),
        _ => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => Ok(ReqBody::Json(map)),
            Ok(_) => Err(Refusal::new(Code::BadJson, "the body is no JSON object")),
            Err(e) => Err(Refusal::new(
                Code::BadJson,
                format!("the body is no JSON: {e}"),
            )),
        },
    }
}

/// Reads `length` bytes; each frame must come within `idle`.
async fn read_exactly(mut body: Incoming, length: u64, idle: Duration) -> Result<Vec<u8>, Refusal> {
    let short = || Refusal::new(Code::ShortBody, "the body ended before its Content-Length");
    let mut out = Vec::with_capacity(usize::try_from(length).unwrap_or(0).min(1 << 20));
    while (out.len() as u64) < length {
        let frame = tokio::time::timeout(idle, poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)))
            .await
            .map_err(|_| Refusal::new(Code::Timeout, "the body stopped arriving"))?;
        match frame {
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    out.extend_from_slice(&data);
                }
            }
            Some(Err(_)) | None => return Err(short()),
        }
    }
    Ok(out)
}

/// Reads and drops what the client still sends, bounded in bytes and
/// time, then lets the connection close.
fn drain(mut body: Incoming, max: u64, within: Duration) {
    tokio::spawn(async move {
        let end = tokio::time::Instant::now() + within;
        let mut seen = 0u64;
        while seen < max {
            let frame =
                tokio::time::timeout_at(end, poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)))
                    .await;
            match frame {
                Ok(Some(Ok(frame))) => {
                    seen += frame.data_ref().map_or(0, |d| d.len() as u64);
                }
                _ => break,
            }
        }
    });
}

/// Runs a core call on the blocking pool. A panic there is `internal`.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        log::error!("a request failed inside the service: {e}");
        Refusal::new(Code::Internal, "the request failed inside the service")
    })
}

fn unauthorized() -> Refusal {
    Refusal::new(
        Code::Unauthorized,
        "sign in: this route needs a device token",
    )
}

fn method_not_allowed(allow: &[&'static str]) -> Refusal {
    let mut e = Refusal::new(
        Code::MethodNotAllowed,
        format!("this path takes {}", allow.join(", ")),
    );
    e.extra.allow = Some(allow.iter().map(|m| (*m).to_owned()).collect());
    e
}

/// Whether a refusal ends the connection: a body read that failed
/// (`timeout`, `short_body`) leaves the rest of the body unknown. Set on
/// the answer as `Connection: close`. Every connection closes after one
/// answer (the transport's `keep_alive(false)`); this keeps the close for
/// a failed body read should that change.
fn closes_connection(code: Code) -> bool {
    matches!(code, Code::Timeout | Code::ShortBody)
}

/// `{"error": ...}` under the code's status, with the headers some codes
/// carry: `WWW-Authenticate` on 401, `Allow` on 405. An `internal`
/// answer carries its code and no detail; the detail goes to the log
/// with the route id, since it describes the service's inside (paths,
/// program output). The log names the route id, never the request path,
/// which can carry an invite code.
fn refusal(e: Refusal, route: Option<&str>) -> Reply {
    let mut e = e.into_inner();
    let status =
        StatusCode::from_u16(e.code.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    call::blank_internal(&mut e, route);
    let mut extra: Vec<(HeaderName, HeaderValue)> = Vec::new();
    if e.code == Code::Unauthorized {
        extra.push((
            WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"podstage\""),
        ));
    }
    if let Some(allow) = &e.extra.allow
        && let Ok(value) = HeaderValue::from_str(&allow.join(", "))
    {
        extra.push((ALLOW, value));
    }
    let bytes = serde_json::to_vec(&ErrorBody { error: e })
        .unwrap_or_else(|_| br#"{"error":{"code":"internal","detail":""}}"#.to_vec());
    let mut reply = Reply::bytes(status, "application/json", bytes);
    for (name, value) in extra {
        reply.headers.insert(name, value);
    }
    reply
}

/// The headers of every answer. `/api/` answers are `no-store` unless
/// the route set its own `Cache-Control`. No `Access-Control-*` header is
/// ever sent: another site's page gets no read of an answer.
fn frame_headers(headers: &mut hyper::HeaderMap, api: bool) {
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    if api && !headers.contains_key(CACHE_CONTROL) {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_failed_body_read_closes_the_connection() {
        assert!(closes_connection(Code::Timeout));
        assert!(closes_connection(Code::ShortBody));
        for code in [
            Code::TooLarge,
            Code::BadJson,
            Code::NotFound,
            Code::Internal,
        ] {
            assert!(!closes_connection(code), "{}", code.as_str());
        }
    }
}

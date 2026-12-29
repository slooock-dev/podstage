//! The one way from a request to a handler, for both entries: a request on
//! a listener (the pipeline) and a call in process from the service's own
//! front end (the tray). Both run [`run_handler`] and both hand a refusal
//! through [`blank_internal`], so a stop lands in the stop log and an
//! `internal` detail reaches the log, whichever entry it came by.
//!
//! What the transport's guards do (Host, token, query, body framing) has
//! no meaning for a call in process; what is left is the route's own
//! refusal, and `not_found` for a route this version does not serve.

use std::collections::BTreeMap;

use hyper::HeaderMap;
use podstage_core::run::Caller;
use podstage_proto::api::{Body as BodyKind, Method};
use podstage_proto::{ApiError, Code, Sid};
use serde_json::{Map, Value};

use super::Shared;
use crate::routes::{Answer, Body, Handler, Refusal, Req, ReqBody};

/// The route whose served answers go to the stop log.
const STOP_ROUTE: &str = "play.stop";

/// What a call in process answered: the status and the JSON body (`null`
/// for an answer without one).
#[derive(Debug, Clone, PartialEq)]
pub struct Called {
    pub status: u16,
    pub body: Value,
}

/// Runs `handler` for `req`. A `play.stop` that started its job is noted in
/// [`Shared::stops`] with the job's id: the end of that session is the
/// person's own, and the tray stays silent about it. Every entry to a
/// handler goes through here; a stop that bypassed it would be announced
/// as a session that ended on its own, silently wrong. A served request of
/// any method but GET bumps [`Shared::touches`]: what it changed (a
/// device's access request, a setting) reaches the tray without a timer.
pub(crate) fn run_handler(shared: &Shared, handler: Handler, req: Req) -> Answer {
    let changes = req.route.method != Method::Get;
    let stopping = (req.route.id == STOP_ROUTE)
        .then(|| match &req.body {
            ReqBody::Json(map) => map
                .get("sandbox")
                .and_then(Value::as_str)
                .and_then(|s| Sid::parse(s).ok()),
            _ => None,
        })
        .flatten();
    let answer = handler(shared, req);
    if let (Some(sid), Ok(reply)) = (stopping, &answer)
        && let Some(job) = json_of(&reply.body)
            .as_ref()
            .and_then(|v| v.get("job"))
            .and_then(Value::as_str)
    {
        shared.stops.note(sid, job.to_owned());
    }
    if changes && answer.is_ok() {
        shared.touched.send_modify(|n| *n = n.wrapping_add(1));
    }
    answer
}

/// Logs the detail of an `internal` refusal with the route id and blanks
/// it: the detail describes the service's inside (paths, program output)
/// and is shown to nobody. The log names the route id, never a request
/// path, which can carry an invite code.
pub(crate) fn blank_internal(e: &mut ApiError, route: Option<&str>) {
    if e.code != Code::Internal {
        return;
    }
    match route {
        Some(id) => log::error!("internal on route {id}: {}", e.detail),
        None => log::error!("internal before the route was known: {}", e.detail),
    }
    e.detail = String::new();
}

fn json_of(body: &Body) -> Option<Value> {
    match body {
        Body::Bytes(Some(bytes)) => serde_json::from_slice(bytes).ok(),
        _ => None,
    }
}

impl Shared {
    /// The route `route_id` as the local caller, with `body` when the route
    /// takes one. A route with captures or an image body is not for this
    /// entry. The handler runs on the calling thread: call it from a
    /// blocking context. A refusal comes back as the client would read it:
    /// an `internal` detail is logged and blanked.
    pub fn call_local(
        &self,
        route_id: &str,
        body: Map<String, Value>,
    ) -> Result<Called, Box<ApiError>> {
        let answer = self.call_route(route_id, body).map(|reply| Called {
            status: reply.status.as_u16(),
            body: json_of(&reply.body).unwrap_or(Value::Null),
        });
        answer.map_err(|refusal| {
            let mut e = refusal.into_inner();
            blank_internal(&mut e, Some(route_id));
            Box::new(e)
        })
    }

    fn call_route(&self, route_id: &str, body: Map<String, Value>) -> Answer {
        let (route, handler) = self
            .router
            .by_id(route_id)
            .ok_or_else(|| Refusal::new(Code::NotFound, "no such route"))?;
        let handler =
            handler.ok_or_else(|| Refusal::new(Code::NotFound, "not served by this version"))?;
        if route.path.contains('{') || route.body == BodyKind::Image {
            return Err(Refusal::new(
                Code::Internal,
                format!("{route_id} is not for a call in process"),
            ));
        }
        let body = match route.body {
            BodyKind::None => ReqBody::None,
            _ => ReqBody::Json(body),
        };
        let req = Req {
            route: *route,
            caller: Some(Caller::Local),
            peer: None,
            token: None,
            captures: Vec::new(),
            query: BTreeMap::new(),
            body,
            headers: HeaderMap::new(),
        };
        run_handler(self, handler, req)
    }
}

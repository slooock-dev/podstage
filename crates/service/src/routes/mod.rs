//! The routes: the router ([`router`]), what a handler sees ([`request`])
//! and answers ([`reply`]), and one file per area of the route table,
//! each registering its own handlers.
//!
//! How a route task adds a handler:
//! 1. write `fn name(shared: &Shared, req: Req) -> Answer` in
//!    `routes/<area>.rs`, the area being the first word of the route id;
//! 2. add `("<route id>", name)` to that file's `HANDLERS`;
//! 3. every area of the contract has its file already; a new area (a new
//!    id prefix) adds its file, its `pub mod` line and one line to the
//!    `areas!` list below;
//! 4. the guards have run: decode with `req.json()`, `req.sid(..)`, and
//!    answer `Reply::ok`, `Reply::started` (a job) or a `Refusal` (`?`).

pub mod reply;
pub mod request;
pub mod router;

pub use reply::{Answer, Body, Refusal, Reply};
pub use request::{Req, ReqBody, client_sid, decode_body, invalid, parse_query};
pub use router::{Captures, Found, Router};

use hyper::StatusCode;
use hyper::header::{CACHE_CONTROL, ETAG, HeaderValue, IF_NONE_MATCH};
use podstage_core::error::Result;
use podstage_core::games::art::Served;
use podstage_proto::Code;
use podstage_proto::api::ROUTES;

use crate::server::Shared;
use crate::static_files::matches_etag;

/// A route's handler. Runs on the blocking pool; may call the core.
pub type Handler = fn(&Shared, Req) -> Answer;

// Declared one by one: rustfmt does not follow a module declared inside a
// macro, and the gate's fmt step would pass over it, silently.
pub mod auth;
pub mod devices;
pub mod games;
mod handover;
pub mod jobs;
pub mod open;
pub mod play;
pub mod sandboxes;
pub mod saves;
pub mod settings;
pub mod setup;
pub mod steam;

/// Builds [`AREAS`] from the area names.
macro_rules! areas {
    ($($area:ident),+ $(,)?) => {
        /// Every area with its handler table: `(area, [(route id, handler)])`.
        pub static AREAS: &[(&str, &[(&str, Handler)])] =
            &[$((stringify!($area), $area::HANDLERS)),+];
    };
}

areas! {
    auth,
    devices,
    games,
    jobs,
    open,
    play,
    sandboxes,
    saves,
    settings,
    setup,
    steam,
}

/// The handlers of every area, by route id. Each area file is the one
/// place its handlers are listed (the route id's first word names its
/// area); a unit test holds that convention.
pub fn handlers() -> Vec<(&'static str, Handler)> {
    AREAS
        .iter()
        .flat_map(|(_, table)| table.iter().copied())
        .collect()
}

/// The router of this version: the contract's routes and every area's
/// handlers. Fails when a route has no handler ([`Router::build`]).
pub fn table() -> Result<Router> {
    Router::build(ROUTES, &handlers())
}

/// [`table`] with each stand-in replacing the area's handler of its route
/// id. Test feature `stand-ins` only.
#[cfg(feature = "stand-ins")]
pub fn table_with(stand_ins: &[(&'static str, Handler)]) -> Result<Router> {
    let mut all = handlers();
    all.retain(|(id, _)| !stand_ins.iter().any(|(s, _)| s == id));
    all.extend_from_slice(stand_ins);
    Router::build(ROUTES, &all)
}

/// `served` as the answer of a picture route, revalidated by its ETag.
fn picture(req: &Req, served: Served) -> Answer {
    let fresh = req
        .headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| matches_etag(v, &served.etag));
    let reply = if fresh {
        let mut reply = Reply::bytes(StatusCode::NOT_MODIFIED, served.mime, "");
        reply.body = Body::Bytes(None);
        reply
    } else {
        Reply::bytes(StatusCode::OK, served.mime, served.data)
    };
    let etag = HeaderValue::from_str(&served.etag)
        .map_err(|_| Refusal::new(Code::Internal, "the ETag is no header value"))?;
    Ok(reply
        .header(ETAG, etag)
        .header(CACHE_CONTROL, HeaderValue::from_static("private, no-cache")))
}

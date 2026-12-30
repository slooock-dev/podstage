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

use podstage_core::error::Result;
use podstage_proto::api::ROUTES;

use crate::server::Shared;

/// A route's handler. Runs on the blocking pool; may call the core.
pub type Handler = fn(&Shared, Req) -> Answer;

// Declared one by one: rustfmt does not follow a module declared inside a
// macro, and the gate's fmt step would pass over it, silently.
pub mod auth;
pub mod devices;
pub mod games;
pub mod jobs;
pub mod open;
pub mod play;
pub mod sandboxes;
pub mod saves;
pub mod settings;
pub mod setup;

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

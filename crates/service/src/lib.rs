//! The podstage service: the HTTP API on the unix socket and on TCP
//! (loopback for the local web session, the LAN address while LAN access
//! is on), the tray on the session bus, and the companion that keeps the
//! head Moonlight reaches. One process, `podstage serve`.
//!
//! The async runtime and the HTTP stack live in this crate only; the core
//! stays synchronous and every core call runs on the blocking pool (or on
//! a job's own thread). A request passes the guards of [`server`] in a
//! fixed order before a handler of [`routes`] sees it.

pub mod auth;
pub mod awake;
pub mod companion;
pub mod discovery;
pub mod guards;
pub mod handover;
pub mod image_build;
pub mod jobs;
pub mod local;
pub mod logger;
pub mod notify;
pub mod nvidia_part;
pub mod requests_watch;
pub mod routes;
pub mod server;
pub mod snapshot;
pub mod static_files;
pub mod steam_work;
pub mod tray;
pub mod unit;
pub mod wake;

pub use server::{
    HANDLER_UNBOUNDED, Limits, Running, ServeOpts, Shared, handler_limit, run, start,
};

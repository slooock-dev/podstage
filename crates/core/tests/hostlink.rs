//! The session's link to its streamer and what goes with it (design 6.11,
//! host contract): a start that ends at `hello` and stops again without
//! one that fits, the contract label gate, a stop that tells a proven
//! streamer to stop, the login kind, the runtime session (healthcheck and
//! attached), the maintenance guards while it runs, the link's own bounds,
//! the requests code inside a session sends as files, and the host's part of
//! the interim save sync. The streamer is the testkit's fake, on a real
//! socket; podman is the fake table.

use podstage_testkit::session_scene as scene;

#[path = "hostlink/attached.rs"]
mod attached;
#[path = "hostlink/contract.rs"]
mod contract;
#[path = "hostlink/interim.rs"]
mod interim;
#[path = "hostlink/requests.rs"]
mod requests;
#[path = "hostlink/runtime.rs"]
mod runtime;
#[path = "hostlink/start.rs"]
mod start;
#[path = "hostlink/wire.rs"]
mod wire;

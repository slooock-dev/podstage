//! The start and the stop of a session (F-SES-01, F-SES-04, R-RUN-01 to
//! R-RUN-10, R-RUN-18): the real locks, state files, session files and
//! port probe, against podman's table and a scripted `podman run`.

use podstage_testkit::session_scene as scene;

#[path = "lifecycle/game.rs"]
mod game;
#[path = "lifecycle/gone.rs"]
mod gone;
#[path = "lifecycle/input.rs"]
mod input;
#[path = "lifecycle/lan.rs"]
mod lan;
#[path = "lifecycle/leftovers.rs"]
mod leftovers;
#[path = "lifecycle/links.rs"]
mod links;
#[path = "lifecycle/reap.rs"]
mod reap;
#[path = "lifecycle/refusals.rs"]
mod refusals;
#[path = "lifecycle/slice.rs"]
mod slice;
#[path = "lifecycle/start.rs"]
mod start;
#[path = "lifecycle/steam.rs"]
mod steam;
#[path = "lifecycle/stop.rs"]
mod stop;
#[path = "lifecycle/tools.rs"]
mod tools;

//! The podstage client: sign in at a host, list the sandboxes a device may
//! open, start and stream one with `podstage-play`; set
//! itself up (data folder, Steam shortcut) and update from its host. The
//! screens run on the SDL widgets of `podstage-sdlui`; everything behind
//! them is plain Rust, so tests drive it without a window.

pub mod args;
pub mod contact;
pub mod flow;
pub mod launchsh;
pub mod paths;
pub mod play;
pub mod screens;
pub mod setup;
pub mod shortcut;
pub mod state;
pub mod steaminput;
pub mod stream;
pub mod update;
pub mod wake;

pub use podstage_client::{discover, mdns};

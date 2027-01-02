//! `podstage-play`: the native stream client, one stream per process. The
//! client starts it with a ticket file and follows its stdout. The parts are
//! library modules so the tests reach them without a window; the main loop
//! is the binary's.

pub mod args;
pub mod arrivals;
pub mod audio;
pub mod conn;
pub mod cursor;
pub mod events;
pub mod faults;
pub mod ffi;
pub mod hdr;
pub mod input;
pub mod jitter;
pub mod menu;
pub mod overlay;
pub mod pads;
pub mod phase;
pub mod pointer;
pub mod present;
pub mod slow;
pub mod stats;
pub mod ticket;
pub mod trackpad;
pub mod video;

//! `podstage-play`: the native stream client, one stream per process. The
//! client starts it with a ticket file and follows its stdout. The parts are
//! library modules so the tests reach them without a window; the main loop
//! is the binary's.

pub mod args;
pub mod audio;
pub mod conn;
pub mod events;
pub mod faults;
pub mod ffi;
pub mod input;
pub mod jitter;
pub mod overlay;
pub mod pads;
pub mod present;
pub mod stats;
pub mod ticket;
pub mod video;

/// The overlay's language for a locale (`de_DE.UTF-8`): German or English.
pub fn lang(locale: &str) -> &'static str {
    if locale.starts_with("de") { "de" } else { "en" }
}

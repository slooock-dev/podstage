//! Session volume through `pactl` on the default sink, in 5 % steps.
//!
//! The launcher keeps the value itself and only ever sets it: a read back
//! is not reliable on every backend (R-LCH-10). There is no mute.

use std::time::Duration;

use podstage_core::run::{Cmd, Outcome, Runner};

pub const STEP: i32 = 5;
pub const START: u8 = 100;

/// Sets `current` plus `delta` percent, within 0 to 100 and on a multiple of
/// the step; None when `pactl` fails.
pub fn step(runner: &dyn Runner, current: u8, delta: i32) -> Option<u8> {
    let raw = i32::from(current) + delta;
    let new = ((raw + STEP / 2) / STEP * STEP).clamp(0, 100);
    let cmd = Cmd::new("pactl")
        .args(["set-sink-volume", "@DEFAULT_SINK@"])
        .arg(format!("{new}%"))
        .timeout(Duration::from_secs(3));
    match runner.run(&cmd) {
        Outcome::Ran { status: 0, .. } => u8::try_from(new).ok(),
        other => {
            log::warn!("{}: {other:?}", cmd.display());
            None
        }
    }
}

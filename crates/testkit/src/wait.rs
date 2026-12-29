//! The one bound of a condition wait. A test waits for a condition or an
//! event, never for an amount of time: its verdict must not depend on how
//! fast the machine runs. [`LIVENESS`] only ends a wait that would hang:
//! a run under load (parallel gates, a compile beside it) stays far below
//! it, a hang still fails.

use std::thread;
use std::time::{Duration, Instant};

use crate::fail;

/// The ceiling of every condition wait. Lowered, a slow run under load
/// fails a test whose condition held a moment later; the failure names the
/// wait, not the cause.
pub const LIVENESS: Duration = Duration::from_secs(60);

/// How often [`until`] looks again.
const POLL: Duration = Duration::from_millis(10);

/// The instant at which a wait that starts now gives up.
pub fn deadline() -> Instant {
    Instant::now() + LIVENESS
}

/// Returns once `done` is true; fails the test naming `what` when it is
/// still false after [`LIVENESS`].
pub fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = deadline();
    while !done() {
        if Instant::now() >= end {
            fail(format!("waited {LIVENESS:?} until {what}"));
        }
        thread::sleep(POLL);
    }
}

/// The first `Some` of `found`; fails the test naming `what` when there is
/// none after [`LIVENESS`].
pub fn until_some<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let end = deadline();
    loop {
        if let Some(value) = found() {
            return value;
        }
        if Instant::now() >= end {
            fail(format!("waited {LIVENESS:?} for {what}"));
        }
        thread::sleep(POLL);
    }
}

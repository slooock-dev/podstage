//! The port probe before a start (R-RUN-11). A held stream port is never
//! reported by the server that needs it: the stream server exits at once
//! or runs without that listener, and the caller hears nothing. So every
//! port must bind here first.

use std::thread;
use std::time::{Duration, Instant};

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::sys::Procs;
pub use crate::sys::{Port, Proto};

/// How often a held port is tried again while the probe waits.
const POLL: Duration = Duration::from_millis(500);

/// Returns once `procs` answers every port of `ports` free
/// ([`Procs::port_held`]); tried again every 500 ms for `wait`.
/// `SystemProcs` binds each on every address as pasta binds a published
/// port (`-p <port>:<port>/<proto>` without a host address); a test table
/// answers in place of the bind. After `wait`, `Code::PortBusy` with the
/// extras `port` and `proto` of the first port still held. A socket that
/// cannot be created is `Code::Internal`.
pub fn probe_on(procs: &dyn Procs, ports: &[Port], wait: Duration) -> Result<()> {
    // A bound too long to represent waits without end.
    let deadline = Instant::now().checked_add(wait);
    loop {
        let mut held = None;
        for port in ports {
            if procs.port_held(*port)? {
                held = Some(*port);
                break;
            }
        }
        let Some(port) = held else {
            return Ok(());
        };
        let left = match deadline {
            Some(d) => d.saturating_duration_since(Instant::now()),
            None => POLL,
        };
        if left.is_zero() {
            return Err(busy(port));
        }
        thread::sleep(left.min(POLL));
    }
}

fn busy(port: Port) -> Error {
    let proto = port.proto.as_str();
    Error::new(
        Code::PortBusy,
        format!(
            "{proto} port {} of the stream is in use on this host; try again in a moment, or move the sandbox's ports",
            port.port
        ),
    )
    .with("port", port.port)
    .with("proto", proto)
}

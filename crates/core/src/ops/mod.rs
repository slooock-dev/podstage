//! The one way in: every function the CLI and the service call. A surface
//! holds no rule of its own; it maps its input to these calls and their
//! results to its output.

pub mod devices;
pub mod fs;
pub mod game_files;
pub mod games;
pub mod handover;
pub mod host;
pub mod idle;
pub mod play;
pub mod sandboxes;
pub mod saves;
pub mod settings;
pub mod setup;
pub mod steam;

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::run::Caller;

/// Refuses a device with `local_only`, before anything is read: what
/// follows starts a program on the desktop, runs a line as root or
/// changes a host path sessions mount or a device's file access reaches.
/// The service refuses a local route to a device before its handler;
/// this holds for every other caller of the core and for the fields a
/// route of any caller refuses.
fn local_only(caller: &Caller, what: &str) -> Result<()> {
    match caller {
        Caller::Local => Ok(()),
        Caller::Device(_) => Err(Error::new(
            Code::LocalOnly,
            format!("{what} answers only a caller at the host"),
        )),
    }
}

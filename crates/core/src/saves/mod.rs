//! Save sync for games with save pairs: a host folder and a sandbox folder
//! kept equal through a vault of agreed state and snapshots (R-SAV-01 to
//! R-SAV-26). The engine and the reconcile run in a session; the plan of a
//! start, the status and the host's guards and requests run on the host.
//!
//! The rules a rewrite breaks most easily, each silent when broken:
//!
//! - A side that cannot be read is never an empty side (R-SAV-01):
//!   mirroring "nothing" deletes the other side's saves. The pair is left
//!   out of the run, the others go on.
//! - A name that is anything but a regular file or a folder on either side
//!   (a link, a fifo, a socket, a device) is outside the sync on both
//!   sides and outside the agreed state, with everything at or below it:
//!   not compared, not copied, not deleted. A run that sees one drops the
//!   agreed entries there; kept, they would read as deleted once the name
//!   goes, and the next push would delete the other side's real files.
//! - A pair's agreed state belongs to its identity `[host_real, session
//!   path]` and follows only a folder that was really moved (R-SAV-08).
//! - Every write to a side is preceded by a snapshot of it (R-SAV-05).
//! - A game that left a process behind syncs ahead only by the rules of
//!   [`interim`]; its marker stays, and the post still counts.
//! - A game is alive by its recorded pid (start time and pid namespace),
//!   by the marker in a process environment, or by a held prefix lock;
//!   engine runs never count (R-SAV-11 to R-SAV-14).

pub mod candidates;
pub mod engine;
pub mod host;
pub mod interim;
pub mod liveness;
pub mod mirror;
pub mod pairs;
pub mod pending;
pub mod plan;
pub mod reconcile;
pub mod status;
pub mod tree;
pub mod vault;
pub mod watch;

mod decide;
pub(crate) mod rebase;
mod run;
pub(crate) mod text;

pub use run::{FROM_SANDBOX, KEEP_SNAPSHOTS};

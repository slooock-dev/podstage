//! `launch.sh`: the target of the Steam shortcut and the menu entry, in the
//! data folder beside the placed client. It runs `podstage.AppImage client`
//! with `PODSTAGE_LAUNCHER=1` exported, and rolls back to
//! `podstage.AppImage.prev` when the marker `update-pending` shows a used
//! attempt (1 or more): the new client deletes the marker once its hello
//! call ended ([`crate::update::confirm_started`]).
//!
//! The 0.10 client wrote the same file and reads the same marker, so the
//! contract holds both ways: either version updates to the other and rolls
//! back through whichever script is placed. Another file name, argument or
//! marker meaning strands an installed client on a version that never
//! comes up, silently.

use std::io;
use std::path::Path;

/// The script's file name in the data folder.
pub const NAME: &str = "launch.sh";

/// The script, byte for byte.
pub const SCRIPT: &str = include_str!("../assets/launch.sh");

/// The value the script exports as `PODSTAGE_LAUNCHER`; the client takes
/// any non-empty value as a start through it.
pub const LAUNCHER_VALUE: &str = "1";

/// Writes [`SCRIPT`] to `dir`/[`NAME`], mode 0755, through a temp file and
/// a rename. False when it held these bytes already.
pub fn write(dir: &Path) -> io::Result<bool> {
    crate::setup::install_bytes(&dir.join(NAME), SCRIPT.as_bytes(), 0o755)
}

//! Why an order failed: keys of the catalog, each surface translates them.

use podstage_proto::{Blocker, Code};

use crate::i18n::code_sentence;

pub(super) const ASKS: &str = crate::tr_key!(
    "Steam asks something for this game or the account may not own it. Open Steam once in the stream."
);
/// For the host's own folder: what it waits for no session shows.
pub(super) const ASKS_SHARED: &str = crate::tr_key!(
    "Steam asks something for this game or the account may not own it. Install it from Steam in the stream instead: it then belongs to that sandbox alone."
);
pub(super) const NO_SPACE: &str = crate::tr_key!("There is not enough free space for this game.");
pub(super) const SIGNED_OUT: &str = crate::tr_key!("The sandbox is no longer signed in to Steam.");
pub(super) const FILES: &str =
    crate::tr_key!("The game's files could not be changed. The log says why.");
pub(super) const NO_FOLDER: &str =
    crate::tr_key!("The folder for Steam's games is missing. Connect its drive.");
const NO_STEAM: &str = crate::tr_key!("Steam did not start. The log says why.");
pub(super) const DIED: &str =
    crate::tr_key!("Steam ended before the game was done. Order it again.");
pub(super) const TAKEN: &str =
    crate::tr_key!("Another game uses the folder this one installs into. Remove that one first.");
pub(super) const DESKTOPS: &str = crate::tr_key!(
    "The desktop's Steam has to update this game: it has begun to, or the sandbox may not write its library or would load other files."
);
pub(super) const NOT_TOLD: &str = crate::tr_key!(
    "The update is there, but the desktop's Steam could not be told and loads it again. The log says why."
);
const NO_PORT: &str = crate::tr_key!(
    "Another program uses a port of this sandbox. Give the sandbox other ports or end that program."
);

/// Why Steam's start was refused with `code`: the sentence of the first
/// `gate`, or of the code.
pub(super) fn refused(code: Code, gate: Option<&Blocker>) -> String {
    let said = match (gate, code) {
        (Some(gate), _) => code_sentence("en", gate.code),
        (None, Code::GpuUnknown) => code_sentence("en", code),
        (None, Code::PortBusy) => Some(NO_PORT.to_owned()),
        (None, _) => None,
    };
    said.unwrap_or_else(|| NO_STEAM.to_owned())
}

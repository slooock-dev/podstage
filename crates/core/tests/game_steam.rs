//! Games in Steam's files: the shortcut sync against the recordings and
//! its guards, the own-prefix stamps, and the appid carry of a sandbox's
//! own prefix with its record, its set-aside of a backup at the target and
//! its proof of a settled move.
//!
//! podman never runs: a scripted runner or the testkit's table answers;
//! `/proc` is a scripted process table.

#[path = "game_steam/aside.rs"]
mod aside;
#[path = "game_steam/carry.rs"]
mod carry;
#[path = "game_steam/forget.rs"]
mod forget;
#[path = "game_steam/mapping.rs"]
mod mapping;
#[path = "game_steam/settle.rs"]
mod settle;
#[path = "game_steam/shortcuts.rs"]
mod shortcuts;
#[path = "game_steam/stamps_art.rs"]
mod stamps_art;
#[path = "game_steam/switch.rs"]
mod switch;
#[path = "game_steam/userdata.rs"]
mod userdata;
#[path = "game_steam/world.rs"]
pub(crate) mod world;

use crate::prefix::support as pfx;
use crate::provision::scene;

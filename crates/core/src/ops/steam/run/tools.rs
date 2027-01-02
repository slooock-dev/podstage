//! The compat tool a game runs with, when it is not at the place yet.
//! Steam takes it along with the game, but crashes over that in more than
//! half of its starts; a tool asked for alone it loads with its runtime.

use std::path::Path;

use crate::sandbox::compat;
use crate::steam::installed::Steamapps;
use crate::steam::owned;
use crate::steam::owned::tools::{self, Tool};

/// What is missing at `at` of the tool the Steam of `home` runs `appid`
/// with: the tool last, its runtimes before it.
pub(super) fn missing(home: &Path, at: &Steamapps, appid: u32) -> Vec<Tool> {
    let mapped = compat::mapped_tools(home).unwrap_or_else(|e| {
        log::warn!("the compat tool of app {appid} is not known: {e}");
        Default::default()
    });
    let named = |id: u32| mapped.get(&id).filter(|tool| !tool.is_empty());
    let windows = || {
        let owned = owned::read(home).ok();
        owned.is_some_and(|o| o.games.get(&appid).is_some_and(|g| !g.linux))
    };
    // The entry 0 is for the games without a build for Linux.
    let Some(tool) = named(appid).or_else(|| named(0).filter(|_| windows())) else {
        return Vec::new();
    };
    let mut needed = tools::needed(home, tool);
    needed.retain(|tool| !at.has(tool.appid));
    needed
}

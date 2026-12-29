//! Non-Steam games: the typed entry and its rules (`model`), the folders a
//! game brings into a session (`mounts`), its artwork (`art`), its own
//! copies of single host files (`own`), the MO2 instance a start file
//! names (`mo2`), its entry in the sandbox Steam (`shortcuts`), its record
//! in the session's games list (`manifest`) and the move of a sandbox's own
//! prefix to a new shortcut appid (`carry`).

pub mod art;
pub mod carry;
pub mod manifest;
pub mod mo2;
pub mod model;
pub mod mounts;
pub mod outward;
pub mod own;
pub mod places;
pub mod shortcuts;

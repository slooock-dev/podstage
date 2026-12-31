//! The launcher as a window of the streamer's compositor (ferriscope).

use std::fs;

/// The process name ferriscope looks for beside the launcher's arguments
/// (`podstage_core::session::files::LAUNCHER_ARGS`).
const REAPER: &str = "reaper";

/// Makes the launcher a client of that compositor, before SDL starts: the
/// value of SDL's `SDL_VIDEO_DRIVER`.
///
/// ferriscope without Steam ranks a window with an app id over one
/// without, a Wayland window over an X11 one, and the newer of two Wayland
/// windows over the older. Every X11 window has an id. A Wayland window
/// has one if a process at or above its own is named `reaper` and has the
/// arguments of a Steam reaper, as Steam's has for a game: this process
/// takes the name, and the games below it have the id too. So a Wayland
/// game comes up over the launcher, and the launcher over a game of either
/// kind; an X11 game shows once the launcher hides.
///
/// Another name or other arguments break this with no message. A Wayland
/// launcher without the id stays behind every X11 game, Proton's included,
/// while its overlay holds the pads: the game is deaf and nothing shows
/// why. An X11 launcher covers every Wayland game. Nothing reaches a
/// game's environment: umu and Steam's library go by `SteamAppId`,
/// `SteamGameId` and `GAMEID`, which this leaves alone.
pub fn video_driver() -> &'static str {
    match fs::write("/proc/self/comm", REAPER) {
        Ok(()) => "wayland,x11",
        Err(e) => {
            log::warn!("no app id for the windows, a Wayland game stays hidden: {e}");
            "x11,wayland"
        }
    }
}

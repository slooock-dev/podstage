//! `podstage touch-pin` (F-IMG-07): keeps the nested gamescope's touch
//! click mode on the pin. Runs as gamescope's child, which gives it
//! `DISPLAY` and `GAMESCOPE_WAYLAND_DISPLAY`.
//!
//! The nested gamescope routes the streamer's pointer motion through its
//! touch path. Steam writes `STEAM_TOUCH_CLICK_MODE=4` (passthrough) to the
//! X root whenever its UI has focus after controller input, gamescope
//! adopts it, and mode 4 drops that motion: clicks land at a stale cursor
//! position, silently. The role sets the pin once, then follows the
//! property and sets the pin again on every write that differs from it.
//! `gamescopectl touch_click_mode` without a value sets 0 and never reads,
//! so the current mode comes from the property only.

use std::time::Duration;

use crate::run::{Cmd, Ctx, Outcome};

use super::FAILED;

/// The root property Steam writes.
const PROPERTY: &str = "STEAM_TOUCH_CLICK_MODE";

/// What one `gamescopectl` call may take: a hung one must never hold the
/// watcher, and Steam starts beside it.
const SET_TIMEOUT: Duration = Duration::from_secs(5);

/// What the watcher keeps of `xprop`'s output besides the lines it reads.
const KEPT: usize = 4096;

/// The pin when the environment names none: warp and click.
pub const DEFAULT_PIN: &str = "1";

/// The value that leaves Steam's choice alone.
pub const STEAM_CHOICE: &str = "steam";

/// `podstage touch-pin`: pins `pin` (a mode number, or [`STEAM_CHOICE`]
/// for no pin, exit 0) and follows the property until `xprop` ends. A
/// failed set is a line, not an end: the watcher sets the pin on Steam's
/// first write. The end of the watch is a line too, with exit
/// [`FAILED`]: the next Steam write then leaves pointer input dead.
pub fn run(ctx: &Ctx, pin: &str) -> i32 {
    if pin == STEAM_CHOICE {
        return 0;
    }
    if pin.is_empty() || !pin.bytes().all(|b| b.is_ascii_digit()) {
        say(&format!(
            "touch click mode {pin:?} is no number; nothing pinned"
        ));
        return FAILED;
    }
    if set(ctx, pin) {
        say(&format!("touch click mode pinned to {pin}"));
    } else {
        say("touch click mode pin: gamescopectl failed; the watcher sets it on Steam's next write");
    }
    let spy = Cmd::new("xprop")
        .args(["-spy", "-root", PROPERTY])
        .timeout(Duration::MAX)
        .max_output(KEPT);
    let outcome = ctx.run.run_lines(&spy, &mut |_, line| {
        if let Some(mode) = mode_of(line)
            && mode != pin
        {
            set(ctx, pin);
        }
    });
    if let Outcome::NotFound = outcome {
        say("touch click mode pin: xprop is missing");
    }
    say("touch click mode pin stopped, pointer input in Big Picture may be dead");
    FAILED
}

/// The mode of one `xprop` line, `STEAM_TOUCH_CLICK_MODE(CARDINAL) = 4`;
/// None for any other line (`not found` before Steam's first write).
fn mode_of(line: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(line).ok()?;
    let (_, value) = text.rsplit_once("= ")?;
    let value = value.trim();
    (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())).then_some(value)
}

/// `gamescopectl touch_click_mode <pin>`; whether it exited 0.
fn set(ctx: &Ctx, pin: &str) -> bool {
    let cmd = Cmd::new("gamescopectl")
        .args(["touch_click_mode", pin])
        .timeout(SET_TIMEOUT);
    matches!(ctx.run.run(&cmd), Outcome::Ran { status: 0, .. })
}

fn say(message: &str) {
    eprintln!("podstage touch-pin: {message}");
}

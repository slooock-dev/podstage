//! The app a session's streamer starts: `session.json`'s `app`, and the
//! `app` a launch's `prepare` sends in its place. Its target, Steam or the
//! launcher, runs in the streamer's own compositor (ferriscope), which
//! takes size, refresh rate and HDR from the client's mode, sets `DXVK_HDR`
//! for an HDR stream and hands every app its Vulkan layer: a game presents
//! through it.
//!
//! A queued app starts through `launch-when-ready` of the read-only binary,
//! which the session cannot replace. Steam ignores a `steam://rungameid/`
//! on its own command line for a shortcut, silently, so the app is launched
//! once Steam's UI is up, never by Steam's arguments.

use podstage_proto::host::AppCommand;

use crate::config::Surface;
use crate::saves::reconcile::SESSION_BIN;
use crate::session::Kind;

/// The app of the podstage surface: the image's wrapper, which restarts
/// `/usr/local/bin/podstage-launcher` after every exit. Run as the launcher
/// alone, an exit blacks the stream.
pub const LAUNCHER: [&str; 2] = ["/usr/local/bin/podstage-entrypoint", "launcher"];

/// The app id of [`LAUNCHER_ARGS`]. No game has it: Steam's own ids have at
/// most 24 bits, a shortcut's have the top bit.
pub const LAUNCHER_APP: u32 = 0x7fff_ffff;

/// The launcher's arguments: the streamer's compositor reads
/// [`LAUNCHER_APP`] from them for the launcher's windows and those of the
/// games below it (podstage-launcher, `compositor`). Changed, windows stay
/// hidden behind others, silently.
pub const LAUNCHER_ARGS: [&str; 2] = ["SteamLaunch", "AppId=2147483647"];

/// What a session's app shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum App {
    /// Steam's gamepad UI.
    BigPicture,
    /// The podstage launcher.
    Launcher,
    /// Steam's sign-in: Steam's gamepad UI, which asks for the account
    /// while none is signed in.
    Login,
    /// Steam alone, which works on the orders for its games.
    Orders,
}

impl App {
    /// The app of a start of `kind` on `surface`: a login signs in to
    /// Steam on any surface.
    pub fn of(kind: Kind, surface: Surface) -> App {
        match (kind, surface) {
            (Kind::Login, _) => App::Login,
            (Kind::Orders, _) => App::Orders,
            (Kind::Play, Surface::Bigpicture) => App::BigPicture,
            (Kind::Play, Surface::Podstage) => App::Launcher,
        }
    }

    /// The title the streamer shows.
    pub fn title(self) -> &'static str {
        match self {
            App::BigPicture => "Steam Big Picture",
            App::Launcher => "podstage",
            App::Login => "Steam sign-in",
            App::Orders => "Steam",
        }
    }

    /// The program: Steam or the launcher.
    fn target(self) -> &'static [&'static str] {
        match self {
            App::BigPicture | App::Login => &["steam", "-gamepadui"],
            App::Orders => &["steam", "-silent"],
            App::Launcher => &LAUNCHER,
        }
    }

    /// Steam picks the compositor's window (`steam_integration`). Without
    /// Steam nothing sets the atoms the compositor then waits for, and the
    /// launcher never shows.
    fn steam(self) -> bool {
        !matches!(self, App::Launcher)
    }
}

/// The Steam app a launch starts once Steam's UI is up: an app id, or the
/// 64-bit id of a shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Queued {
    pub app: u64,
    /// The helper says when the game is over: the session ends with it.
    pub reports_end: bool,
}

/// `$0` of the script, as `ps` lists it.
const NAME: &str = "podstage-app";

/// The app command of `app`: the target alone, the launcher with
/// [`LAUNCHER_ARGS`]. `queued` is launched on Big Picture alone: a shell
/// starts `launch-when-ready` for it, then becomes the target. Another app
/// ignores it: without Steam nothing launches it. The id goes into the
/// script as digits only (a `u64`): no text of a caller reaches the shell.
pub fn command(app: App, queued: Option<Queued>) -> AppCommand {
    let mut c: Vec<String> = Vec::new();
    if let Some(queued) = queued.filter(|_| app == App::BigPicture) {
        let id = queued.app;
        let report = if queued.reports_end {
            " --report-end"
        } else {
            ""
        };
        let script = format!("\"{SESSION_BIN}\" launch-when-ready {id}{report} &\nexec \"$@\"");
        c.extend(["/bin/sh", "-c", &script, NAME].map(str::to_owned));
    }
    c.extend(app.target().iter().map(|s| (*s).to_owned()));
    if app == App::Launcher {
        c.extend(LAUNCHER_ARGS.map(str::to_owned));
    }
    AppCommand {
        title: app.title().to_owned(),
        command: c,
        steam_integration: app.steam(),
    }
}

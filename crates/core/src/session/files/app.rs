//! The app a session's streamer starts: `session.json`'s `app`, and the
//! `app` a launch's `prepare` sends in its place. gamescope runs nested in
//! the streamer's compositor at the client's mode; its child starts the
//! session helpers, then the surface's target. The helpers run as
//! gamescope's children because only they see its Wayland socket and its
//! X display: the app sandbox has a runtime folder of its own.
//!
//! The helpers: `perf-probe` (with `perf_metrics` on) and `touch-pin` of
//! the HOME copy of the binary (the copy the stubs run, which the app
//! sandbox sees), a loop that re-asserts gamescope's `composite_force`
//! every 10 s: Steam turns composition off at its start, and gamescope
//! then presents planes the streamer composes wrong (regions that move
//! flicker with stale content), silently; the preview loop ([`PREVIEW`],
//! with a preview interval); and for a queued app
//! `launch-when-ready` of the read-only binary, which the session cannot
//! replace. Steam ignores a `steam://rungameid/` on its own command line
//! for a shortcut, silently, so the app is launched once Steam's UI is
//! up, never by Steam's arguments.

use podstage_proto::host::{AppCommand, Mode};

use crate::config::{SANDBOX_HOME, Surface};
use crate::runner::STAGED;
use crate::saves::reconcile::SESSION_BIN;
use crate::session::Kind;

/// gamescope's app for the podstage surface: the image's wrapper, which
/// restarts `/usr/local/bin/podstage-launcher` after every exit. Run as the
/// launcher alone, an exit blacks the stream.
pub const LAUNCHER: [&str; 2] = ["/usr/local/bin/podstage-entrypoint", "launcher"];

/// The mode of an app whose sandbox names no size (it asks at each start
/// and the start sent none): the config's default, `deck`.
pub const FALLBACK_MODE: Mode = Mode {
    width: 1280,
    height: 800,
    fps: 60,
};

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
}

impl App {
    /// The app of a start of `kind` on `surface`: a login signs in to
    /// Steam on any surface.
    pub fn of(kind: Kind, surface: Surface) -> App {
        match (kind, surface) {
            (Kind::Login, _) => App::Login,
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
        }
    }

    /// gamescope's app: Steam or the launcher.
    fn target(self) -> &'static [&'static str] {
        match self {
            App::BigPicture | App::Login => &["steam", "-gamepadui"],
            App::Launcher => &LAUNCHER,
        }
    }

    /// Steam picks gamescope's window (`-e`). Without Steam nothing sets
    /// the atoms gamescope then waits for, and the launcher never shows.
    fn steam(self) -> bool {
        !matches!(self, App::Launcher)
    }
}

/// `$0` of both scripts, as `ps` lists them.
const NAME: &str = "podstage-app";

/// The script before gamescope. libdecor finds no plugin in an empty
/// folder and leaves gamescope's window undecorated: with a plugin its
/// frame subsurfaces take pointer focus over dead content. The ferriscope
/// WSI layer the streamer exports to every app would take over each
/// Vulkan client, games included: a game that presents to gamescope's
/// Xwayland then shows black or fails without a log line.
const OUTER: &str = "d=\"${XDG_RUNTIME_DIR:-/tmp}/no-libdecor\"
mkdir -p \"$d\" && export LIBDECOR_PLUGIN_DIR=\"$d\"
export DISABLE_FERRISCOPE_WSI=1
exec \"$@\"";

/// The `-C` of gamescope: the pointer hides after this many ms at rest.
const CURSOR_HIDE_MS: &str = "3000";

/// The app command of `app` at `mode`. `hdr` turns on gamescope's HDR
/// output and DXVK's; `perf` starts the frame time probe; `preview_s` is
/// the preview's interval in seconds, 0 for no preview; `queued` is the
/// Steam app Big Picture launches once its UI is up (another app ignores
/// it: without Steam nothing launches it).
pub fn command(
    app: App,
    mode: &Mode,
    hdr: bool,
    perf: bool,
    preview_s: u32,
    queued: Option<u64>,
) -> AppCommand {
    let (w, h, r) = (
        mode.width.to_string(),
        mode.height.to_string(),
        mode.fps.to_string(),
    );
    let mut c: Vec<String> = ["/bin/sh", "-c", OUTER, NAME]
        .into_iter()
        .map(str::to_owned)
        .collect();
    if hdr {
        c.extend(["env", "DXVK_HDR=1"].map(str::to_owned));
    }
    let size = [
        "gamescope",
        "--backend",
        "wayland",
        "-W",
        &w,
        "-H",
        &h,
        "-w",
        &w,
        "-h",
        &h,
        "-r",
        &r,
        "-f",
        "-b",
    ];
    c.extend(size.map(str::to_owned));
    if app.steam() {
        c.push("-e".to_owned());
    }
    if hdr {
        c.push("--hdr-enabled".to_owned());
    }
    let rest = [
        "-C",
        CURSOR_HIDE_MS,
        "--expose-wayland",
        "--force-windows-fullscreen",
        "--force-composition",
        "--",
        "/bin/sh",
        "-c",
    ];
    c.extend(rest.map(str::to_owned));
    c.push(helpers(
        perf.then_some(if app.steam() { "" } else { " --focused" }),
        preview_s,
        queued.filter(|_| app == App::BigPicture),
    ));
    c.push(NAME.to_owned());
    c.extend(app.target().iter().map(|s| (*s).to_owned()));
    AppCommand {
        title: app.title().to_owned(),
        command: c,
    }
}

/// gamescope's child: the helpers in the background, then the target in
/// its place, so gamescope watches the target's pid. The queued app goes
/// into the script as digits only (a `u64`): no text of a caller reaches
/// the shell.
fn helpers(probe: Option<&str>, preview_s: u32, queued: Option<u64>) -> String {
    let bin = format!("{SANDBOX_HOME}/{STAGED}");
    let mut s = String::new();
    if let Some(flags) = probe {
        s.push_str(&format!("\"{bin}\" perf-probe{flags} &\n"));
    }
    s.push_str(&format!("\"{bin}\" touch-pin &\n"));
    if let Some(id) = queued {
        s.push_str(&format!("\"{SESSION_BIN}\" launch-when-ready {id} &\n"));
    }
    s.push_str("(while :; do gamescopectl composite_force 1 >/dev/null 2>&1; sleep 10; done) &\n");
    if preview_s > 0 {
        s.push_str(&PREVIEW.replace("{interval}", &preview_s.to_string()));
    }
    s.push_str("exec \"$@\"");
    s
}

/// The preview loop of gamescope's child, `{interval}` its pause in
/// seconds: one frame of gamescope (`gamescopectl screenshot`, the
/// composited output the streamer encodes), scaled to 640 px wide into
/// `$HOME/.cache/podstage/thumb.png` through `.thumb-tmp.png` and a rename.
/// That file is the monitor's preview and its first frame; without the
/// loop both stay `waiting` and `false` for the whole session, silently.
/// gamescope writes the PNG a frame after `gamescopectl` returns, so the
/// loop waits until its size holds. One frame at a time, each step bounded
/// by `timeout`, ffmpeg at the lowest priority, all in the background: a
/// stuck screenshot skips frames and never holds the stream. The temp file
/// is removed first: a link a game left there is not written through.
const PREVIEW: &str = r#"(d="$HOME/.cache/podstage"; r="${XDG_RUNTIME_DIR:-/tmp}/podstage-thumb.png"
mkdir -p "$d" || exit 0
while :; do
rm -f "$r"
timeout 5 gamescopectl screenshot "$r" >/dev/null 2>&1
p=-1; i=0
while [ "$i" -lt 60 ]; do
sleep 0.05
c=$(stat -c %s "$r" 2>/dev/null || echo 0)
[ "$c" -gt 0 ] && [ "$c" -eq "$p" ] && break
p=$c; i=$((i + 1))
done
if [ -s "$r" ]; then
rm -f "$d/.thumb-tmp.png"
timeout 10 nice -n 19 ffmpeg -nostdin -y -loglevel error -i "$r" -frames:v 1 -vf scale=640:-2 "$d/.thumb-tmp.png" && mv -f "$d/.thumb-tmp.png" "$d/thumb.png"
fi
rm -f "$r"
sleep {interval}
done) >/dev/null 2>&1 &
"#;

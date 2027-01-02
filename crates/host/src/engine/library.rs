//! What the engine hands the stream library from the session: its
//! configuration from `session.json` and the app's config.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use moonshine::clients::Permissions;
use moonshine::config::{ApplicationConfig, Config};
use moonshine::session::manager::SessionSettings;
use podstage_core::steam::shm;
use podstage_core::sys::{Procs, SystemProcs};
use podstage_proto::api::Surface;
use podstage_proto::host::AppCommand;
use podstage_proto::session_files::SessionFile;
use podstage_proto::session_files::paths::APP_SHARE;

use crate::session::config;

/// The variable naming the session D-Bus the entrypoint starts; `main`
/// reads it once.
pub const SESSION_BUS: &str = "DBUS_SESSION_BUS_ADDRESS";

/// The variable naming the sandbox HOME, which the entrypoint hands the
/// streamer in place of its HOME; `main` reads it once.
pub const APP_HOME: &str = "PS_APP_HOME";

/// The variable carrying podstage's `host.mouse_keyboard` (`enabled` or
/// `disabled`); `main` reads it once.
pub const MOUSE_KEYBOARD: &str = "PS_MOUSE_KEYBOARD";

/// The most any client of the session may send
/// (`SessionSettings::input_limit`), from [`MOUSE_KEYBOARD`]: input alone,
/// so no client gets the clipboard, a server command or a file, and no
/// mouse or keyboard for `disabled`. Any other value, or none, passes
/// them.
pub fn input_limit(mouse_keyboard: Option<&str>) -> u32 {
    if mouse_keyboard == Some("disabled") {
        Permissions::INPUT & !(Permissions::MOUSE | Permissions::KEYBOARD)
    } else {
        Permissions::INPUT
    }
}

/// The manifest of ferriscope's Vulkan layer, which the image installs: a
/// 64-bit game presents through it to the streamer's compositor.
pub(super) const WSI_LAYER: &str =
    "/usr/share/vulkan/implicit_layer.d/VkLayer_FERRISCOPE_wsi.x86_64.json";

/// The pointer hides after this many ms at rest.
const CURSOR_HIDE_MS: u64 = 3000;

/// How the session's `app` runs, for the log; `layer`: [`WSI_LAYER`] is
/// there. Without the layer every game presents through Xwayland, without
/// HDR and pacing feedback, and nothing else says so.
pub(super) fn start_line(app: &AppCommand, layer: bool) -> String {
    format!(
        "the app: {}, Steam integration {}, ferriscope's Vulkan layer {}",
        app.title,
        if app.steam_integration { "on" } else { "off" },
        if layer { "found" } else { "missing" }
    )
}

/// The library's config of `app` for its start now ([`application`]), with
/// room in `/dev/shm` for a Steam ([`free_shm`]).
pub(super) async fn starting(app: AppCommand, env: &AppEnv) -> ApplicationConfig {
    let config = application(app.clone(), env);
    let said = tokio::task::spawn_blocking(move || {
        free_shm(&app, &SystemProcs::new(), Path::new(shm::SHM))
    });
    if let Ok(Some(said)) = said.await {
        tracing::info!("{said}");
    }
    config
}

/// Makes room in `dir` (`/dev/shm`) before `app` starts, when that is a
/// Steam: removes what an ended one left there ([`shm::clear`]), and says
/// what became of it, for the log. Every Steam of a session starts as its
/// app and ends with it, so this one place meets them all but a Steam that
/// restarts itself, which leaves one more set until the next start.
fn free_shm(app: &AppCommand, procs: &dyn Procs, dir: &Path) -> Option<String> {
    if !app.steam_integration {
        return None;
    }
    match shm::clear(procs, dir) {
        Ok(Some(0)) => None,
        Ok(Some(n)) => Some(format!("removed {n} memory segments of an ended Steam")),
        Ok(None) => Some("a Steam may still run: its memory segments stay".to_owned()),
        Err(e) => Some(format!("the memory segments of an ended Steam stay: {e}")),
    }
}

/// What the app gets from the streamer's environment beyond the library's
/// own variables, read once by `main`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppEnv {
    /// The session D-Bus address ([`SESSION_BUS`]).
    pub bus: Option<String>,
    /// The sandbox HOME ([`APP_HOME`]).
    pub home: Option<String>,
}

impl AppEnv {
    /// Refuses a sandbox HOME that is missing or not absolute. The
    /// streamer's own HOME is a folder of the image no session writes
    /// (`entrypoint.sh`), and an app started with it fails to write its
    /// data: Steam fails, silently but for its own log.
    pub fn check(&self) -> Result<(), String> {
        match self.home.as_deref() {
            Some(home) if home.starts_with('/') => Ok(()),
            Some(home) => Err(format!("{APP_HOME}={home} is no absolute path")),
            None => Err(format!(
                "{APP_HOME} is not set: the image's entrypoint names the sandbox HOME there"
            )),
        }
    }
}

/// The library's config of `app`. The library hands the app the
/// streamer's own environment, and the app's variables come after it and
/// win: the app gets the session D-Bus address of `env` (without a session
/// bus Steam crash-loops, silently but for its own log; the library's
/// sandbox user manager, the one other source of the variable, does not
/// start in the container, its cgroup is read-only) and the sandbox HOME
/// as `HOME` and working directory, in place of the streamer's. Steam
/// controls the compositor only where the app says so.
fn application(app: AppCommand, env: &AppEnv) -> ApplicationConfig {
    let mut vars = std::collections::BTreeMap::new();
    if let Some(bus) = &env.bus {
        vars.insert(SESSION_BUS.to_owned(), bus.clone());
    }
    if let Some(home) = &env.home {
        vars.insert("HOME".to_owned(), home.clone());
    }
    ApplicationConfig {
        title: app.title,
        command: app.command,
        // The container's output: the share dir is readable by the host
        // and holds nothing a game wrote.
        stdout: Some("inherit".to_owned()),
        stderr: Some("inherit".to_owned()),
        launch_timeout_secs: 5,
        env: vars,
        working_directory: env.home.as_ref().map(std::path::PathBuf::from),
        steam_integration: app.steam_integration,
        ..Default::default()
    }
}

/// The session manager's settings: `config`'s, and no client past `input`
/// ([`input_limit`]). Left out, every client has its mouse and keyboard,
/// silently.
pub(super) fn manager_settings(config: &Config, input: u32) -> SessionSettings {
    SessionSettings {
        input_limit: input,
        ..SessionSettings::from(config)
    }
}

/// The switch every pad of a session with `config` reads: true turns the
/// Select rule (`host.guide_hold_ms`) off.
pub(super) fn own_guide(config: &Config) -> Arc<AtomicBool> {
    config.stream.control.gamepad.home_button.own_home.clone()
}

/// The library's configuration from `session.json`: its own defaults for
/// what the file leaves out, except that every upstream feature beyond
/// GameStream is named off ([`settings`]). The library's disconnect
/// timeout is off; the streamer ends a stream session itself after
/// `stream_timeout_s`. The app sandbox sees the share dir read-only but
/// for its app folder ([`APP_SHARE`]): bwrap binds `/run` writable, and
/// without the read-only bind a game replaces `host.sock` or rewrites
/// `stream.json` and `stats.json`, silently.
pub(super) fn library_config(file: &SessionFile) -> Result<Config, String> {
    serde_json::from_value(settings(file)?).map_err(|e| format!("stream library settings: {e}"))
}

/// [`library_config`] as the library reads it. Each switch of a feature
/// the session must not have is named here, never left to the library's
/// default: a default an upstream version turns on would reach every
/// session without a sign. The tests check that the library reads each
/// key, so a key renamed upstream fails them instead of falling back.
fn settings(file: &SessionFile) -> Result<serde_json::Value, String> {
    let share = std::path::Path::new(&file.share_dir);
    let mut cfg = serde_json::json!({
        "name": file.session.as_str(),
        "address": config::address(file),
        "inhibit_sleep": false,
        // Power actions, file transfer and shared folders are routes of
        // the library's web server, which a session does not run and the
        // head closes (S9).
        "allow_sleep": false,
        "allow_restart_shutdown": false,
        "files": { "transfer": false, "shared_folder": [] },
        // The engine attaches no DVR, USB host or statistics socket to its
        // manager, and only an attached one is offered; named off besides.
        "dvr": { "enabled": false },
        "usb": { "enabled": false },
        "stats": { "socket": null },
        "stream": {
            "port": file.ports.rtsp,
            "timeout": u64::MAX,
            "video": {
                "port": file.ports.video,
                // Offered, not forced: a client that does not ask for the
                // picture's cipher gets it plain.
                "encrypt": true,
                // Steers only a stream whose client reports the arrival of
                // its packets (0x5547), never above the client's bitrate. A
                // Moonlight sends no report: its bitrate holds.
                "adaptive_bitrate": true,
                "dynamic_hdr": false,
            },
            "control": {
                "port": file.ports.control,
                // The head's backend keeps every `/resume` from the join
                // path (S13). Upstream's `off` would let a second device
                // there stream beside the owner; with `ask` it waits for an
                // answer only the native API gives, which the head closes
                // (S9), and is refused.
                "guest_join": "ask",
                "command": [],
                "quick_suspend": false,
                // A pad of unknown kind gets an Xbox pad, also with motion
                // sensors. A Steam pad (kind or Valve's ID) gets the
                // library's Steam Controller where Steam runs, which alone
                // reads it: it has no event node, so on another surface
                // every program would be deaf to the pad, silently. A
                // DualSense is a Bluetooth pad: the library plugs a wired
                // one into the host's `vhci-hcd` where it may, a USB device
                // with a sound card on the host.
                "gamepad": {
                    "motion_profile": "off",
                    "dualsense": "bluetooth",
                    "steam_controller": file.surface.known() == Some(Surface::Bigpicture),
                },
            },
            "audio": {
                "port": file.ports.audio,
                // The apps' microphone source, fed by the browser stream. The
                // library's port for it stays shut: the server is gated
                // (patch 0001).
                "microphone": true,
                "headphone_surround": false,
            },
        },
        "compositor": { "hdr": file.hdr, "cursor_hide_ms": CURSOR_HIDE_MS },
        "sandbox": {
            "read_only": [share],
            "writable": [share.join(APP_SHARE)],
        },
    });
    if let Some(hold_ms) = file.guide_hold_ms {
        cfg["stream"]["control"]["gamepad"]["home_button"] =
            serde_json::json!({ "hold_ms": hold_ms });
    }
    if let Some(fec) = file.fec_percentage {
        cfg["stream"]["video"]["fec_percentage"] = fec.into();
    }
    if let Some(layout) = &file.keyboard_layout {
        cfg["compositor"]["keyboard"] = serde_json::json!({ "layout": layout });
        if let Some(variant) = &file.keyboard_variant {
            cfg["compositor"]["keyboard"]["variant"] = variant.as_str().into();
        }
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests;

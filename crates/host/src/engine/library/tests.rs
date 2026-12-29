//! Tests of the app's environment and of the library's settings, one
//! per switch the session names.

use super::*;
use moonshine::session::stream::control::GuestJoin;
use serde_json::{Value, json};

fn file(extra: serde_json::Value) -> SessionFile {
    let mut text = serde_json::json!({
        "session": "stream-b",
        "started": 1_700_000_000u64,
        "ports": { "rtsp": 48110, "video": 48108, "control": 48109, "audio": 48111 },
        "hdr": true,
        "surface": "bigpicture",
        "app": { "title": "Steam Big Picture", "command": ["/usr/local/bin/podstage-session-app"] },
        "share_dir": "/run/podstage",
    });
    if let (Some(base), Some(more)) = (text.as_object_mut(), extra.as_object()) {
        base.extend(more.clone());
    }
    serde_json::from_value(text).expect("session file")
}

fn steam() -> AppCommand {
    AppCommand {
        title: "Steam Big Picture".into(),
        command: vec!["/usr/local/bin/podstage-session-app".into()],
    }
}

#[test]
fn the_app_gets_the_session_bus_of_the_entrypoint() {
    podstage_testkit::covers!("F-IMG-03");
    let app = steam();
    let bus = "unix:path=/run/user/1000/bus";
    let env = AppEnv {
        bus: Some(bus.to_owned()),
        home: Some("/home/player".to_owned()),
    };
    let config = application(app.clone(), &env);
    assert_eq!(config.title, app.title);
    assert_eq!(config.command, app.command);
    assert_eq!(config.stdout.as_deref(), Some("inherit"));
    assert_eq!(config.env.get(SESSION_BUS).map(String::as_str), Some(bus));
    assert_eq!(config.env.len(), 2);
    // No bus started: none set, the launcher's own choice stands.
    let env = AppEnv { bus: None, ..env };
    assert!(!application(app, &env).env.contains_key(SESSION_BUS));
}

/// The streamer runs with a HOME of the image; the app gets the sandbox
/// HOME as its HOME and its working directory, over the streamer's own
/// environment the library hands it.
#[test]
fn the_app_gets_the_sandbox_home_not_the_streamers() {
    podstage_testkit::covers!("F-IMG-03");
    let env = AppEnv {
        bus: None,
        home: Some("/home/player".to_owned()),
    };
    let config = application(steam(), &env);
    assert_eq!(
        config.env.get("HOME").map(String::as_str),
        Some("/home/player")
    );
    assert_eq!(
        config.working_directory.as_deref(),
        Some(std::path::Path::new("/home/player"))
    );
}

/// Without the sandbox HOME the app would run with the streamer's,
/// which it cannot write: Steam fails, silently but for its own log.
#[test]
fn a_missing_or_relative_app_home_is_refused() {
    podstage_testkit::covers!("F-IMG-03");
    let env = |home: Option<&str>| AppEnv {
        bus: None,
        home: home.map(str::to_owned),
    };
    assert_eq!(env(Some("/home/player")).check(), Ok(()));
    for home in [None, Some(""), Some("home/player")] {
        let err = env(home).check().unwrap_err();
        assert!(err.contains(APP_HOME), "{home:?}: {err}");
    }
}

#[test]
fn the_library_gets_the_session_ports_and_no_timeout_of_its_own() {
    podstage_testkit::covers!("F-IMG-03", "F-HST-11");
    let cfg = library_config(&file(serde_json::json!({}))).expect("config");
    assert_eq!(cfg.address, "0.0.0.0");
    assert_eq!(cfg.stream.port, 48110);
    assert_eq!(cfg.stream.timeout, u64::MAX);
    assert_eq!(cfg.stream.video.port, 48108);
    assert_eq!(cfg.stream.control.port, 48109);
    assert_eq!(cfg.stream.audio.port, 48111);
    assert!(cfg.compositor.hdr);
    assert!(!cfg.inhibit_sleep);
    assert_eq!(cfg.stream.control.gamepad.home_button.hold_ms, 0);
}

/// The app sandbox may write the share dir's app folder alone: no game
/// creates, renames or replaces anything else there (`host.sock`, the
/// streamer's files).
#[test]
fn the_app_sandbox_writes_only_the_app_folder_of_the_share_dir() {
    podstage_testkit::covers!("F-IMG-03");
    let cfg = library_config(&file(serde_json::json!({}))).expect("config");
    let paths = |v: &[std::path::PathBuf]| {
        v.iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(paths(&cfg.sandbox.read_only), ["/run/podstage"]);
    assert_eq!(paths(&cfg.sandbox.writable), ["/run/podstage/app"]);
}

#[test]
fn the_library_gets_the_session_input_and_video_settings() {
    podstage_testkit::covers!("F-IMG-03");
    let extra = serde_json::json!({
        "address": "192.168.1.50",
        "guide_hold_ms": 2000,
        "fec_percentage": 30,
        "keyboard_layout": "de",
        "keyboard_variant": "nodeadkeys",
    });
    let cfg = library_config(&file(extra)).expect("config");
    assert_eq!(cfg.address, "192.168.1.50");
    assert_eq!(cfg.stream.control.gamepad.home_button.hold_ms, 2000);
    assert_eq!(cfg.stream.video.fec_percentage, 30);
    let keyboard = cfg.compositor.keyboard;
    assert_eq!(
        (keyboard.layout.as_str(), keyboard.variant.as_str()),
        ("de", "nodeadkeys")
    );
}

/// `host.mouse_keyboard` off (`disabled`) takes the keys, text,
/// pointer, buttons and scroll of every client; pads, touch and pen
/// pass. Any other value passes them, as no value does: the library
/// drops each event outside the limit by its permission bit.
#[test]
fn mouse_keyboard_off_limits_input() {
    podstage_testkit::covers!("F-SES-09", "R-SES-04");
    let off = input_limit(Some("disabled"));
    assert_eq!(off & (Permissions::MOUSE | Permissions::KEYBOARD), 0);
    assert_eq!(
        off,
        Permissions::CONTROLLER | Permissions::TOUCH | Permissions::PEN
    );
    for on in [None, Some("enabled"), Some("")] {
        assert_eq!(input_limit(on), Permissions::INPUT, "{on:?}");
    }
}

/// The session's input limit holds input bits only, for every value:
/// none outside upstream's `INPUT`, and none of the bits beyond input,
/// named one by one, so a bit upstream adds to `INPUT` fails here.
/// That the library caps every client's grant by the limit is patch
/// 0007's test; the launch's own grant, input only, is 0009's.
#[test]
fn the_session_s_clients_get_input_only() {
    podstage_testkit::covers!("F-SES-09", "F-HST-09");
    let beyond = Permissions::CLIPBOARD_SET
        | Permissions::CLIPBOARD_READ
        | Permissions::FILE_UPLOAD
        | Permissions::FILE_DOWNLOAD
        | Permissions::SERVER_COMMAND
        | Permissions::LIST
        | Permissions::VIEW
        | Permissions::LAUNCH
        | Permissions::HOST_CONTROL
        | Permissions::APPROVE_PAIRING;
    for value in [None, Some("enabled"), Some("disabled")] {
        let limit = input_limit(value);
        assert_eq!(limit & !Permissions::INPUT, 0, "{value:?}");
        assert_eq!(limit & beyond, 0, "{value:?}");
    }
}

/// What [`settings`] names at `path`; None where it leaves the
/// library's default.
fn named(path: &[&str]) -> Option<Value> {
    let all = settings(&file(json!({}))).expect("settings");
    path.iter().try_fold(&all, |at, key| at.get(*key)).cloned()
}

/// The library's config with `value` at `path` in place of what
/// [`settings`] names: a key the library does not read (renamed
/// upstream) leaves the setting at the library's default, whatever
/// podstage names.
fn with(path: &[&str], value: Value) -> Config {
    let mut all = settings(&file(json!({}))).expect("settings");
    let (last, parents) = path.split_last().expect("a path");
    let parent = parents.iter().fold(&mut all, |at, key| &mut at[*key]);
    parent[*last] = value;
    serde_json::from_value(all).expect("config")
}

fn built() -> Config {
    library_config(&file(json!({}))).expect("config")
}

/// The DVR stays off: no replay buffer of the game, no clip in the
/// sandbox HOME, no DVR message in the DESCRIBE answer.
#[test]
fn the_dvr_is_off() {
    podstage_testkit::covers!("F-IMG-03");
    assert_eq!(named(&["dvr", "enabled"]), Some(json!(false)));
    assert!(!built().dvr.enabled);
    assert!(with(&["dvr", "enabled"], json!(true)).dvr.enabled);
}

/// The app gets the session's pads and none of the host's controllers:
/// `host_gamepads` would hand it their event and hidraw nodes.
#[test]
fn the_app_gets_no_host_controllers() {
    podstage_testkit::covers!("F-IMG-03");
    let env = AppEnv {
        bus: None,
        home: Some("/home/player".to_owned()),
    };
    assert!(!application(steam(), &env).host_gamepads);
}

/// No USB device of a client reaches the session.
#[test]
fn usb_forwarding_is_off() {
    podstage_testkit::covers!("F-IMG-03");
    assert_eq!(named(&["usb", "enabled"]), Some(json!(false)));
    assert!(!built().usb.enabled);
    assert!(with(&["usb", "enabled"], json!(true)).usb.enabled);
}

/// No client pauses the app's processes.
#[test]
fn quick_suspend_is_off() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "control", "quick_suspend"];
    assert_eq!(named(&path), Some(json!(false)));
    assert!(!built().stream.control.quick_suspend);
    assert!(with(&path, json!(true)).stream.control.quick_suspend);
}

/// No statistics socket beside the streamer's own `stats.json`.
#[test]
fn the_stats_socket_is_off() {
    podstage_testkit::covers!("F-IMG-03");
    assert_eq!(named(&["stats", "socket"]), Some(Value::Null));
    assert_eq!(built().stats.socket, None);
    let socket = with(&["stats", "socket"], json!("/run/podstage/app/stats.sock"));
    assert!(socket.stats.socket.is_some());
}

/// No paired device puts the machine to sleep.
#[test]
fn sleep_is_off() {
    podstage_testkit::covers!("F-IMG-03");
    assert_eq!(named(&["allow_sleep"]), Some(json!(false)));
    assert!(!built().allow_sleep);
    assert!(with(&["allow_sleep"], json!(true)).allow_sleep);
}

/// No paired device restarts or shuts down the machine.
#[test]
fn restart_and_shutdown_are_off() {
    podstage_testkit::covers!("F-IMG-03");
    assert_eq!(named(&["allow_restart_shutdown"]), Some(json!(false)));
    assert!(!built().allow_restart_shutdown);
    assert!(with(&["allow_restart_shutdown"], json!(true)).allow_restart_shutdown);
}

/// A second device on the library's join path waits for the owner's
/// answer and is refused after `ASK_FOR`: only the native API answers,
/// and the head closes it (S9). Upstream's `off` lets that device
/// stream beside the owner, `allow` as a guest. The head's backend
/// keeps every `/resume` from the join path (S13); this is the second
/// guard.
#[test]
fn a_joining_device_waits_for_an_answer_nobody_gives() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "control", "guest_join"];
    assert_eq!(named(&path), Some(json!("ask")));
    assert_eq!(built().stream.control.guest_join, GuestJoin::Ask);
    assert_eq!(
        with(&path, json!("off")).stream.control.guest_join,
        GuestJoin::Off
    );
}

/// A client pad of unknown kind with motion sensors gets an Xbox pad,
/// as every unknown pad did in 0.11, not upstream's DualSense. The
/// guide hold leaves the setting as it is.
#[test]
fn an_unknown_pad_with_motion_gets_an_xbox_pad() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "control", "gamepad", "motion_profile"];
    let profile = |cfg: &Config| {
        serde_json::to_value(cfg.stream.control.gamepad.motion_profile).expect("profile")
    };
    assert_eq!(named(&path), Some(json!("off")));
    assert_eq!(profile(&built()), json!("off"));
    let upstream = with(&path, json!("dualsense"));
    assert_eq!(profile(&upstream), json!("dualsense"));
    let held = library_config(&file(json!({ "guide_hold_ms": 2000 }))).expect("config");
    assert_eq!(profile(&held), json!("off"));
    assert_eq!(held.stream.control.gamepad.home_button.hold_ms, 2000);
}

/// A client's run message finds no server command.
#[test]
fn there_is_no_server_command() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "control", "command"];
    assert_eq!(named(&path), Some(json!([])));
    assert!(built().stream.control.commands.is_empty());
    let one = json!([{ "name": "shell", "command": ["/bin/sh"] }]);
    assert_eq!(with(&path, one).stream.control.commands.len(), 1);
}

/// No file transfer and no shared folder.
#[test]
fn files_are_off() {
    podstage_testkit::covers!("F-IMG-03");
    assert_eq!(named(&["files", "transfer"]), Some(json!(false)));
    assert_eq!(named(&["files", "shared_folder"]), Some(json!([])));
    let cfg = built();
    assert!(!cfg.files.transfer && cfg.files.shared_folders.is_empty());
    assert!(with(&["files", "transfer"], json!(true)).files.transfer);
    let folder = json!([{ "name": "home", "path": "/home/player" }]);
    let shared = with(&["files", "shared_folder"], folder);
    assert_eq!(shared.files.shared_folders.len(), 1);
}

/// The stream keeps the bitrate the client asked for, as Moonlight
/// expects; the DESCRIBE answer offers no link notices.
#[test]
fn adaptive_bitrate_is_off() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "video", "adaptive_bitrate"];
    assert_eq!(named(&path), Some(json!(false)));
    assert!(!built().stream.video.adaptive_bitrate);
    assert!(with(&path, json!(true)).stream.video.adaptive_bitrate);
}

/// No HDR10+ or Dolby Vision metadata: HDR is plain HDR10.
#[test]
fn dynamic_hdr_is_off() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "video", "dynamic_hdr"];
    assert_eq!(named(&path), Some(json!(false)));
    assert!(!built().stream.video.dynamic_hdr);
    assert!(with(&path, json!(true)).stream.video.dynamic_hdr);
}

/// A stereo session captures stereo; a launch asks for nothing more.
#[test]
fn headphone_surround_is_off() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "audio", "headphone_surround"];
    assert_eq!(named(&path), Some(json!(false)));
    assert!(!built().stream.audio.headphone_surround);
    assert!(with(&path, json!(true)).stream.audio.headphone_surround);
}

/// The apps get a microphone source: the browser stream feeds it.
#[test]
fn the_apps_get_a_microphone() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "audio", "microphone"];
    assert_eq!(named(&path), Some(json!(true)));
    assert!(built().stream.audio.microphone);
    assert!(!with(&path, json!(false)).stream.audio.microphone);
}

/// The library's Moonlight microphone port is none of the session's
/// ports and is not published: no client reaches it (S6). The library
/// binds it before the video and control ports, so upstream's fixed
/// 48001 would take the control port of a sandbox at base 47991, and
/// that session would not start.
#[test]
fn the_microphone_port_is_no_session_port_and_not_published() {
    podstage_testkit::covers!("F-IMG-03", "F-HST-25");
    let sid = podstage_proto::Sid::parse("stream-b").expect("sid");
    let sandbox = podstage_core::config::SandboxConfig::new(sid, 47991);
    let ports = podstage_core::session::files::stream_ports(&sandbox).expect("ports");
    assert_eq!(ports.control, 48001, "the base that clashes upstream");
    let ours = file(json!({ "ports": ports }));
    let port = library_config(&ours)
        .expect("config")
        .stream
        .audio
        .microphone_port;
    let session = [ports.rtsp, ports.video, ports.control, ports.audio];
    assert!(!session.contains(&port), "{port}");
    assert_ne!(Some(port), ports.browser);
    let published = podstage_core::session::files::ports(&sandbox).expect("published");
    assert!(published.iter().all(|p| p.port != port), "{published:?}");
    let path = ["stream", "audio", "microphone_port"];
    assert_eq!(
        with(&path, json!(48001)).stream.audio.microphone_port,
        48001
    );
    // No port above the audio port: refused, not wrapped onto another.
    let top = json!({ "ports": { "rtsp": 1, "video": 2, "control": 3, "audio": 65535 } });
    assert!(library_config(&file(top)).is_err());
}

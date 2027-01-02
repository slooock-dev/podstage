//! Tests of the app's environment and of the library's settings, one
//! per switch the session names.

use super::*;
use moonshine::session::stream::control::GuestJoin;
use podstage_testkit::FakeProcs;
use serde_json::{Value, json};

fn file(extra: serde_json::Value) -> SessionFile {
    let mut text = serde_json::json!({
        "session": "stream-b",
        "started": 1_700_000_000u64,
        "ports": { "rtsp": 48110, "video": 48108, "control": 48109, "audio": 48111 },
        "hdr": true,
        "surface": "bigpicture",
        "app": { "title": "Steam Big Picture", "command": ["/usr/local/bin/podstage-session-app"], "steam_integration": true },
        "share_dir": "/run/podstage",
    });
    if let (Some(base), Some(more)) = (text.as_object_mut(), extra.as_object()) {
        base.extend(more.clone());
    }
    serde_json::from_value(text).expect("session file")
}

fn steam_app() -> AppCommand {
    AppCommand {
        title: "Steam Big Picture".into(),
        command: vec!["/usr/local/bin/podstage-session-app".into()],
        steam_integration: true,
    }
}

#[test]
fn the_app_gets_the_session_bus_of_the_entrypoint() {
    podstage_testkit::covers!("F-IMG-03");
    let app = steam_app();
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

/// Steam controls the compositor only for the app that asks for it, and the
/// pointer hides after 3 s for either.
#[test]
fn the_app_gets_the_steam_integration_it_asks_for() {
    podstage_testkit::covers!("F-IMG-03");
    let env = AppEnv {
        bus: None,
        home: Some("/home/player".to_owned()),
    };
    for steam in [false, true] {
        let app = AppCommand {
            steam_integration: steam,
            ..steam_app()
        };
        assert_eq!(application(app.clone(), &env).steam_integration, steam);
        let mut file = file(json!({}));
        file.app = app;
        let built = library_config(&file).expect("config");
        assert_eq!(built.compositor.cursor_hide_ms, Some(3000));
    }
}

#[test]
fn the_log_says_how_the_app_starts() {
    podstage_testkit::covers!("F-IMG-03");
    let line = |steam_integration, layer| {
        let app = AppCommand {
            steam_integration,
            ..steam_app()
        };
        start_line(&app, layer)
    };
    assert_eq!(
        line(true, true),
        "the app: Steam Big Picture, Steam integration on, ferriscope's Vulkan layer found"
    );
    assert_eq!(
        line(false, false),
        "the app: Steam Big Picture, Steam integration off, ferriscope's Vulkan layer missing"
    );
}

/// Each Steam start leaves about 50 MB in `/dev/shm`; full, the next Steam
/// dies silently. Only the start of a Steam removes them.
#[test]
fn a_steam_start_removes_the_memory_of_the_steam_before() {
    podstage_testkit::covers!("F-IMG-03");
    let dir = tempfile::tempdir().expect("tempdir");
    let procs = FakeProcs::of(|t| {
        t.add_complete(1, "podstage-host");
    });
    let segment = dir
        .path()
        .join(format!("u{}-Shm_8e7d7b40", procs.own_uid()));
    std::fs::write(&segment, b"x").expect("segment");

    let launcher = AppCommand {
        steam_integration: false,
        ..steam_app()
    };
    assert_eq!(free_shm(&launcher, &procs, dir.path()), None);
    assert!(segment.exists());

    procs.add_complete(50, "steam");
    let said = free_shm(&steam_app(), &procs, dir.path()).expect("a line");
    assert!(said.contains("may still run"), "{said}");
    assert!(segment.exists());

    procs.remove(50);
    let said = free_shm(&steam_app(), &procs, dir.path()).expect("a line");
    assert!(said.contains("removed 1 "), "{said}");
    assert!(!segment.exists());
    assert_eq!(free_shm(&steam_app(), &procs, dir.path()), None);

    // A start goes on without the folder.
    let gone = dir.path().join("none");
    assert!(free_shm(&steam_app(), &procs, &gone).is_some());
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
    let config = application(steam_app(), &env);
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
    assert!(cfg.stream.video.encrypt, "the picture's cipher is offered");
    assert!(
        cfg.stream.video.adaptive_bitrate,
        "a client that reports its packets is steered"
    );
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

/// The session manager starts with the limit, for `host.mouse_keyboard`
/// off and on.
#[test]
fn the_session_manager_gets_the_input_limit() {
    podstage_testkit::covers!("F-SES-09", "R-SES-04");
    for value in [None, Some("enabled"), Some("disabled")] {
        let limit = input_limit(value);
        let settings = manager_settings(&built(), limit);
        assert_eq!(settings.input_limit, limit, "{value:?}");
    }
}

/// The session's input limit holds input bits only, for every value:
/// none outside upstream's `INPUT`, and none of the bits beyond input,
/// named one by one, so a bit upstream adds to `INPUT` fails here.
/// That the library caps every client's grant by the limit is the test
/// of its input-limit patch; the launch's own grant, input only, is the
/// session-backend patch's.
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

/// The switches podstage keeps off, each with its reason: [`settings`]
/// names false, the built config has it off, and true at the same path
/// turns it on (the path reaches the library's field).
#[test]
fn the_switches_podstage_keeps_off_are_off() {
    podstage_testkit::covers!("F-IMG-03");
    type Switch = (&'static [&'static str], fn(&Config) -> bool);
    let switches: [Switch; 7] = [
        // The DVR: no replay buffer of the game, no clip in the sandbox
        // HOME, no DVR message in the DESCRIBE answer.
        (&["dvr", "enabled"], |c| c.dvr.enabled),
        // No USB device of a client reaches the session.
        (&["usb", "enabled"], |c| c.usb.enabled),
        // No client pauses the app's processes.
        (&["stream", "control", "quick_suspend"], |c| {
            c.stream.control.quick_suspend
        }),
        // No paired device puts the machine to sleep.
        (&["allow_sleep"], |c| c.allow_sleep),
        // No paired device restarts or shuts down the machine.
        (&["allow_restart_shutdown"], |c| c.allow_restart_shutdown),
        // No HDR10+ or Dolby Vision metadata: HDR is plain HDR10.
        (&["stream", "video", "dynamic_hdr"], |c| {
            c.stream.video.dynamic_hdr
        }),
        // A stereo session captures stereo; a launch asks for nothing more.
        (&["stream", "audio", "headphone_surround"], |c| {
            c.stream.audio.headphone_surround
        }),
    ];
    let built = built();
    for (path, field) in switches {
        assert_eq!(named(path), Some(json!(false)), "{path:?}");
        assert!(!field(&built), "{path:?}");
        assert!(field(&with(path, json!(true))), "{path:?}");
    }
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
    assert!(!application(steam_app(), &env).host_gamepads);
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

/// The pad an announced one becomes, per surface. Without Steam in the
/// session nothing reads a Steam Controller, which has no event node: the
/// launcher and its games would be deaf to it, silently.
#[test]
fn a_steam_pad_is_a_steam_controller_only_where_steam_runs() {
    podstage_testkit::covers!("F-IMG-03", "F-LCH-01");
    const XBOX: (&str, bool) = ("Moonshine XOne controller", true);
    const STEAM: (&str, bool) = ("Moonshine Steam controller", false);
    let of = |surface: &str| {
        let cfg = library_config(&file(json!({ "surface": surface }))).expect("config");
        move |kind, caps| cfg.stream.control.gamepad.pad_for(kind, caps)
    };
    let (steam, launcher, newer) = (of("bigpicture"), of("podstage"), of("a-later-one"));
    // A Deck's own controller: two trackpads, accelerometer, gyroscope.
    let deck = (4, 0x013b);
    assert_eq!(steam(deck.0, deck.1), Some(STEAM));
    assert_eq!(launcher(deck.0, deck.1), Some(XBOX));
    assert_eq!(
        newer(deck.0, deck.1),
        Some(XBOX),
        "one Steam may not run on"
    );
    // Unknown, Xbox, PlayStation and Nintendo: the same on both.
    for (kind, caps, name) in [
        (0, 0x0003, XBOX.0),
        (0, 0x0033, XBOX.0),
        (1, 0x0007, XBOX.0),
        (2, 0x003b, "Moonshine PS5 controller"),
        (3, 0x0033, "Moonshine Switch controller"),
    ] {
        assert_eq!(steam(kind, caps), Some((name, true)), "kind {kind}");
        assert_eq!(launcher(kind, caps), Some((name, true)), "kind {kind}");
    }
}

/// A DualSense is a Bluetooth pad for every client. Upstream's default
/// plugs a wired one into the host's `vhci-hcd` for a client that plays
/// its haptics, wherever the driver's files are writable: a USB device
/// with a sound card that the desktop sees too. The guide hold leaves the
/// setting as it is.
#[test]
fn a_dualsense_is_a_bluetooth_pad() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "control", "gamepad", "dualsense"];
    let connection =
        |cfg: &Config| serde_json::to_value(cfg.stream.control.gamepad.dualsense).expect("value");
    assert_eq!(connection(&built()), json!("bluetooth"));
    assert_eq!(named(&path), Some(json!("bluetooth")));
    assert_eq!(connection(&with(&path, json!("usb"))), json!("usb"));
    let held = library_config(&file(json!({ "guide_hold_ms": 2000 }))).expect("config");
    assert_eq!(connection(&held), json!("bluetooth"));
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

/// The apps get a microphone source: the browser stream feeds it.
#[test]
fn the_apps_get_a_microphone() {
    podstage_testkit::covers!("F-IMG-03");
    let path = ["stream", "audio", "microphone"];
    assert_eq!(named(&path), Some(json!(true)));
    assert!(built().stream.audio.microphone);
    assert!(!with(&path, json!(false)).stream.audio.microphone);
}

/// The library reads the arrival reports podstage-play writes: the file is
/// what `podstage-play`'s own test expects of its client, byte for byte.
#[test]
fn the_library_reads_the_client_s_arrival_reports() {
    podstage_testkit::covers!("F-PLY-17");
    use moonshine::session::stream::video::congestion::ArrivalReport;
    let bytes = |line: &str| -> Vec<u8> {
        let hex = |at| u8::from_str_radix(&line[at..at + 2], 16).expect("hex");
        (0..line.len()).step_by(2).map(hex).collect()
    };
    // Read at run time: the session image builds this crate without the client.
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../play/tests/fixtures/arrivals.txt"
    );
    let text = std::fs::read_to_string(file).expect("the client's reports");
    let read: Vec<_> = text
        .lines()
        .map(|line| ArrivalReport::parse(&bytes(line)).expect("a report"))
        .collect();
    let report = |base, sequence, base_arrival, late, offsets: &[u16]| ArrivalReport {
        flags: 0,
        base,
        stride: 1,
        sequence,
        base_arrival,
        late,
        offsets: offsets.to_vec(),
    };
    // The third packet is lost, the ids wrap, one came after its report.
    let want = [
        report(0xFFFE, 0, 1_000_000, 0, &[0, 200, 0xFFFF, 100, 12_500]),
        report(3, 1, 1_060_000, 1, &[0, 10_250]),
    ];
    assert_eq!(read, want);
}

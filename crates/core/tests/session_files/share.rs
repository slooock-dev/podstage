//! `session.json` in the share dir, and both written objects against the
//! session-files contract.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use podstage_core::config::Surface;
use podstage_core::session::files::{self, App};
use podstage_proto::host::Mode;
use podstage_proto::session_files::{GamesFile, SessionFile, limits};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::fix::{STARTED, exists, fix, json as read_json, mode, names};
use crate::scene::put;

fn contract() -> Value {
    read_json(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/session-files-v1.json"))
}

/// Every required key of contract object `name` in `value`, and no key
/// the object does not list; null only where it is nullable.
fn check(contract: &Value, name: &str, value: &Value) {
    let object = &contract["objects"][name];
    let list = |key: &str| -> Vec<String> {
        object[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    };
    let (required, optional, nullable) = (list("required"), list("optional"), list("nullable"));
    let map = value.as_object().unwrap();
    for key in &required {
        assert!(map.contains_key(key), "{name}: {key} missing in {value}");
    }
    for (key, v) in map {
        assert!(
            required.contains(key) || optional.contains(key),
            "{name}: {key} not in the contract"
        );
        assert!(
            !v.is_null() || nullable.contains(key),
            "{name}: {key} is null"
        );
    }
}

#[test]
fn test_objects_match_the_contract() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(f.three(), |_| {});
    f.write(&f.games(&[]));
    let contract = contract();

    let bytes = fs::read(f.own().join("games.json")).unwrap();
    assert!(bytes.len() as u64 <= limits::GAMES_FILE_BYTES);
    let games: GamesFile = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(games.started, STARTED);
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    check(&contract, "GamesFile", &value);
    for g in value["games"].as_array().unwrap() {
        check(&contract, "ManifestGame", g);
        if !g["build_record"].is_null() {
            check(&contract, "BuildRecordRef", &g["build_record"]);
        }
    }

    let path = f.share().join("session.json");
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.len() as u64 <= limits::SESSION_FILE_BYTES);
    let session: SessionFile = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(session.started, STARTED, "the start's one stamp");
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    check(&contract, "SessionFile", &value);
    check(&contract, "StreamPorts", &value["ports"]);
    check(&contract, "AppCommand", &value["app"]);
}

#[test]
fn test_session_file_of_a_default_sandbox() {
    covers!("F-GAM-09", "R-SES-04");
    let f = fix();
    f.set(Vec::new(), |_| {});
    f.write(&f.games(&[]));
    let session = read_json(&f.share().join("session.json"));
    assert_eq!(
        session,
        json!({
            "session": "stream-a",
            "started": STARTED,
            "ports": {
                "rtsp": 52021, "video": 52009, "control": 52010, "audio": 52011, "browser": 52111,
            },
            "stream_timeout_s": 600,
            "guide_hold_ms": f.cfg().host.guide_hold_ms,
            "hdr": false,
            "surface": "bigpicture",
            "app": serde_json::to_value(files::app_command(
                App::BigPicture,
                &Mode { width: 1280, height: 800, fps: 60 },
                false,
                true,
                10,
                None,
            ))
            .unwrap(),
            "share_dir": "/run/podstage",
            // The address `podman run` pins pasta's map-guest address to:
            // the streamer admits a host-local client's RTSP from it.
            "map_guest_addr": podstage_core::podman::argv::MAP_GUEST_ADDR.to_string(),
            // The Android app's asset origin: the one page the browser
            // stream admits.
            "browser_origins": ["https://appassets.androidplatform.net"],
        })
    );
}

#[test]
fn test_settings_map_to_the_session_file() {
    covers!("R-SES-04", "T-SES-05");
    let f = fix();
    // Edge values: guide hold 0 is written (off), FEC 0 is a real value,
    // a grace of 0 minutes is one minute, a variant without a layout is
    // left out.
    f.set(Vec::new(), |cfg| {
        cfg.host.guide_hold_ms = 0;
        let s = &mut cfg.sandboxes[0];
        s.fec_percent = 0;
        s.disconnect_grace_min = 0;
        s.keyboard_variant = "nodeadkeys".to_owned();
        s.surface = Surface::Podstage;
        cfg.experimental.insert("hdr".to_owned());
    });
    f.write(&f.games(&[]));
    let session = read_json(&f.share().join("session.json"));
    assert_eq!(session["guide_hold_ms"], 0);
    assert_eq!(session["fec_percentage"], 0);
    assert_eq!(session["stream_timeout_s"], 60);
    assert!(session.get("keyboard_layout").is_none());
    assert!(session.get("keyboard_variant").is_none());
    assert_eq!(session["hdr"], true);
    assert_eq!(session["surface"], "podstage");
    assert_eq!(session["app"]["title"], "podstage");

    // FEC -1 leaves the streamer's default; a layout takes its variant.
    f.set(Vec::new(), |cfg| {
        let s = &mut cfg.sandboxes[0];
        s.fec_percent = -1;
        s.disconnect_grace_min = 15;
        s.keyboard_layout = "de".to_owned();
        s.keyboard_variant = "nodeadkeys".to_owned();
    });
    f.write(&f.games(&[]));
    let session = read_json(&f.share().join("session.json"));
    assert!(session.get("fec_percentage").is_none(), "{session}");
    assert_eq!(session["stream_timeout_s"], 900);
    assert_eq!(session["keyboard_layout"], "de");
    assert_eq!(session["keyboard_variant"], "nodeadkeys");
}

#[test]
fn test_share_dir_is_private_and_emptied() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(Vec::new(), |_| {});
    let share = f.share();
    fs::set_permissions(&share, fs::Permissions::from_mode(0o755)).unwrap();
    put(&share.join("stream.json"), b"{}");
    put(&share.join("app/locks/0123456789abcdef.json"), b"{}");
    let target = f.root().join("kept.txt");
    put(&target, b"kept");
    symlink(&target, share.join("planted")).unwrap();

    f.write(&f.games(&[]));

    // Emptied, the app folder made anew: the one the app sandbox writes.
    assert_eq!(mode(&share), 0o700);
    assert_eq!(names(&share), ["app", "session.json"]);
    assert!(names(&share.join("app")).is_empty());
    assert_eq!(mode(&share.join("app")), 0o700);
    assert_eq!(fs::read(&target).unwrap(), b"kept", "a link goes as a link");

    // A start with no share dir yet makes it.
    fs::remove_dir_all(&share).unwrap();
    f.write(&f.games(&[]));
    assert!(exists(&share.join("session.json")));
    assert_eq!(mode(&share), 0o700);
}

/// The app of each surface: gamescope at the sandbox's resolution with
/// the session helpers as its child, then Steam's gamepad UI (Big
/// Picture, sign-in) or the launcher. A launch's `prepare` sends
/// `files::app_command` at the client's mode, the same command.
#[test]
fn test_app_command_per_surface() {
    covers!("F-GAM-09", "F-IMG-07", "F-MON-04");
    let f = fix();
    let staged = "/home/player/.local/share/podstage/bin/podstage";
    let app_of = |f: &crate::fix::Fix, app: Option<App>| -> Vec<String> {
        let mut games = f.games(&[]);
        if let Some(app) = app {
            games.app = app;
        }
        f.write(&games);
        let session: SessionFile =
            serde_json::from_slice(&fs::read(f.share().join("session.json")).unwrap()).unwrap();
        let mode = match f.cfg().sandboxes[0].resolution.as_str() {
            "1080p120" => Mode {
                width: 1920,
                height: 1080,
                fps: 120,
            },
            _ => Mode {
                width: 1280,
                height: 800,
                fps: 60,
            },
        };
        let hdr = f.cfg().experimental.contains("hdr");
        let want = files::app_command(
            app.unwrap_or(App::of(
                podstage_core::session::Kind::Play,
                f.cfg().sandboxes[0].surface,
            )),
            &mode,
            hdr,
            f.cfg().host.perf_metrics,
            f.cfg().sandboxes[0].preview_interval_s,
            None,
        );
        assert_eq!(session.app, want, "session.json and a prepare's app agree");
        let mut text = vec![session.app.title];
        text.extend(session.app.command);
        text
    };
    let after = |c: &[String], flag: &str| -> String {
        c[c.iter().position(|a| a == flag).unwrap() + 1].clone()
    };

    // Big Picture: Steam picks the window (-e), the helpers start first.
    f.set(Vec::new(), |_| {});
    let c = app_of(&f, None);
    assert_eq!(c[0], "Steam Big Picture");
    let c = &c[1..];
    assert_eq!(c[..2], ["/bin/sh", "-c"]);
    let gs = c.iter().position(|a| a == "gamescope").unwrap();
    for (flag, value) in [
        ("-W", "1280"),
        ("-H", "800"),
        ("-w", "1280"),
        ("-h", "800"),
        ("-r", "60"),
    ] {
        assert_eq!(after(&c[gs..], flag), value, "{flag}");
    }
    for flag in ["-e", "-f", "-b", "--expose-wayland", "--force-composition"] {
        assert!(c[gs..].iter().any(|a| a == flag), "{flag}: {c:?}");
    }
    assert!(!c.iter().any(|a| a == "--hdr-enabled"));
    assert_eq!(c[c.len() - 2..], ["steam", "-gamepadui"]);
    let helpers = &c[c.iter().position(|a| a == "--").unwrap() + 3];
    assert!(
        helpers.contains(&format!("\"{staged}\" perf-probe &")),
        "{helpers}"
    );
    assert!(
        helpers.contains(&format!("\"{staged}\" touch-pin &")),
        "{helpers}"
    );
    assert!(
        helpers.contains("gamescopectl composite_force 1"),
        "{helpers}"
    );
    assert!(helpers.ends_with("exec \"$@\""), "{helpers}");
    let outer = &c[2];
    assert!(outer.contains("LIBDECOR_PLUGIN_DIR"), "{outer}");
    assert!(outer.contains("DISABLE_FERRISCOPE_WSI=1"), "{outer}");

    // The launcher: no -e, the launcher in place of Steam; HDR, another
    // resolution, no frame time probe.
    f.set(Vec::new(), |cfg| {
        cfg.sandboxes[0].surface = Surface::Podstage;
        cfg.sandboxes[0].resolution = "1080p120".to_owned();
        cfg.host.perf_metrics = false;
        cfg.experimental.insert("hdr".to_owned());
    });
    let c = app_of(&f, None);
    assert_eq!(c[0], "podstage");
    let c = &c[1..];
    assert!(c.ends_with(&files::LAUNCHER.map(str::to_owned)), "{c:?}");
    assert!(!c.iter().any(|a| a == "-e"), "{c:?}");
    assert!(c.iter().any(|a| a == "--hdr-enabled"));
    assert!(c.windows(2).any(|w| w == ["env", "DXVK_HDR=1"]));
    let gs = c.iter().position(|a| a == "gamescope").unwrap();
    assert_eq!(after(&c[gs..], "-W"), "1920");
    assert_eq!(after(&c[gs..], "-r"), "120");
    assert!(!c.iter().any(|a| a.contains("perf-probe")), "{c:?}");
    assert!(c.iter().any(|a| a.contains("touch-pin")));

    // Probing the launcher's session keys the focused window: without
    // Steam no window has a Steam app id.
    f.set(Vec::new(), |cfg| cfg.host.perf_metrics = true);
    let c = app_of(&f, None);
    let probe = format!("\"{staged}\" perf-probe --focused &");
    assert!(c.iter().any(|a| a.contains(&probe)), "{c:?}");
    f.set(Vec::new(), |cfg| cfg.host.perf_metrics = false);

    // A login: Steam's sign-in on any surface.
    let c = app_of(&f, Some(App::Login));
    assert_eq!(c[0], "Steam sign-in");
    assert_eq!(c[c.len() - 2..], ["steam", "-gamepadui"]);
    assert!(c.iter().any(|a| a == "-e"));
    assert_eq!(
        App::of(podstage_core::session::Kind::Login, Surface::Podstage),
        App::Login
    );

    // A sandbox that asks for its resolution and got none here: the
    // config's default size.
    f.set(Vec::new(), |cfg| {
        cfg.sandboxes[0].resolution = "ask".to_owned()
    });
    let c = app_of(&f, None);
    let gs = c.iter().position(|a| a == "gamescope").unwrap();
    assert_eq!(after(&c[gs..], "-W"), "1280");
}

/// A stand-in program `name` in `bin`: a shell script.
fn tool(bin: &Path, name: &str, body: &str) {
    podstage_testkit::script(&bin.join(name), format!("#!/bin/sh\n{body}\n"));
}

/// The preview (F-IMG-03, F-MON-06): gamescope's child takes one frame of
/// the nested gamescope per `preview_interval_s` and writes it, scaled, to
/// `$HOME/.cache/podstage/thumb.png`, the file the monitor reads for the
/// preview and the first frame. Off (0), no loop runs. The script runs
/// here with stand-ins of `gamescopectl` and `ffmpeg` that copy a file, in
/// a process group of its own that is ended afterwards.
#[test]
fn test_app_writes_a_preview_frame_per_interval() {
    covers!("F-IMG-03", "F-MON-06");
    use std::os::unix::process::CommandExt;
    let mode = Mode {
        width: 1280,
        height: 800,
        fps: 60,
    };
    let helpers = |preview_s: u32| -> String {
        let app = files::app_command(App::BigPicture, &mode, false, false, preview_s, None);
        let c = app.command;
        c[c.iter().position(|a| a == "--").unwrap() + 3].clone()
    };
    assert!(!helpers(0).contains("screenshot"), "{}", helpers(0));
    let script = helpers(1);
    assert!(script.contains("gamescopectl screenshot"), "{script}");
    assert!(script.contains("sleep 1\n"), "{script}");

    let dir = tempfile::tempdir().unwrap();
    let (bin, home, run) = (
        dir.path().join("bin"),
        dir.path().join("home"),
        dir.path().join("run"),
    );
    for d in [&bin, &home, &run] {
        fs::create_dir_all(d).unwrap();
    }
    // gamescope writes the frame it was asked for; ffmpeg copies its input
    // to its last argument.
    tool(
        &bin,
        "gamescopectl",
        "[ \"$1\" = screenshot ] && printf frame > \"$2\"\nexit 0",
    );
    tool(
        &bin,
        "ffmpeg",
        "in=\nwhile [ $# -gt 1 ]; do [ \"$1\" = -i ] && in=$2; shift; done\ncp \"$in\" \"$1\"",
    );
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", &script, "podstage-app", "sleep", "30"])
        .env_clear()
        .env("PATH", path)
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &run)
        .process_group(0)
        .spawn()
        .unwrap();
    let group = rustix::process::Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    let thumb = home.join(".cache/podstage/thumb.png");
    let deadline = podstage_testkit::wait::deadline();
    while !exists(&thumb) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    let _ = child.wait();
    assert_eq!(fs::read(&thumb).ok().as_deref(), Some(&b"frame"[..]));
    // The scaled frame came in through its temp file and a rename.
    assert!(!exists(&home.join(".cache/podstage/.thumb-tmp.png")));
}

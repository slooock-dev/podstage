//! `session.json` in the share dir, and both written objects against the
//! session-files contract.

use std::fs;
use std::net::Ipv4Addr;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use podstage_core::config::Surface;
use podstage_core::session::files::{self, App};
use podstage_proto::session_files::{GamesFile, SessionFile, limits};
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::fix::{STARTED, exists, fix, json as read_json, mode, names};
use super::scene::put;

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
            "app": serde_json::to_value(files::app_command(App::BigPicture, None)).unwrap(),
            "share_dir": "/run/podstage",
            "preview_interval_s": 10,
            // The address `podman run` pins pasta's map-guest address to:
            // the streamer admits a host-local client's RTSP from it.
            "map_guest_addr": podstage_core::podman::argv::MAP_GUEST_ADDR.to_string(),
            // The Android app's asset origin and the stream page on this
            // machine: access from the network is not decided, so off.
            "browser_origins": [
                files::ANDROID_ORIGIN, "https://localhost:47800", "https://127.0.0.1:47800",
            ],
        })
    );
}

#[test]
fn test_the_streamer_admits_the_page_by_every_name_of_the_host_and_no_other() {
    covers!("F-BRS-11");
    let lan = [Ipv4Addr::new(192, 0, 2, 7), Ipv4Addr::new(198, 51, 100, 7)];
    // The kernel's host name file ends with a newline.
    assert_eq!(
        files::page_origins("Desk\n", &lan, 47800),
        [
            "https://localhost:47800",
            "https://127.0.0.1:47800",
            "https://desk.local:47800",
            "https://desk:47800",
            "https://192.0.2.7:47800",
            "https://198.51.100.7:47800",
        ]
    );
    // Without a name, and one address twice.
    assert_eq!(
        files::page_origins("", &[lan[0], lan[0]], 48000),
        [
            "https://localhost:48000",
            "https://127.0.0.1:48000",
            "https://192.0.2.7:48000",
        ]
    );
}

/// A session reads its `session.json`: the host's name and its networks,
/// VPN and container ones included, stay out of it while no page is served
/// on them.
#[test]
fn test_a_session_learns_the_hosts_names_only_with_access_from_the_network() {
    covers!("F-BRS-11");
    let f = fix();
    f.s.w.procs.set_hostname("desk");
    let origins = |lan: Option<bool>| -> Vec<String> {
        f.set(Vec::new(), |cfg| cfg.web.lan = lan);
        f.write(&f.games(&[]));
        let session = read_json(&f.share().join("session.json"));
        serde_json::from_value(session["browser_origins"].clone()).unwrap()
    };
    let local = [
        files::ANDROID_ORIGIN,
        "https://localhost:47800",
        "https://127.0.0.1:47800",
    ];
    for off in [None, Some(false)] {
        assert_eq!(origins(off), local, "{off:?}");
    }
    let on = origins(Some(true));
    assert_eq!(on[..3], local);
    assert_eq!(on[3..5], ["https://desk.local:47800", "https://desk:47800"]);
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

/// What `localectl status` prints on a host with this X11 keymap.
fn localectl(layout: &str, variant: &str) -> String {
    format!(
        "System Locale: LANG=C.UTF-8\n    VC Keymap: fr\n   X11 Layout: {layout}\n    \
         X11 Model: pc105\n  X11 Variant: {variant}\n"
    )
}

#[test]
fn test_the_keyboard_is_the_hosts_where_the_sandbox_names_none() {
    covers!("F-GAM-09");
    let keyboard = |host: Option<String>, own: (&str, &str)| {
        let f = fix();
        f.set(Vec::new(), |cfg| {
            cfg.sandboxes[0].keyboard_layout = own.0.to_owned();
            cfg.sandboxes[0].keyboard_variant = own.1.to_owned();
        });
        let asked = f.s.w.fake.on("localectl", ["status"]);
        match host {
            Some(text) => asked.ok(&text),
            None => asked.not_found(),
        }
        f.write(&f.games(&[]));
        let session = read_json(&f.share().join("session.json"));
        let of = |key: &str| session.get(key).and_then(Value::as_str).map(str::to_owned);
        (of("keyboard_layout"), of("keyboard_variant"))
    };
    let is =
        |layout: &str, variant: Option<&str>| (Some(layout.to_owned()), variant.map(str::to_owned));
    let german = || Some(localectl("de", "nodeadkeys"));
    assert_eq!(keyboard(german(), ("", "")), is("de", Some("nodeadkeys")));
    assert_eq!(
        keyboard(Some(localectl("fr", "(unset)")), ("", "")),
        is("fr", None)
    );
    // The sandbox's own goes first, and takes no variant of the host.
    assert_eq!(keyboard(german(), ("gb", "")), is("gb", None));
    // A host that names none, nothing usable, or has no localectl: the
    // streamer's default.
    for nothing in [
        Some(localectl("(unset)", "(unset)")),
        Some(localectl("n/a", "n/a")),
        Some(localectl("de;rm", "")),
        None,
    ] {
        assert_eq!(keyboard(nothing, ("", "")), (None, None));
    }
}

#[test]
fn test_share_dir_is_private_and_emptied() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(Vec::new(), |_| {});
    let share = f.share();
    fs::set_permissions(&share, fs::Permissions::from_mode(0o755)).unwrap();
    put(share.join("stream.json"), b"{}");
    put(share.join("app/locks/0123456789abcdef.json"), b"{}");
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

use super::*;
use crate::session::gate::Sources;
use moonshine::rtsp::{RtspGate as _, RtspStep as Lib};

fn file() -> SessionFile {
    serde_json::from_value(serde_json::json!({
        "session": "stream-b",
        "started": 1_700_000_000u64,
        "address": "127.0.0.1",
        "ports": { "rtsp": 0, "video": 48108, "control": 48109, "audio": 48111 },
        "hdr": false,
        "surface": "bigpicture",
        "app": { "title": "Steam Big Picture", "command": ["/usr/local/bin/podstage-session-app"], "steam_integration": true },
        "share_dir": "/run/podstage",
    }))
    .expect("session file")
}

/// The streamer's manager binds every client's streams to the address
/// of its admitted RTSP SETUP: it is built only through the gated RTSP
/// server. An ungated manager streams to any address that pings, and
/// a browser stream on it is not refused, silently.
#[tokio::test]
async fn the_streamer_s_manager_is_gated() {
    podstage_testkit::covers!("F-HST-09");
    let file = file();
    let config = library_config(&file).expect("config");
    let shutdown = ShutdownManager::<ShutdownReason>::new();
    let gate = Arc::new(RtspGate::new());
    let (manager, _rtsp) = library(
        &config,
        manager_settings(&config, input_limit(None)),
        file.session.as_str(),
        0,
        &GpuContext::new(),
        &shutdown,
        gate,
    )
    .await
    .expect("library");
    assert!(manager.gated());
    let _ = shutdown.trigger_shutdown(ShutdownReason::AppQuit);
}

/// The switch the engine sets with each launch and resume is the one the
/// session's pads read: a copy of its own would leave the Select rule on,
/// silently.
#[test]
fn the_pads_read_the_engine_s_guide_switch() {
    podstage_testkit::covers!("F-HST-08");
    let config = library_config(&file()).expect("config");
    let pads = manager_settings(&config, input_limit(None)).control.gamepad;
    assert!(!pads.home_button.own_home.load(Ordering::Relaxed));
    own_guide(&config).store(true, Ordering::Relaxed);
    assert!(pads.home_button.own_home.load(Ordering::Relaxed));
}

/// The library refuses a weaker handshake for the client that said so alone,
/// and no log of a launch holds its key.
#[test]
fn a_sealed_client_s_keys_say_so_and_print_no_key() {
    podstage_testkit::covers!("F-HST-08", "F-TKT-03");
    let keys = Keys {
        key: [0xab; 16],
        key_id: 7,
    };
    for sealed in [true, false] {
        let library = library_keys(&keys, sealed);
        assert_eq!(library.sealed, sealed);
        assert_eq!(library.remote_input_key, keys.key);
        assert_eq!(library.remote_input_key_id, keys.key_id);
    }
    let resume = Resume {
        keys,
        audio: Audio {
            channels: 2,
            mask: 3,
        },
        hdr: false,
        device: None,
        own_guide: false,
        sealed: true,
    };
    for sealed in [true, false] {
        let request = beside::request(Join {
            device: "phone".to_owned(),
            keys: resume.keys.clone(),
            sends: podstage_proto::host::Sends::Watch,
            sealed,
        });
        assert_eq!(request.keys.sealed, sealed, "beside the one that plays");
    }
    let printed = format!("{resume:?}");
    assert!(printed.contains("<redacted>"), "{printed}");
    assert!(!printed.contains("171"), "{printed}");
}

/// The library's RTSP hook asks the streamer's gate about each step
/// as the step it is: a step mapped to another would refuse the
/// client's handshake, or admit one the gate refuses.
#[test]
fn the_library_hook_asks_the_gate_about_each_step_as_it_is() {
    podstage_testkit::covers!("F-HST-09");
    let gate = Arc::new(RtspGate::new());
    let client = IpAddr::from([192, 0, 2, 60]);
    gate.arm(Sources::Client(client));
    let keeper = Gatekeeper(gate);
    let from = |text: &str| -> SocketAddr { text.parse().expect("address") };
    let (at, mapped) = (from("192.0.2.60:40000"), from("[::ffff:192.0.2.60]:40001"));
    assert!(!keeper.admit(from("192.0.2.61:40000"), &Lib::Options));
    assert!(keeper.admit(at, &Lib::Options));
    assert!(keeper.admit(at, &Lib::Describe));
    assert!(!keeper.admit(at, &Lib::Other));
    // An IPv4-mapped peer is the same client.
    assert!(keeper.admit(mapped, &Lib::Setup("video".into())));
    assert!(
        !keeper.admit(at, &Lib::Setup("video".into())),
        "set up twice"
    );
    assert!(keeper.admit(at, &Lib::Setup("audio".into())));
    assert!(keeper.admit(at, &Lib::Announce));
    assert!(!keeper.admit(at, &Lib::Other));
    assert!(keeper.admit(at, &Lib::Play));
    assert!(!keeper.admit(at, &Lib::Options), "one handshake per arm");
}

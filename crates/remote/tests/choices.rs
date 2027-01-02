//! The choices of this device in `client.json`, one for every session.

use podstage_remote::state::{ClientState, Pointer};
use podstage_sdlui::controller::Controller;
use podstage_testkit::covers;
use serde_json::json;

const HOST: &str = "http://192.168.1.50:47800";

/// The key is in the file only for another choice than `Automatic`; what
/// does not read is that, and the map a client up to 0.12 wrote per sandbox
/// is not read and goes with the next save.
#[test]
fn test_the_pointer_mode_is_one_for_the_device() {
    covers!("F-RMT-07");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    let load = |more: serde_json::Value| {
        let mut file = json!({"host": HOST, "token": "t", "device": "tablet"});
        for (key, value) in more.as_object().expect("keys") {
            file[key] = value.clone();
        }
        std::fs::write(&path, file.to_string()).expect("write");
        let state = ClientState::load(&path);
        assert_eq!(state.token, "t", "{more}");
        state.save(&path).expect("save");
        let written = std::fs::read(&path).expect("read");
        let written: serde_json::Value = serde_json::from_slice(&written).expect("json");
        (state.pointer, written)
    };
    let old = json!({"stream-a": "desktop"});
    for (more, mode, key) in [
        (json!({}), Pointer::Automatic, None),
        (json!({"pointer": old}), Pointer::Automatic, None),
        (
            json!({"pointer_mode": "automatic"}),
            Pointer::Automatic,
            None,
        ),
        (
            json!({"pointer_mode": "sideways"}),
            Pointer::Automatic,
            None,
        ),
        (json!({"pointer_mode": 5}), Pointer::Automatic, None),
        (
            json!({"pointer_mode": "games"}),
            Pointer::Games,
            Some("games"),
        ),
        (
            json!({"pointer_mode": "desktop", "pointer": old}),
            Pointer::Desktop,
            Some("desktop"),
        ),
    ] {
        let (read, written) = load(more.clone());
        assert_eq!(read, mode, "{more}");
        let keys = written.as_object().expect("keys");
        assert_eq!(keys.get("pointer_mode").and_then(|v| v.as_str()), key);
        assert!(!keys.contains_key("pointer"), "{more}");
    }
}

/// The controller is in the file only where one is set, and what does not
/// read is none.
#[test]
fn test_the_controller_is_kept_for_the_device() {
    covers!("F-RMT-12");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    for (stored, controller, kept) in [
        (json!(null), Controller::Automatic, None),
        (json!("automatic"), Controller::Automatic, None),
        (json!("xbox"), Controller::Xbox, Some("xbox")),
        (
            json!("playstation"),
            Controller::PlayStation,
            Some("playstation"),
        ),
        (json!("arcade"), Controller::Automatic, None),
        (json!(5), Controller::Automatic, None),
    ] {
        let file = json!({"host": HOST, "token": "t", "device": "tablet", "controller": stored});
        std::fs::write(&path, file.to_string()).expect("write");
        let state = ClientState::load(&path);
        assert_eq!(state.token, "t", "{stored:?}");
        assert_eq!(state.controller, controller, "{stored:?}");
        state.save(&path).expect("save");
        let written = std::fs::read(&path).expect("read");
        let written: serde_json::Value = serde_json::from_slice(&written).expect("json");
        assert_eq!(
            written.get("controller").and_then(|v| v.as_str()),
            kept,
            "{stored:?}"
        );
    }
}

/// The Steam button is in the file only where it is not Select held, the
/// default, and one that does not read is that.
#[test]
fn test_the_steam_button_is_kept_for_the_device() {
    covers!("F-RMT-10");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    for (stored, kept) in [
        (None, None),
        (Some(json!("select:hold=2000")), None),
        (Some(json!("off")), Some("off")),
        (Some(json!("l4:press")), Some("l4:press")),
        (
            Some(json!("select+l1:hold=1500")),
            Some("select+l1:hold=1500"),
        ),
        (Some(json!("l1+select:twice")), Some("select+l1:twice")),
        (Some(json!("guide:press")), None),
        (Some(json!("select+start+l1+r1:press")), None),
        (Some(json!("l4:hold=1")), None),
        (Some(json!("")), None),
        (Some(json!({"buttons": ["l4"]})), None),
        (Some(json!(null)), None),
    ] {
        let mut file = json!({"host": HOST, "token": "t", "device": "tablet"});
        if let Some(stored) = &stored {
            file["steam_button"] = stored.clone();
        }
        std::fs::write(&path, file.to_string()).expect("write");
        let state = ClientState::load(&path);
        assert_eq!(state.token, "t", "{stored:?}");
        let shown = state.steam_button.to_string();
        assert_eq!(shown, kept.unwrap_or("select:hold=2000"), "{stored:?}");
        state.save(&path).expect("save");
        let written = std::fs::read(&path).expect("read");
        let written: serde_json::Value = serde_json::from_slice(&written).expect("json");
        let key = written.as_object().expect("keys").get("steam_button");
        assert_eq!(key.and_then(|v| v.as_str()), kept, "{stored:?}");
        assert_eq!(key.is_some(), kept.is_some(), "{stored:?}");
    }
}

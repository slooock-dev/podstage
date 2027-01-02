//! The stream's figures, the one hint, and the notices of a session as the
//! state shows them (0.11 design 6.10, 6.15).

use std::fs::{self, File};
use std::path::Path;
use std::time::Duration;

use podstage_core::auth::devices::{self, Change};
use podstage_core::auth::invite;
use podstage_core::auth::rights::{self, Grant, Sandboxes};
use podstage_core::config::Surface;
use podstage_core::games::model::{self, Roots};
use podstage_core::monitor::Monitor;
use podstage_core::ops::{host, play};
use podstage_core::prefix::lock::{self, Holder};
use podstage_core::quality::{self, Hint, Quality};
use podstage_core::run::Caller;
use podstage_proto::api::{DeviceRight, SessionEntry, State};
use podstage_proto::host::{Codec, Open, StreamPhase};
use podstage_testkit::covers;
use serde_json::json;

use crate::monitor::scene::*;

#[path = "quality/reader.rs"]
mod reader;

const CERT: &str = "-----BEGIN CERTIFICATE-----\n\
                    cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBhIAAB/v8=\n\
                    -----END CERTIFICATE-----\n";

fn figures(loss: Option<f64>, encode_ms: f64) -> Quality {
    Quality {
        fps: 60.0,
        bitrate_kbps: 20_000.0,
        encode_ms,
        round_trip_ms: None,
        loss_percent: loss,
        hint: None,
    }
}

fn stats(at: u64, loss: f64, rtt: Option<f64>) -> String {
    json!({
        "at": at, "fps": 59.0, "bitrate_kbps": 18000.0, "encode_ms": 4.0,
        "gpu_encode_ms": null, "frames_total": 100, "key_frames_total": 1,
        "round_trip_ms": rtt, "loss_percent": loss,
        "stream": {
            "width": 1280, "height": 800, "fps": 60, "bitrate": 20_000_000,
            "codec": "hevc", "dynamic_range": "sdr", "chroma": "yuv420",
        },
    })
    .to_string()
}

#[test]
fn test_lost_packets_give_no_hint() {
    covers!("F-QLT-01");
    assert_eq!(quality::hint(&figures(Some(50.0), 1.0), 60.0), None);
    assert_eq!(quality::sentence(Hint::Network), None);
}

/// The figures at `fps` with this encode time.
fn at_rate(fps: f64, encode_ms: f64) -> Quality {
    Quality {
        fps,
        ..figures(None, encode_ms)
    }
}

#[test]
fn test_an_encoder_behind_the_frames_names_the_host() {
    covers!("F-QLT-01");
    // 25 ms a frame: 40 of the 60 asked.
    assert_eq!(quality::hint(&at_rate(40.0, 25.0), 60.0), Some(Hint::Host));
    // The same beside lost packets.
    let mut lossy = at_rate(25.0, 40.0);
    lossy.loss_percent = Some(5.0);
    assert_eq!(quality::hint(&lossy, 60.0), Some(Hint::Host));
    // No target, nothing to be behind.
    assert_eq!(quality::hint(&at_rate(10.0, 100.0), 0.0), None);
}

/// A GPU with little to do lowers its clock: encoding takes long and every
/// frame still comes.
#[test]
fn test_a_slow_encode_alone_is_no_hint() {
    covers!("F-QLT-01");
    // A still menu: 8 frames a second of 38 ms.
    assert_eq!(quality::hint(&at_rate(8.0, 38.0), 60.0), None);
    // Encoding overlaps, all 60 come.
    assert_eq!(quality::hint(&at_rate(60.0, 17.3), 60.0), None);
    // A game that draws 40 on purpose.
    assert_eq!(quality::hint(&at_rate(40.0, 6.0), 60.0), None);
    assert_eq!(quality::hint(&at_rate(0.0, 40.0), 60.0), None);
}

#[test]
fn test_stale_or_missing_stats_give_none() {
    covers!("F-QLT-02");
    let dir = tempfile::tempdir().unwrap();
    let share = dir.path();
    assert_eq!(quality::read(share, 100, 200), None);
    fs::write(share.join("stats.json"), stats(200, 0.0, None)).unwrap();
    assert!(quality::read(share, 100, 206).is_some());
    assert_eq!(quality::read(share, 100, 207), None);
    fs::write(share.join("stats.json"), "{").unwrap();
    assert_eq!(quality::read(share, 100, 200), None);
    // Without a negotiated stream there are no figures.
    let idle = stats(200, 0.0, None).replace("\"stream\":{", "\"x\":{");
    let mut idle: serde_json::Value = serde_json::from_str(&idle).unwrap();
    idle["stream"] = serde_json::Value::Null;
    fs::write(share.join("stats.json"), idle.to_string()).unwrap();
    assert_eq!(quality::read(share, 100, 200), None);
    // A link planted at the name is not followed.
    let other = dir.path().join("other");
    fs::write(&other, stats(200, 0.0, None)).unwrap();
    fs::remove_file(share.join("stats.json")).unwrap();
    std::os::unix::fs::symlink(&other, share.join("stats.json")).unwrap();
    assert_eq!(quality::read(share, 100, 200), None);
}

#[test]
fn test_stats_before_started_give_none() {
    covers!("F-QLT-02");
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("stats.json"), stats(99, 0.0, None)).unwrap();
    assert_eq!(quality::read(dir.path(), 100, 100), None);
    assert!(quality::read(dir.path(), 99, 100).is_some());
}

#[test]
fn test_loss_the_client_does_not_report_reads_as_none() {
    covers!("F-QLT-02");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stats.json");
    let mut file: serde_json::Value = serde_json::from_str(&stats(200, 5.0, None)).unwrap();
    fs::write(&path, file.to_string()).unwrap();
    let measured = quality::read(dir.path(), 100, 200).unwrap();
    assert_eq!(measured.loss_percent, Some(5.0));
    file["loss_unmeasured"] = json!(true);
    fs::write(&path, file.to_string()).unwrap();
    let unmeasured = quality::read(dir.path(), 100, 200).unwrap();
    assert_eq!(unmeasured.loss_percent, None);
}

/// A running session of `name`; the scene's clock is [`NOW`].
fn write_share(s: &Scene, name: &str, file: &str, text: &str) {
    let dir = s.w.paths().share_dir(&sid(name));
    put(dir.join(file), text.as_bytes());
}

/// The state as `caller` reads it, the host read from the scene's tree.
fn state_of(s: &Scene, caller: Caller) -> State {
    let mut monitor = Monitor::at(&s.root());
    let mut state = play::state_with(&s.ctx, caller.clone(), Vec::new(), &mut monitor).unwrap();
    play::reader::state(&mut state, &rights::access(&s.ctx, &caller).unwrap());
    state
}

fn state(s: &Scene) -> State {
    state_of(s, Caller::Local)
}

fn entry<'a>(state: &'a State, name: &str) -> &'a SessionEntry {
    state
        .sessions
        .iter()
        .find(|e| e.sandbox.as_ref() == Some(&sid(name)))
        .unwrap_or_else(|| panic!("no session {name}: {state:?}"))
}

#[test]
fn test_round_trip_reaches_the_quality() {
    covers!("F-QLT-02", "F-QLT-03");
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    write_share(&s, "stream-a", "stats.json", &stats(NOW, 3.0, Some(7.5)));
    let quality = entry(&state(&s), "stream-a").quality.clone().unwrap();
    assert_eq!(quality.round_trip_ms, Some(7.5));
    assert_eq!(quality.loss_percent, Some(3.0));
}

#[test]
fn test_the_stream_names_the_holder_by_the_register() {
    covers!("F-QLT-03");
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    devices::add_moonlight(&s.ctx, "steamdeck", CERT).unwrap();
    let (_, _, sha) = devices::moonlight(&s.ctx).unwrap().remove(0);
    let stream = |device: &str, state: &str, since: u64| {
        json!({
            "state": state, "device": device, "app_id": 1, "since": since,
            "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": "hevc",
        })
        .to_string()
    };
    write_share(
        &s,
        "stream-a",
        "stream.json",
        &stream(&sha, "streaming", NOW),
    );
    let seen = entry(&state(&s), "stream-a").stream.clone().unwrap();
    assert_eq!(seen.device.as_deref(), Some("steamdeck"));
    assert_eq!(seen.state, StreamPhase::Streaming);
    assert_eq!(seen.codec.and_then(|c| c.known()), Some(Codec::Hevc));
    assert_eq!(seen.mode.map(|m| (m.width, m.fps)), Some((1280, 60)));
    // A holder the register does not know is not shown as it was sent.
    let unknown = "f".repeat(64);
    write_share(
        &s,
        "stream-a",
        "stream.json",
        &stream(&unknown, "grace", NOW),
    );
    let seen = entry(&state(&s), "stream-a").stream.clone().unwrap();
    assert_eq!(seen.device, None);
    // A stream of an earlier start is not this session's.
    write_share(
        &s,
        "stream-a",
        "stream.json",
        &stream(&sha, "streaming", STARTED - 1),
    );
    assert_eq!(entry(&state(&s), "stream-a").stream, None);
}

/// A shared game of both sandboxes, and `stream-b` holding `file` of the
/// locks folder with its record.
fn with_game(tail: &str) -> Scene {
    scene_with(&format!(
        "{tail}\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"proton\"\n\
         target = \"/srv/games/Game.exe\"\nprefix_mode = \"shared\"\n\
         compat_tool = \"GE-Proton9-20\"\n"
    ))
}

fn held(s: &Scene, file: &Path) -> lock::Held {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    File::create(file).unwrap();
    let holder = Holder {
        game: "example-game".into(),
        session: "stream-b".into(),
        records: s.w.paths().share_dir(&sid("stream-b")).join("app/locks"),
        since: "2027-01-15T08:00:00+00:00".into(),
    };
    lock::hold(&s.ctx, file, &holder, Duration::from_millis(100)).unwrap()
}

/// A web device named `name` with the right `right`.
fn web_device(s: &Scene, name: &str, right: DeviceRight) -> devices::Device {
    let inv = invite::create(&s.ctx, None, Grant::of(right)).unwrap();
    let token = invite::redeem(&s.ctx, inv.code.as_str(), name).unwrap();
    devices::verify(&s.ctx, token.as_str()).unwrap().unwrap()
}

fn open_only(s: &Scene, device: &devices::Device, names: &[&str]) {
    let change = Change {
        sandboxes: Some(Sandboxes::Only(names.iter().map(|n| sid(n)).collect())),
        ..Change::default()
    };
    devices::patch(&s.ctx, &device.id, change).unwrap();
}

fn refused(s: &Scene, name: &str, since: u64) {
    put(
        s.home(name).join(".cache/podstage/refused.json"),
        json!({"game": "example-game", "since": since})
            .to_string()
            .as_bytes(),
    );
}

#[test]
fn test_refused_shows_for_60_s() {
    covers!("F-QLT-03");
    let s = with_game("");
    s.running("stream-a", Surface::Podstage, 1);
    let shown = model::shown(&s.config(), &Roots::resolve(&s.ctx.paths), &sid("stream-a")).unwrap();
    let prefix = shown[0].prefix().host_folder().unwrap().path().to_owned();
    let _lock = held(&s, &lock::path(&s.ctx, &prefix));
    refused(&s, "stream-a", NOW - 59);
    let notices = entry(&state(&s), "stream-a").refused.clone();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].name, "Example Game");
    assert_eq!(notices[0].holder, Some(sid("stream-b")));
    assert_eq!(notices[0].at, NOW - 59);
    // A holder that is the session itself is named too.
    let record = |name: &str| {
        let dir = s.w.paths().share_dir(&sid(name)).join("app/locks");
        dir.join(lock::name(&prefix).replace(".lock", ".json"))
    };
    fs::create_dir_all(record("stream-a").parent().unwrap()).unwrap();
    fs::rename(record("stream-b"), record("stream-a")).unwrap();
    let own = entry(&state(&s), "stream-a").refused.clone();
    assert_eq!(own[0].holder, Some(sid("stream-a")));
    refused(&s, "stream-a", NOW - 60);
    assert!(entry(&state(&s), "stream-a").refused.is_empty());
    // A game the sandbox does not show is not named.
    put(
        s.home("stream-a").join(".cache/podstage/refused.json"),
        json!({"game": "demo-racer", "since": NOW})
            .to_string()
            .as_bytes(),
    );
    assert!(entry(&state(&s), "stream-a").refused.is_empty());
}

#[test]
fn test_saves_elsewhere_reaches_the_state() {
    covers!("F-QLT-03");
    let s = with_game("");
    s.running("stream-a", Surface::Podstage, 1);
    let _lock = held(&s, &s.w.paths().locks_dir().join("save-example-game.lock"));
    let notice = |started: u64| {
        put(
            s.home("stream-a")
                .join(".cache/podstage/saves-elsewhere.json"),
            json!({"example-game": {"since": NOW - 5, "started": started}})
                .to_string()
                .as_bytes(),
        );
    };
    notice(STARTED);
    let notices = entry(&state(&s), "stream-a").saves_elsewhere.clone();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].holder, Some(sid("stream-b")));
    // A record of an earlier start says nothing about this one.
    notice(STARTED - 1);
    assert!(entry(&state(&s), "stream-a").saves_elsewhere.is_empty());
}

#[test]
fn test_a_device_sees_the_session_of_a_forbidden_sandbox_marked_not_allowed() {
    covers!("F-QLT-03");
    let s = with_game("");
    s.running("stream-a", Surface::Podstage, 1);
    write_share(&s, "stream-a", "stats.json", &stats(NOW, 0.0, None));
    write_share(
        &s,
        "stream-a",
        "stream.json",
        &json!({"state": "idle", "device": null, "app_id": null, "since": NOW,
                "mode": null, "codec": null})
        .to_string(),
    );
    refused(&s, "stream-a", NOW);
    let device = web_device(&s, "tablet", DeviceRight::Manage);
    let caller = Caller::Device(device.id.clone());
    let open = state_of(&s, caller.clone());
    let a = entry(&open, "stream-a");
    assert!(a.stream.is_some() && a.quality.is_some() && !a.refused.is_empty());
    open_only(&s, &device, &["stream-b"]);
    let closed = state_of(&s, caller);
    let sandbox = closed
        .sandboxes
        .iter()
        .find(|p| p.name == sid("stream-a"))
        .unwrap();
    // A device that manages reads every session as before.
    assert!(!sandbox.allowed);
    assert_eq!(entry(&closed, "stream-a"), entry(&open, "stream-a"));
}

#[test]
fn test_a_link_or_fifo_at_stream_json_reads_as_nothing_at_once() {
    covers!("F-QLT-03");
    let s = scene();
    let share = s.w.paths().share_dir(&sid("stream-a"));
    let file = share.join("stream.json");
    let idle = json!({"state": "idle", "device": null, "app_id": null, "since": NOW,
                      "mode": null, "codec": null})
    .to_string();
    let other = share.join("other.json");
    put(&other, idle.as_bytes());
    // Bounded: a read that blocks on the fifo fails the test, not hangs it.
    let read = || {
        let (ctx, (send, receive)) = (s.w.ctx(), std::sync::mpsc::channel());
        std::thread::spawn(move || {
            let _ = send.send(host::stream(&ctx, &sid("stream-a")));
        });
        receive
            .recv_timeout(Duration::from_secs(10))
            .expect("the read blocks")
    };
    fs::copy(&other, &file).unwrap();
    assert!(read().is_some());
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&other, &file).unwrap();
    assert_eq!(read(), None);
    fs::remove_file(&file).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&file)
        .status()
        .unwrap();
    assert!(made.success());
    assert_eq!(read(), None);
}

#[test]
fn test_unknown_stream_values_are_bounded() {
    covers!("F-QLT-03");
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    let long = format!("a\n\u{1b}{}", "b".repeat(500));
    write_share(
        &s,
        "stream-a",
        "stream.json",
        &json!({"state": long, "device": null, "app_id": null, "since": NOW,
                "mode": null, "codec": long})
        .to_string(),
    );
    let seen = entry(&state(&s), "stream-a").stream.clone().unwrap();
    let want = format!("a{}", "b".repeat(63));
    assert_eq!(seen.state, Open::Unknown(want.clone()));
    assert_eq!(seen.codec, Some(Open::Unknown(want)));
}

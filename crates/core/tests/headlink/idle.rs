//! The companion's look at running sessions: a device's session stops
//! once its stream ended for good or nobody streamed it for 600 s; a
//! surface's never; a session whose container ended loses its state, and
//! no look keeps a stop of a running session out.

use std::fs;
use std::time::Duration;

use podstage_core::ops::idle::{Due, IdleWatch, REAP_EVERY, Why};
use podstage_core::run::Outcome;
use podstage_core::session::{apps, lifecycle, state};
use podstage_proto::Sid;
use podstage_proto::api::Origin;
use podstage_proto::host::{Mode, StreamPhase, StreamState};
use podstage_testkit::covers;

use super::scene::*;
use super::support::{SHA_A, deck};

const RACER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/.local/share/demo-racer"
"#;

/// The scene clock's Unix seconds.
fn now(s: &Scene) -> u64 {
    s.ctx
        .clock
        .now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// `name` runs in container `n` since `started`, started by `origin`.
fn session(s: &Scene, name: &str, n: u32, started: u64, origin: Origin) {
    s.running(name, &container_id(n));
    s.plant_kept(
        name,
        "owner",
        started,
        Some(&container_id(n)),
        &["demo-racer"],
    );
    let mut record = s.record(name).unwrap();
    record.origin = origin;
    state::save(&s.ctx, &sid(name), &record).unwrap();
}

fn stream(s: &Scene, name: &str, phase: StreamPhase, since: u64) {
    let share = s.ctx.paths.share_dir(&sid(name));
    fs::create_dir_all(&share).unwrap();
    let state = StreamState {
        state: phase.into(),
        device: None,
        app_id: None,
        since,
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    fs::write(
        share.join("stream.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
}

/// `stream.json` of `name` as the streamer writes it at a `prepare` for
/// the device of certificate A at `since`: starting until its client
/// connects.
fn prepared(s: &Scene, name: &str, since: u64) {
    let share = s.ctx.paths.share_dir(&sid(name));
    fs::create_dir_all(&share).unwrap();
    let state = StreamState {
        state: StreamPhase::Starting.into(),
        device: Some(SHA_A.to_owned()),
        app_id: Some(apps::app_id(&sid(name))),
        since,
        mode: Some(Mode {
            width: 1920,
            height: 1080,
            fps: 60,
            fps_millihz: None,
        }),
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    fs::write(
        share.join("stream.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
}

fn none(_: &Sid) -> bool {
    false
}

#[test]
fn test_device_origin_session_stops_after_two_idle_ticks() {
    covers!("F-HST-27");
    let s = scene(42800);
    let t = now(&s);
    session(&s, "stream-a", 1, t, Origin::Device);
    let mut w = IdleWatch::default();
    // No stream.json: no answer, never idle.
    assert!(w.look(&s.ctx, &none).is_empty());
    stream(&s, "stream-a", StreamPhase::Starting, t);
    assert!(w.look(&s.ctx, &none).is_empty());
    stream(&s, "stream-a", StreamPhase::Streaming, t);
    assert!(w.look(&s.ctx, &none).is_empty());
    stream(&s, "stream-a", StreamPhase::Idle, t);
    assert!(
        w.look(&s.ctx, &none).is_empty(),
        "one idle look stops nothing"
    );
    // A resume between two idle looks: counted afresh.
    stream(&s, "stream-a", StreamPhase::Grace, t);
    assert!(w.look(&s.ctx, &none).is_empty());
    stream(&s, "stream-a", StreamPhase::Idle, t);
    assert!(w.look(&s.ctx, &none).is_empty());
    let due = w.look(&s.ctx, &none);
    assert_eq!(
        due,
        [Due {
            sid: sid("stream-a"),
            started: t,
            why: Why::Ended,
        }]
    );
    // A session a launch holds is not judged.
    let held = |sid: &Sid| sid.as_str() == "stream-a";
    assert!(w.look(&s.ctx, &held).is_empty());
    // A new start of the sandbox: what the old one streamed is forgotten.
    let mut record = s.record("stream-a").unwrap();
    record.started = t + 5;
    state::save(&s.ctx, &sid("stream-a"), &record).unwrap();
    assert!(w.look(&s.ctx, &none).is_empty());
    assert!(w.look(&s.ctx, &none).is_empty());
}

#[test]
fn test_device_origin_stop_runs_the_final_reconcile() {
    covers!("F-HST-27", "F-HST-18");
    let s = scene(43400);
    s.config_with("", "", RACER);
    s.w.run().on("podman", ["exec"]).ok("");
    let t = now(&s);
    session(&s, "stream-a", 1, t, Origin::Device);
    // A due of an earlier start stops nothing.
    let stale = Due {
        sid: sid("stream-a"),
        started: t - 1,
        why: Why::Ended,
    };
    podstage_core::ops::idle::act(&s.ctx, &stale).unwrap();
    assert!(s.record("stream-a").is_some());
    let due = Due {
        started: t,
        ..stale
    };
    podstage_core::ops::idle::act(&s.ctx, &due).unwrap();
    let calls = s.podman_calls();
    let exec = calls.iter().position(|c| c[0] == "exec").unwrap();
    let stop = calls.iter().position(|c| c[0] == "stop").unwrap();
    assert!(exec < stop);
    let at = calls[exec].iter().position(|a| a == "saves").unwrap();
    assert_eq!(calls[exec][at + 1], "reconcile");
    assert!(calls[exec].contains(&"--final".to_owned()));
    assert!(s.record("stream-a").is_none());
}

#[test]
fn test_surface_origin_session_is_never_stopped() {
    covers!("F-HST-27");
    let s = scene(44000);
    let t = now(&s);
    session(&s, "stream-a", 1, t, Origin::Surface);
    let mut w = IdleWatch::default();
    stream(&s, "stream-a", StreamPhase::Streaming, t);
    assert!(w.look(&s.ctx, &none).is_empty());
    stream(&s, "stream-a", StreamPhase::Idle, t);
    for _ in 0..3 {
        assert!(w.look(&s.ctx, &none).is_empty());
    }
    s.w.advance(Duration::from_secs(3600));
    assert!(w.look(&s.ctx, &none).is_empty());
    assert!(s.record("stream-a").is_some());
}

/// The end of the game a device started the session for stops it, whoever's
/// session it is; of another session nobody reads `launch.json`.
#[test]
fn test_a_session_started_for_a_game_ends_with_it() {
    covers!("F-SES-13");
    let s = scene(47200);
    let t = now(&s);
    session(&s, "stream-a", 1, t, Origin::Surface);
    stream(&s, "stream-a", StreamPhase::Streaming, t);
    let app = s.ctx.paths.share_dir(&sid("stream-a")).join("app");
    fs::create_dir_all(&app).unwrap();
    let says = |app_id: &str, state: &str, since: u64| {
        let text = format!(r#"{{"app": "{app_id}", "state": "{state}", "since": {since}}}"#);
        fs::write(app.join("launch.json"), text).unwrap();
    };
    let mut w = IdleWatch::default();
    let due = |w: &mut IdleWatch| w.look(&s.ctx, &none);
    says("1234", "ended", t + 5);
    let mut record = s.record("stream-a").unwrap();
    record.app = Some(1234);
    state::save(&s.ctx, &sid("stream-a"), &record).unwrap();
    assert!(due(&mut w).is_empty(), "it does not end with its game");
    record.ends_with_app = true;
    state::save(&s.ctx, &sid("stream-a"), &record).unwrap();
    for (app_id, state, since) in [
        ("999", "ended", t + 5),
        ("1234", "interstitial", t + 5),
        ("1234", "ended", t - 1),
        ("1234", "over", t + 5),
    ] {
        says(app_id, state, since);
        assert!(due(&mut w).is_empty(), "{app_id} {state}");
    }
    fs::remove_file(app.join("launch.json")).unwrap();
    assert!(due(&mut w).is_empty());
    says("1234", "ended", t);
    let want = Due {
        sid: sid("stream-a"),
        started: t,
        why: Why::GameEnded,
    };
    assert_eq!(due(&mut w), std::slice::from_ref(&want));
    // Another game went into the session since the look.
    let ends = |with_app: bool| {
        let mut record = s.record("stream-a").unwrap();
        record.ends_with_app = with_app;
        state::save(&s.ctx, &sid("stream-a"), &record).unwrap();
    };
    ends(false);
    podstage_core::ops::idle::act(&s.ctx, &want).unwrap();
    assert!(s.record("stream-a").is_some(), "it ends with no game now");
    ends(true);
    podstage_core::ops::idle::act(&s.ctx, &want).unwrap();
    assert!(s.record("stream-a").is_none());
}

#[test]
fn test_unused_device_session_stops_after_600_s() {
    covers!("F-HST-27");
    let s = scene(44600);
    deck(&s);
    let t = now(&s);
    // Started 30 s ago, prepared 20 s ago, its client never connected:
    // the streamer reads starting until a client or a cancel comes.
    session(&s, "stream-a", 1, t - 30, Origin::Device);
    prepared(&s, "stream-a", t - 20);
    let mut w = IdleWatch::default();
    assert!(w.look(&s.ctx, &none).is_empty());
    s.w.advance(Duration::from_secs(579));
    assert!(w.look(&s.ctx, &none).is_empty());
    s.w.advance(Duration::from_secs(1));
    let due = w.look(&s.ctx, &none);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].why, Why::Unused);
    assert_eq!(due[0].started, t - 30);
    // A fresh prepare moves `since`: the clock starts over.
    let mut w = IdleWatch::default();
    prepared(&s, "stream-a", now(&s) - 5);
    assert!(w.look(&s.ctx, &none).is_empty());
    // Idle after its start, never streamed: the same rule.
    stream(&s, "stream-a", StreamPhase::Idle, now(&s) - 600);
    assert_eq!(w.look(&s.ctx, &none)[0].why, Why::Unused);
}

#[test]
fn test_unused_rule_survives_a_service_restart() {
    covers!("F-HST-27");
    let s = scene(45200);
    let t = now(&s);
    // Started 800 s ago, idle since 700 s: a fresh watch (a restarted
    // service) stops it at its first look.
    session(&s, "stream-a", 1, t - 800, Origin::Device);
    stream(&s, "stream-a", StreamPhase::Idle, t - 700);
    // Started 800 s ago, its stream ended 10 s ago: judged from then.
    session(&s, "stream-b", 2, t - 800, Origin::Device);
    stream(&s, "stream-b", StreamPhase::Idle, t - 10);
    let due = IdleWatch::default().look(&s.ctx, &none);
    assert_eq!(
        due,
        [Due {
            sid: sid("stream-a"),
            started: t - 800,
            why: Why::Unused,
        }]
    );
}

#[test]
fn test_session_whose_container_ended_loses_its_state() {
    covers!("F-HST-30");
    let s = scene(45800);
    let t = now(&s);
    session(&s, "stream-a", 1, t, Origin::Surface);
    // stream-b's container is gone; its state is older than a start's
    // window.
    s.plant("stream-b", "b-owner", t, Some(&container_id(2)));
    s.age("stream-b", Duration::from_secs(60));
    s.age("stream-a", Duration::from_secs(60));
    let mut w = IdleWatch::default();
    // The first look with a state reaps.
    w.look(&s.ctx, &none);
    assert!(s.record("stream-b").is_none());
    assert!(
        s.record("stream-a").is_some(),
        "a running container keeps its state"
    );
    // One listing for the round; the running container is never asked
    // about (that ask would hold its sandbox lock).
    let calls = s.podman_calls();
    let lists = |s: &Scene| s.podman_calls().iter().filter(|c| c[0] == "ps").count();
    assert_eq!(lists(&s), 1);
    assert!(
        !calls
            .iter()
            .any(|c| c[0] == "container" && c.contains(&container_id(1))),
        "{calls:?}"
    );
    // The next reap comes REAP_EVERY later, or that long after a listing
    // of a state build, which reaped on its own.
    s.plant("stream-b", "b-owner", t, Some(&container_id(2)));
    s.age("stream-b", Duration::from_secs(60));
    w.look(&s.ctx, &none);
    assert!(s.record("stream-b").is_some());
    s.w.advance(REAP_EVERY - Duration::from_secs(1));
    w.listed(s.ctx.clock.monotonic());
    s.w.advance(Duration::from_secs(1));
    w.look(&s.ctx, &none);
    assert!(s.record("stream-b").is_some());
    assert_eq!(lists(&s), 1);
    s.w.advance(REAP_EVERY);
    w.look(&s.ctx, &none);
    assert!(s.record("stream-b").is_none());
    assert_eq!(lists(&s), 2);
}

/// No session state, no podman call, however long the watch looks;
/// the folder an ended session leaves holds no state.
#[test]
fn test_no_session_state_asks_podman_nothing() {
    covers!("F-HST-30");
    let s = scene(46600);
    fs::create_dir_all(s.ctx.paths.session_dir(&sid("stream-a"))).unwrap();
    let mut w = IdleWatch::default();
    for _ in 0..10 {
        assert!(w.look(&s.ctx, &none).is_empty());
        s.w.advance(Duration::from_secs(15));
    }
    assert!(s.podman_calls().is_empty(), "{:?}", s.podman_calls());
}

#[test]
fn test_a_stop_during_a_reap_round_is_never_busy() {
    covers!("F-HST-26", "F-HST-30");
    let s = scene(46400);
    s.config_with("", "", RACER);
    s.w.run().on("podman", ["exec"]).ok("");
    let t = now(&s);
    session(&s, "stream-a", 1, t, Origin::Surface);
    s.age("stream-a", Duration::from_secs(60));
    // An ask about the running container takes 1.5 s: a round that held
    // the sandbox lock over it would keep the stop out past its 500 ms.
    let (pod, slow) = (s.pod.clone(), container_id(1));
    s.w.run()
        .on(
            "podman",
            ["container", "inspect", "--format", "{{.State.Status}}"],
        )
        .answer_with(move |cmd| {
            let name = args_of(cmd).pop().unwrap_or_default();
            if name == slow {
                std::thread::sleep(Duration::from_millis(1500));
                return ok("running\n");
            }
            match pod.state_of(&name) {
                Some(state) => ok(&format!("{state}\n")),
                None => Outcome::Ran {
                    status: 125,
                    out: String::new(),
                    err: format!("no such container {name}\n"),
                    truncated: false,
                },
            }
        });
    // The first look with a state reaps.
    let mut w = IdleWatch::default();
    let ctx = s.ctx.clone();
    let round = std::thread::spawn(move || w.look(&ctx, &none));
    std::thread::sleep(Duration::from_millis(200));
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), None).unwrap());
    round.join().unwrap();
    assert!(s.record("stream-a").is_none());
}

fn ok(out: &str) -> Outcome {
    Outcome::Ran {
        status: 0,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

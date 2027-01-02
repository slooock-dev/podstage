//! The queued app of `session start --app` (F-CLI-21a, F-IMG-04): the
//! state records it, and the launch that starts the session's app carries
//! it, no other.

use std::fs;

use podstage_core::auth::devices::Device;
use podstage_core::config::Surface;
use podstage_core::monitor::Monitor;
use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::{apps, lifecycle};
use podstage_proto::Code;
use podstage_proto::api::{LaunchHold, StreamKind, StreamTicket, Surface as ApiSurface};
use podstage_proto::host::{
    AppCommand, HeadResume, PrepareAnswer, PrepareRequest, StreamPhase, StreamState,
};
use podstage_proto::session_files::SessionFile;
use podstage_testkit::covers;
use podstage_testkit::fake_streamer::{Options, Streamer};

use super::scene::*;
use super::support::*;
use super::{AT, FROM, ask, restream, signed_in, ticket};

/// stream-a started with 1234 queued.
fn queued(s: &Scene) {
    lifecycle::start_queued(
        &s.ctx,
        Caller::Local,
        &req("stream-a"),
        1234,
        &Lines::default(),
        &s.host,
    )
    .unwrap();
}

/// A Moonlight launch of stream-a by `device`.
fn moonlight(s: &Scene, device: &Device) -> PrepareAnswer {
    play::device_launch_on(&s.ctx, device, launch_of("stream-a"), &s.host).unwrap()
}

/// A Moonlight resume of stream-a by `device` (a prepare without an app).
fn resume(s: &Scene, device: &Device) -> PrepareAnswer {
    let call = HeadResume {
        id: 8,
        device: SHA_A.to_owned(),
        app_id: apps::app_id(&sid("stream-a")),
        keys: launch_of("stream-a").keys,
        audio: launch_of("stream-a").audio,
        hdr: false,
        peer: MOONLIGHT,
    };
    play::device_resume(&s.ctx, device, call).unwrap()
}

/// The last prepare `streamer` got.
fn last(streamer: &Streamer) -> PrepareRequest {
    streamer.prepares().pop().expect("a prepare")
}

fn share(s: &Scene) -> std::path::PathBuf {
    s.ctx.paths.share_dir(&sid("stream-a"))
}

/// `stream.json` of stream-a at `phase` since the session's start.
fn stream_at(s: &Scene, phase: StreamPhase) {
    let state = StreamState {
        state: phase.into(),
        device: None,
        app_id: None,
        since: s.record("stream-a").unwrap().started,
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    fs::write(
        share(s).join("stream.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
}

/// The launch hold the state shows for stream-a.
fn shown_hold(s: &Scene) -> Option<LaunchHold> {
    let mut monitor = Monitor::at(&s.root());
    let state = play::state_with(&s.ctx, Caller::Local, Vec::new(), &mut monitor).unwrap();
    let entry = state
        .sessions
        .iter()
        .find(|e| e.sandbox == Some(sid("stream-a")));
    entry.unwrap().launch.clone()
}

/// stream-a and stream-b with Steam signed in, stream-a's streamer proven.
fn steam_scene(base: u16) -> Scene {
    let s = bare(base);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    s.config("steam = true\n", "");
    proven(&s);
    s.runs();
    s
}

/// The prepare's app runs the queued launch of 1234.
fn carries(p: &PrepareRequest) -> bool {
    runs_queued(p.app.as_ref())
}

/// `app` runs the queued launch of 1234.
fn runs_queued(app: Option<&AppCommand>) -> bool {
    let app = app.expect("a launch sends its app");
    let script = app.command.join(" ");
    script.contains("\"/run/podstage-bin/podstage\" launch-when-ready 1234 &")
}

/// A browser ticket for stream-a by `device`.
fn page(s: &Scene, device: &Device) {
    let mut req = ask("stream-a");
    req.kind = StreamKind::Browser;
    let caller = Caller::Device(device.id.clone());
    let answer = play::stream_ticket(&s.ctx, caller, req, AT, FROM).unwrap();
    assert!(matches!(answer, StreamTicket::Browser(_)), "{answer:?}");
}

#[test]
fn test_first_prepare_carries_the_queued_launch_once() {
    covers!("F-CLI-21a", "F-IMG-04");
    let s = steam_scene(24200);
    let deck = signed_in(&s, "steamdeck");
    lifecycle::start_queued(
        &s.ctx,
        Caller::Local,
        &req("stream-a"),
        1234,
        &Lines::default(),
        &s.host,
    )
    .unwrap();
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.app, Some(1234));
    assert_eq!(
        record.surface,
        Surface::Bigpicture,
        "--app runs Big Picture"
    );
    // session.json's app is no launch: it never carries the queued one.
    let file = s.ctx.paths.share_dir(&sid("stream-a")).join("session.json");
    let file: SessionFile = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert!(!file.app.command.join(" ").contains("launch-when-ready"));

    // A refused prepare launched nothing: the next launch carries it.
    let failing = restream(&s, |o| Options {
        fail_prepare: true,
        ..o
    });
    ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert!(carries(&failing.prepares()[0]));
    drop(failing);

    let streamer = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    // The holder asks again: a resume, the app keeps running.
    ticket(&s, &deck, ask("stream-a")).unwrap();
    let sent = streamer.prepares();
    assert_eq!(sent.len(), 2);
    assert!(carries(&sent[0]), "the first launch carries it");
    assert!(!carries(&sent[1]), "a resume does not");
    drop(streamer);

    // A later stream session of the same start starts Steam without it.
    let fresh = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert!(!carries(&fresh.prepares()[0]));
    drop(fresh);

    // A new start queues it again.
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), None).unwrap());
    lifecycle::start_queued(
        &s.ctx,
        Caller::Local,
        &req("stream-a"),
        1234,
        &Lines::default(),
        &s.host,
    )
    .unwrap();
    let again = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert!(carries(&again.prepares()[0]));
}

#[test]
fn test_queued_app_needs_big_picture() {
    covers!("F-CLI-21a");
    let s = steam_scene(24500);
    let mut asked = req("stream-a");
    asked.surface = Some(ApiSurface::Podstage);
    let e = lifecycle::start_queued(
        &s.ctx,
        Caller::Local,
        &asked,
        1234,
        &Lines::default(),
        &s.host,
    )
    .unwrap_err();
    assert_eq!(
        (e.code, e.extra["fields"].is_object()),
        (Code::Invalid, true),
        "{e}"
    );
    let e = lifecycle::start_queued(
        &s.ctx,
        Caller::Local,
        &req("stream-a"),
        0,
        &Lines::default(),
        &s.host,
    )
    .unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert!(s.record("stream-a").is_none());
}

#[test]
fn test_moonlight_launch_carries_the_queued_app_once() {
    covers!("F-CLI-21a", "F-IMG-04");
    let s = steam_scene(24800);
    queued(&s);
    let device = deck(&s);
    let streamer = restream(&s, |o| o);
    // Moonlight resumes a stream session the streamer already runs for
    // it: the queued app sent along is ignored, so it stays queued.
    resume(&s, &device);
    let answer = moonlight(&s, &device);
    assert!(answer.resumed);
    assert!(carries(&last(&streamer)));
    drop(streamer);
    // The first new launch carries it; the next ones do not.
    let streamer = restream(&s, |o| o);
    let answer = moonlight(&s, &device);
    assert!(!answer.resumed);
    assert!(carries(&last(&streamer)));
    moonlight(&s, &device);
    assert!(!carries(&last(&streamer)), "a resume does not");
    drop(streamer);
    let streamer = restream(&s, |o| o);
    assert!(!moonlight(&s, &device).resumed);
    assert!(!carries(&last(&streamer)), "a later app run does not");
}

#[test]
fn test_a_new_app_run_drops_the_hold_of_the_last() {
    covers!("F-MON-06", "F-IMG-04");
    let s = steam_scene(25100);
    queued(&s);
    let deck = signed_in(&s, "steamdeck");
    let streamer = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    // The helper of this app run reports a hold.
    let since = s.record("stream-a").unwrap().started;
    let hold = format!(r#"{{"app": "1234", "state": "interstitial", "since": {since}}}"#);
    fs::write(share(&s).join("app/launch.json"), &hold).unwrap();
    stream_at(&s, StreamPhase::Streaming);
    assert_eq!(shown_hold(&s).map(|h| h.app), Some("1234".to_owned()));
    // A resume keeps the app run, and its hold.
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert!(share(&s).join("app/launch.json").exists());
    // No stream of this start: the app run ended, its hold is not shown.
    stream_at(&s, StreamPhase::Idle);
    assert_eq!(shown_hold(&s), None);
    fs::remove_file(share(&s).join("stream.json")).unwrap();
    assert_eq!(shown_hold(&s), None);
    stream_at(&s, StreamPhase::Grace);
    assert!(shown_hold(&s).is_some(), "the app runs on in the grace");
    drop(streamer);
    // The app restarts within the session: the old hold is gone.
    let _fresh = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert!(!share(&s).join("app/launch.json").exists());
    stream_at(&s, StreamPhase::Streaming);
    assert_eq!(shown_hold(&s), None);
}

/// A browser ticket the streamer answers as launching is booked as the
/// launch when it is answered: the page's start carries the queued app,
/// no later launch does, and the last run's hold goes. A ticket that
/// joins books nothing.
#[test]
fn test_a_launching_browser_ticket_is_booked_as_the_launch() {
    covers!("F-CLI-21a", "F-BRS-05");
    let s = steam_scene(25400);
    queued(&s);
    let deck = signed_in(&s, "steamdeck");
    let streamer = restream(&s, |o| o);
    let since = s.record("stream-a").unwrap().started;
    let hold = format!(r#"{{"app": "1234", "state": "interstitial", "since": {since}}}"#);
    fs::write(share(&s).join("app/launch.json"), &hold).unwrap();
    page(&s, &deck);
    assert!(runs_queued(streamer.browsers()[0].app.as_ref()));
    assert!(
        !share(&s).join("app/launch.json").exists(),
        "the last run's hold"
    );
    // The holder's next ticket joins the session its page starts.
    fs::write(share(&s).join("app/launch.json"), &hold).unwrap();
    page(&s, &deck);
    assert!(
        share(&s).join("app/launch.json").exists(),
        "a join keeps the hold"
    );
    drop(streamer);
    // Nobody redeemed the ticket: the queued app is gone all the same.
    let fresh = restream(&s, |o| o);
    ticket(&s, &deck, ask("stream-a")).unwrap();
    assert!(!carries(&fresh.prepares()[0]));
}

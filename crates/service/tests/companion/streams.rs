//! The streams of the running sessions, from the files to the notices.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use podstage_core::ops::play;
use podstage_core::run::Ctx;
use podstage_proto::Sid;
use podstage_service::tray::events::{Events, Streams};
use podstage_service::tray::model::Extras;

use super::pairing::Tray;
use super::*;

const CONTAINER: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

/// A running session of `stream-a` that the steamdeck paired for.
fn running_session(ctx: &Ctx) -> Sid {
    devices::add_moonlight(ctx, "steamdeck", CERT_A).unwrap();
    let a = sid("stream-a");
    let home = ctx.paths.data_dir.join("homes").join("stream-a");
    let record = state::Record {
        owner: "owner".to_owned(),
        started: 100,
        origin: Origin::Surface,
        kind: podstage_core::session::Kind::Play,
        surface: podstage_core::config::Surface::Podstage,
        resolution: "1920x1080@60".to_owned(),
        container: Some(CONTAINER.to_owned()),
        home: home.clone(),
        library_rw: false,
        writes: Some(vec![home]),
        prefixes: Vec::new(),
        kept: Vec::new(),
        app: None,
        ends_with_app: false,
        mouse_keyboard: true,
        lan: None,
    };
    state::save(ctx, &a, &record).unwrap();
    fs::create_dir_all(ctx.paths.share_dir(&a)).unwrap();
    a
}

fn stream_file(ctx: &Ctx, a: &Sid) -> PathBuf {
    ctx.paths.share_dir(a).join("stream.json")
}

/// As the streamer writes it: whole, by rename.
fn write(ctx: &Ctx, a: &Sid, phase: StreamPhase) {
    let state = StreamState {
        state: phase.into(),
        device: Some(SHA_A.to_owned()),
        app_id: None,
        since: 100,
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    let path = stream_file(ctx, a);
    let next = path.with_extension("next");
    fs::write(&next, serde_json::to_vec(&state).unwrap()).unwrap();
    fs::rename(next, path).unwrap();
}

/// One look as the tick takes it, and what the tray tells of it.
fn look(ctx: &Ctx, last: &mut Streams, events: &mut Events) -> Vec<String> {
    if let Ok(now) = play::streams(ctx, last) {
        *last = now;
    }
    let extras = Extras {
        streams: Some(last.clone()),
        ..Extras::default()
    };
    let told = events.observe(&extras, "en");
    told.into_iter().map(|n| n.body).collect()
}

#[test]
fn test_a_read_that_fails_is_no_news_of_a_stream() {
    covers!("F-TRY-01");
    let w = World::new();
    w.config(CONFIG);
    let ctx = w.ctx();
    let a = running_session(&ctx);
    let (mut last, mut events) = (Streams::new(), Events::new());
    write(&ctx, &a, StreamPhase::Idle);
    assert!(look(&ctx, &mut last, &mut events).is_empty());
    write(&ctx, &a, StreamPhase::Streaming);
    let started = ["steamdeck started streaming 'stream-a'."];
    assert_eq!(look(&ctx, &mut last, &mut events), started);

    let sessions = ctx.paths.state_dir().join("sessions");
    let record = ctx.paths.session_dir(&a).join(state::FILE);
    let kept_record = fs::read(&record).unwrap();
    let mode = |bits| fs::set_permissions(&sessions, fs::Permissions::from_mode(bits)).unwrap();
    // The listing, the session's state, its stream file.
    for case in 0..3 {
        match case {
            0 => mode(0o000),
            1 => fs::write(&record, "{").unwrap(),
            _ => fs::write(stream_file(&ctx, &a), "{").unwrap(),
        }
        let failed = look(&ctx, &mut last, &mut events);
        mode(0o700);
        fs::write(&record, &kept_record).unwrap();
        write(&ctx, &a, StreamPhase::Streaming);
        assert!(failed.is_empty(), "case {case}: {failed:?}");
        let again = look(&ctx, &mut last, &mut events);
        assert!(again.is_empty(), "case {case}: {again:?}");
    }
    // A drop behind a failed look is still told.
    mode(0o000);
    write(&ctx, &a, StreamPhase::Grace);
    assert!(look(&ctx, &mut last, &mut events).is_empty());
    mode(0o700);
    assert_eq!(
        look(&ctx, &mut last, &mut events),
        ["steamdeck disconnected; the session of 'stream-a' keeps running."]
    );
    // A session that is gone is forgotten.
    state::clear(&ctx, &a, None).unwrap();
    assert!(look(&ctx, &mut last, &mut events).is_empty());
    assert!(last.is_empty());
}

#[test]
fn test_the_tick_brings_a_stream_to_the_tray() {
    covers!("F-TRY-01");
    let rig = Rig::new(CONFIG);
    let ctx = rig.world.ctx();
    let a = running_session(&ctx);
    rig.pod
        .container(&ctx.paths.container_name(&a))
        .id(CONTAINER)
        .state("running")
        .image(IMAGE)
        .session("stream-a")
        .add();
    write(&ctx, &a, StreamPhase::Idle);
    let svc = rig.serve();
    rig.serving(&svc);
    until("the first look", || {
        svc.shared()
            .companion
            .streams()
            .is_some_and(|s| !s.is_empty())
    });
    let tray = Tray::start(&svc);
    write(&ctx, &a, StreamPhase::Streaming);
    until("the start's notice", || !tray.told().is_empty());
    // The menu's line and the tooltip follow without the menu opening, the
    // world's clock standing still.
    until("the session line", || tray.tooltip().contains("steamdeck"));
    write(&ctx, &a, StreamPhase::Grace);
    until("the line without it", || {
        tray.tooltip().contains("no device")
    });
    until("the drop's notice", || tray.told().len() == 2);
    assert_eq!(
        tray.told(),
        [
            "steamdeck started streaming 'stream-a'.",
            "steamdeck disconnected; the session of 'stream-a' keeps running.",
        ]
    );
    svc.stop().unwrap();
}

#[test]
fn test_the_tick_hands_the_streaming_sessions_on() {
    covers!("F-HST-32");
    let rig = Rig::new(CONFIG);
    let ctx = rig.world.ctx();
    let a = running_session(&ctx);
    rig.pod
        .container("podstage-stream-a")
        .id(CONTAINER)
        .state("running")
        .image(IMAGE)
        .add();
    write(&ctx, &a, StreamPhase::Streaming);
    let svc = rig.serve();
    let streaming = svc.shared().companion.streaming();
    until("the stream", || streaming.borrow().contains(&a));
    write(&ctx, &a, StreamPhase::Grace);
    until("its end", || streaming.borrow().is_empty());
}

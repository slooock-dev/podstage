//! Idle device sessions and who may see a holder.

use super::*;

#[test]
fn test_tick_stops_an_ended_device_session() {
    covers!("F-HST-27");
    let rig = Rig::new(CONFIG);
    let ctx = rig.world.ctx();
    let a = sid("stream-a");
    let container = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";
    rig.pod
        .container(&ctx.paths.container_name(&a))
        .id(container)
        .state("running")
        .image(IMAGE)
        .add();
    let home = rig.world.root().join("homes").join("stream-a");
    let record = state::Record {
        owner: "owner".to_owned(),
        started: 100,
        origin: Origin::Device,
        kind: podstage_core::session::Kind::Play,
        surface: podstage_core::config::Surface::Podstage,
        resolution: "1920x1080@60".to_owned(),
        container: Some(container.to_owned()),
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
    state::save(&ctx, &a, &record).unwrap();
    let share = ctx.paths.share_dir(&a);
    fs::create_dir_all(&share).unwrap();
    let write = |phase: StreamPhase| {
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
        fs::write(
            share.join("stream.json"),
            serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
    };
    write(StreamPhase::Streaming);
    let svc = rig.serve();
    rig.serving(&svc);
    std::thread::sleep(Duration::from_millis(200));
    assert!(state::load(&ctx, &a).unwrap().is_some());
    write(StreamPhase::Idle);
    until("the stop", || state::load(&ctx, &a).unwrap().is_none());
    let stops = rig.podman_calls("stop");
    assert!(
        stops
            .iter()
            .any(|s| s.last().map(String::as_str) == Some(container))
    );
    svc.stop().unwrap();
}

#[test]
fn test_a_device_without_the_right_never_holds_nor_learns_the_holder() {
    covers!("F-HST-15", "F-HST-16");
    let w = World::new();
    w.config(CONFIG);
    w.run().podman();
    let ctx = w.ctx();
    devices::add_moonlight(&ctx, "steamdeck", CERT_A).unwrap();
    let tablet = devices::add_moonlight(&ctx, "tablet", CERT_B).unwrap();
    devices::set_sandboxes(&ctx, tablet.id.as_str(), Sandboxes::Only(Vec::new())).unwrap();
    let companion = Arc::new(Companion::default());
    let a = sid("stream-a");
    // The steamdeck's launch of stream-a is under way.
    let deck = companion.hold(&a, SHA_A).unwrap();
    let handler = DeviceCalls {
        ctx: ctx.clone(),
        companion: companion.clone(),
        lang: "en".to_owned(),
    };
    // The tablet may not open it: refused as forbidden, not "in use by
    // steamdeck", and it holds nothing.
    let Reply::Prepared(Err(failure)) = handler.handle(launch(9, SHA_B, apps::app_id(&a))) else {
        panic!("a refusal");
    };
    assert_eq!(failure.status, 403, "{failure:?}");
    assert_eq!(failure.text, "This device may not open stream-a.");
    drop(deck);
    let Reply::Prepared(Err(failure)) = handler.handle(launch(10, SHA_B, apps::app_id(&a))) else {
        panic!("a refusal");
    };
    assert_eq!(failure.status, 403, "{failure:?}");
    assert!(!companion.held(&a));
}

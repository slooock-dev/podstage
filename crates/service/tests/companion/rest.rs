//! What the service asks podman while nothing changes.

use super::*;

impl Rig {
    /// Every podman call so far, as its arguments.
    fn all_podman(&self) -> Vec<Vec<String>> {
        self.world
            .run()
            .calls()
            .iter()
            .filter(|c| c.program == "podman")
            .map(args_of)
            .collect()
    }

    /// A running session of `stream-a` a surface started: the idle watch
    /// never stops it, the tick's end detection looks at it.
    fn session(&self) {
        let ctx = self.world.ctx();
        let a = sid("stream-a");
        let container = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";
        self.pod
            .container(&ctx.paths.container_name(&a))
            .id(container)
            .state("running")
            .image(IMAGE)
            .session("stream-a")
            .add();
        let home = self.world.root().join("homes").join("stream-a");
        let record = state::Record {
            owner: "owner".to_owned(),
            started: 100,
            origin: Origin::Surface,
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
    }
}

/// What the service asked podman while `wait` passed, after the start's
/// own calls settled.
fn asked_during(rig: &Rig, wait: impl FnOnce()) -> Vec<Vec<String>> {
    std::thread::sleep(Duration::from_millis(300));
    let before = rig.all_podman().len();
    wait();
    rig.all_podman().split_off(before)
}

/// The one call that lists the sessions.
fn is_listing(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("ps")
        && args.iter().any(|a| a.contains("podstage-session-"))
}

/// With no surface open and no session, the service makes no podman
/// call: the head's end shows on its connection, its image is compared
/// with facts a surface or a job read, and the tick lists no sessions
/// while there are none. Silent otherwise: a host at rest spends CPU on
/// podman forever.
#[test]
fn test_at_rest_the_service_asks_podman_nothing() {
    covers!("F-HST-28", "F-HST-30");
    let rig = Rig::new(CONFIG);
    // An ended session's folder outlives its state.
    let folder = rig.world.paths().session_dir(&sid("stream-a"));
    fs::create_dir_all(&folder).unwrap();
    let svc = rig.serve();
    rig.serving(&svc);
    let asked = asked_during(&rig, || {
        // 20 ticks and 10 image checks; then past every age.
        std::thread::sleep(Duration::from_millis(1000));
        rig.world.advance(Duration::from_secs(120));
        std::thread::sleep(Duration::from_millis(500));
    });
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(rig.head_runs.load(Ordering::SeqCst), 1);
    svc.stop().unwrap();
}

/// A running session with no surface open costs at most one listing
/// per 15 s (its end detection); its idle stop reads its own files.
#[test]
fn test_a_session_without_a_surface_lists_podman_at_most_every_15_s() {
    covers!("F-HST-30", "F-HST-27");
    let rig = Rig::new(CONFIG);
    rig.session();
    let svc = rig.serve();
    rig.serving(&svc);
    let asked = asked_during(&rig, || {
        std::thread::sleep(Duration::from_millis(1000));
    });
    assert!(asked.is_empty(), "within 15 s of the first look: {asked:?}");
    let asked = asked_during(&rig, || {
        rig.world.advance(Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(1000));
    });
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(is_listing(&asked[0]), "{asked:?}");
    svc.stop().unwrap();
}

/// While a page polls, one listing per poll and nothing else: the
/// tick lists nothing of its own, the image facts come from what the
/// head's start read until they are 60 s old, then one look refreshes
/// them.
#[test]
fn test_a_polling_page_costs_one_listing_per_poll() {
    covers!("T-STA-02", "F-API-01");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let poll = || {
        rig.world.advance(Duration::from_millis(1001));
        let answer = local(&svc, &Request::get("/api/v1/state"));
        assert_eq!(answer.status, 200, "{answer:?}");
        std::thread::sleep(Duration::from_millis(60));
    };
    let asked = asked_during(&rig, || (0..10).for_each(|_| poll()));
    assert_eq!(asked.len(), 10, "{asked:?}");
    assert!(asked.iter().all(|a| is_listing(a)), "{asked:?}");
    let asked = asked_during(&rig, || {
        rig.world.advance(Duration::from_secs(60));
        poll();
        poll();
    });
    let image: Vec<&Vec<String>> = asked.iter().filter(|a| a[0] == "image").collect();
    assert_eq!(image.len(), 2, "one exists, one inspect: {asked:?}");
    assert_eq!(
        asked.iter().filter(|a| is_listing(a)).count(),
        2,
        "{asked:?}"
    );
    svc.stop().unwrap();
}

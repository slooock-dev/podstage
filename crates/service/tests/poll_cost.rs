//! What a state poll costs in podman calls while sessions run and the
//! companion ticks: one call per build, the listing that also names the
//! container of a 0.10 session (`calls::running`), whatever the number of
//! sessions; no call per session; and the tick lists nothing of its own
//! while the polls list (its reap waits `REAP_EVERY` from the last
//! build).

mod common;

use std::time::Duration;

use common::{Request, local, opts};
use podstage_core::podman::calls::{OLD_NAME, SESSION_NAMES};
use podstage_core::run::{Cmd, Outcome};
use podstage_core::session::state;
use podstage_proto::Sid;
use podstage_proto::api::Origin;
use podstage_proto::api::limits::STATE_CACHE_MS;
use podstage_service::ServeOpts;
use podstage_service::companion::{CompanionOpts, Timing};
use podstage_testkit::{World, covers, wait};

const CONFIG: &str = "schema = 1\n\n\
    [[sandbox]]\nname = \"stream-a\"\nsteam = false\nport_base = 52000\n\n\
    [[sandbox]]\nname = \"stream-b\"\nsteam = false\nport_base = 53000\n";
const TICK: Duration = Duration::from_millis(50);
const POLLS: usize = 12;

fn podman_args(world: &World) -> Vec<Vec<String>> {
    world
        .run()
        .calls()
        .iter()
        .filter(|c: &&Cmd| c.program == "podman")
        .map(|c| {
            c.args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        })
        .collect()
}

#[test]
fn test_a_state_poll_lists_podman_once_beside_sessions_and_the_tick() {
    covers!("T-STA-02", "F-API-01");
    let world = World::new();
    world.config(CONFIG);
    let pod = world.run().podman();
    pod.image("aaaaaaaaaaaa0001").add();
    for (sid, id, pid) in [
        ("stream-a", "bbbbbbbbbbbb0001", 4101),
        ("stream-b", "bbbbbbbbbbbb0002", 4102),
    ] {
        pod.container(&world.paths().container_name(&Sid::parse(sid).unwrap()))
            .id(id)
            .image("aaaaaaaaaaaa0001")
            .state("running")
            .pid(pid)
            .session(sid)
            .add();
        let home = world.root().join("homes").join(sid);
        let record = state::Record {
            owner: "owner".to_owned(),
            started: 100,
            origin: Origin::Surface,
            kind: podstage_core::session::Kind::Play,
            surface: podstage_core::config::Surface::Podstage,
            resolution: "1920x1080@60".to_owned(),
            container: Some(id.to_owned()),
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
        state::save(&world.ctx(), &Sid::parse(sid).unwrap(), &record).unwrap();
    }
    // The running sessions' monitor reads the GPU: none here.
    world
        .run()
        .on("nvidia-smi", Vec::<String>::new())
        .not_found();
    // The head's start fails and waits an hour: what the companion asks of
    // podman from then on is its tick's listing alone.
    world.run().on("podman", ["run"]).answer(Outcome::Ran {
        status: 125,
        out: String::new(),
        err: "Error: no image\n".to_owned(),
        truncated: false,
    });
    let timing = Timing {
        tick: TICK,
        first_backoff: Duration::from_secs(3600),
        max_backoff: Duration::from_secs(3600),
        image_check: Duration::from_secs(3600),
        ..Timing::default()
    };
    let svc = podstage_service::start(
        world.ctx(),
        ServeOpts {
            companion: Some(CompanionOpts {
                lang: "en".to_owned(),
                timing,
            }),
            ..opts()
        },
    )
    .expect("start the service");
    // The tick's first look at the states lists podman on its own.
    wait::until("the tick lists the sessions", || {
        podman_args(&world)
            .iter()
            .any(|a| a.first().map(String::as_str) == Some("ps"))
    });

    let before = podman_args(&world).len();
    for _ in 0..POLLS {
        // Past the cache: every poll builds.
        world.advance(Duration::from_millis(STATE_CACHE_MS + 1));
        let answer = local(&svc, &Request::get("/api/v1/state"));
        assert_eq!(answer.status, 200, "{answer:?}");
        let sessions = answer.json()["sessions"].as_array().map_or(0, Vec::len);
        assert_eq!(sessions, 2, "{}", answer.json());
    }
    let during: Vec<Vec<String>> = podman_args(&world).split_off(before);
    let listing = [
        "ps",
        "-a",
        "--filter",
        SESSION_NAMES,
        "--filter",
        OLD_NAME,
        "--format",
        "json",
    ];
    let lists = during.iter().filter(|a| a.as_slice() == listing).count();
    let others: Vec<&Vec<String>> = during.iter().filter(|a| a.as_slice() != listing).collect();
    assert!(
        others.is_empty(),
        "no call beside the one listing, none per session: {others:?}"
    );
    // Each poll lists once; the tick adds none of its own.
    assert_eq!(lists, POLLS, "{lists} listings for {POLLS} polls");
    svc.stop().unwrap();
}

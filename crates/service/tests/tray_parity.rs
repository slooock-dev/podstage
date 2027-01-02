//! What the tray keeps of 0.10's: the figures of the status lines and
//! their setting, notices a click opens, the doctor at the tray's start,
//! and the end of a session told at the menu's opening.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use podstage_core::run::Caller;
use podstage_proto::api::{
    ActiveGame, GpuLoad, HostLoad, Perf, PlayStatus, Quality, SessionStatus, SessionStream, State,
    Surface, WebPage,
};
use podstage_proto::host::StreamPhase;
use podstage_service::notify;
use podstage_service::tray::menu::Event;
use podstage_service::tray::model::{self, Extras, IconState};
use podstage_service::tray::notices::{HOLD, Notice};
use podstage_service::tray::run::Checked;
use podstage_service::tray::{SHOW_PROBLEMS, STOP};
use podstage_testkit::covers;

use crate::common::avahi::signal;
use crate::common::bus::{PEER, WAIT, pair};
use crate::common::local_session::{forward_of, trade};
use crate::common::tray::*;
use crate::common::{Request, local};

/// Two running sessions with a game, fps and the host's load.
fn busy_host() -> State {
    let mut a = session("stream-a", SessionStatus::Running);
    a.game = Some(ActiveGame {
        name: "Example Game".to_owned(),
        appid: Some(480),
        game: None,
    });
    a.perf = Some(Perf {
        fps: Some(59.6),
        samples: 60,
    });
    a.stream = Some(SessionStream {
        state: StreamPhase::Streaming.into(),
        device: Some("tablet".to_owned()),
        since: 1,
        mode: None,
        codec: None,
        beside: None,
        can_join: false,
        hdr: false,
    });
    a.quality = Some(Quality {
        fps: 58.2,
        bitrate_kbps: 20500.0,
        encode_ms: 3.0,
        round_trip_ms: None,
        loss_percent: None,
        hint: None,
    });
    let mut b = session("stream-b", SessionStatus::Running);
    b.surface = Some(Surface::Podstage);
    b.perf = Some(Perf {
        fps: Some(30.2),
        samples: 60,
    });
    let mut s = state(
        vec![
            sandbox("stream-a", PlayStatus::Running),
            sandbox("stream-b", PlayStatus::Running),
        ],
        vec![a, b],
    );
    s.host.load = Some(HostLoad {
        cpu_percent: Some(12.4),
        ram_used_mb: None,
        ram_total_mb: None,
        gpu: Some(GpuLoad {
            name: "GPU".to_owned(),
            percent: Some(45.0),
            vram_used_mb: Some(3072),
            vram_total_mb: Some(8192),
            encoder_sessions: None,
        }),
    });
    s
}

fn lines(m: &model::TrayModel) -> Vec<String> {
    m.entries
        .iter()
        .filter(|e| {
            e.key.starts_with("status:") || e.key.starts_with("session.tab:") || e.key == "load"
        })
        .map(|e| e.label.clone())
        .collect()
}

const LOADED: [&str; 3] = [
    "● stream-a · tablet · Example Game · 58 fps · 20.5 Mbit/s",
    "● stream-b · podstage (without Steam) · no device · 30 fps",
    "CPU 12 % · GPU 45 % · VRAM 3.0/8.0 GB",
];
const UNLOADED: [&str; 2] = [
    "● stream-a · tablet · Example Game",
    "● stream-b · podstage (without Steam) · no device",
];

#[test]
fn test_status_lines_carry_game_and_load() {
    covers!("F-TRY-01");
    let load = Extras {
        load: true,
        ..Extras::default()
    };
    let m = model::model(&busy_host(), &load, "en");
    assert_eq!(lines(&m), LOADED);
    assert_eq!(m.tooltip, format!("podstage\n{}", LOADED.join("\n")));
    let m = model::model(&busy_host(), &Extras::default(), "en");
    assert_eq!(lines(&m), UNLOADED);
    // Nothing runs: one line says so.
    let idle = state(vec![sandbox("stream-a", PlayStatus::Ready)], vec![]);
    let m = model::model(&idle, &load, "en");
    assert_eq!(lines(&m), ["○ stopped"]);
    assert_eq!(m.tooltip, "podstage\n○ stopped");
    assert_eq!(lines(&model::model(&idle, &load, "de")), ["○ gestoppt"]);
}

fn config(tray_load: &str) -> String {
    format!("schema = 1\n\n[web]\nlan = false\n\n[app]\ntray_load = \"{tray_load}\"\n")
}

#[test]
fn test_tray_load_takes_effect() {
    covers!("F-TRY-01");
    let scene = Scene::with("en", busy_host(), &config("off"), Checked::default());
    assert_eq!(lines(&scene.model()), UNLOADED);
    scene.world.config(&config("always"));
    scene.next(busy_host());
    assert_eq!(lines(&scene.model()), LOADED);

    // While the window is open: the figures show while a local page reads
    // the state.
    scene.world.config(&config("window"));
    scene.next(busy_host());
    assert_eq!(lines(&scene.model()), UNLOADED);
    scene.set(busy_host());
    let stamp = scene.state.lock().unwrap().config_rev;
    let shared = scene.shared();
    shared
        .snapshot
        .for_reader(&shared.ctx, &shared.jobs, Some(&Caller::Local))
        .unwrap();
    wait("the page's state in the tray", || {
        scene.seen.0.lock().unwrap().models.last().unwrap().0 == stamp
    });
    assert_eq!(lines(&scene.model()), LOADED);
}

#[test]
fn test_notice_clicks_open_their_page() {
    covers!("F-TRY-01");
    let running = state(
        vec![sandbox("stream-a", PlayStatus::Running)],
        vec![session("stream-a", SessionStatus::Running)],
    );
    let scene = Scene::new("en", running);
    scene.next(state(vec![sandbox("stream-a", PlayStatus::Ready)], vec![]));
    scene.next(state(vec![sandbox("stream-a", PlayStatus::Ready)], vec![]));
    let ended = scene.notices();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(ended[0].page, Some(WebPage::Session));

    // A device asks: the notice names address and check, its click opens
    // the Devices page with the answer.
    scene
        .world
        .config("schema = 1\n\n[web]\nlan = false\naccess_requests = true\n");
    let svc = scene.svc.as_ref().unwrap();
    let asked = local(
        svc,
        &Request::post("/api/v1/auth/request", r#"{"device":"tablet"}"#),
    );
    assert_eq!(asked.status, 200);
    wait("the request's notice", || scene.notices().len() == 2);
    let check = podstage_core::auth::requests::pending(&scene.shared().ctx)[0].check;
    let asks = &scene.notices()[1];
    assert_eq!(
        asks.body,
        format!("Allow device 'tablet' (192.168.1.50)?\nAllow only if the device shows {check}.")
    );
    assert_eq!(asks.page, Some(WebPage::Devices));

    scene.send(Event::Notice(WebPage::Session));
    scene.send(Event::Notice(WebPage::Devices));
    wait("two browser starts", || scene.opened().len() == 2);
    let page = |url: &str| {
        let t = url.rsplit("t=").next().unwrap();
        forward_of(&trade(svc, t)).unwrap_or_default()
    };
    assert_eq!(page(&scene.opened()[0]), "/#session");
    assert_eq!(page(&scene.opened()[1]), "/#devices");
}

/// The Notifications daemon's side of a pair: records each Notify's
/// actions and answers id 7.
#[derive(Clone, Default)]
struct Daemon {
    actions: Arc<Mutex<Vec<Vec<String>>>>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Daemon {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        _app: String,
        _replaces: u32,
        _icon: String,
        _summary: String,
        _body: String,
        actions: Vec<String>,
        _hints: std::collections::HashMap<String, zbus::OwnedVariant>,
        _expire: i32,
    ) -> u32 {
        self.actions.lock().unwrap().push(actions);
        7
    }
}

#[tokio::test(flavor = "current_thread")]
async fn test_a_notice_with_a_page_asks_for_clicks() {
    covers!("F-TRY-01");
    let daemon = Daemon::default();
    let actions = daemon.actions.clone();
    let (peer, conn) = pair(|b| b.serve_at("/org/freedesktop/Notifications", daemon)).await;
    let mut clicks = notify::clicks(&conn).await.unwrap();
    let with = Notice {
        summary: "podstage".to_owned(),
        body: "The session of 'stream-a' ended.".to_owned(),
        page: Some(WebPage::Session),
    };
    assert_eq!(notify::send(&conn, &with).await.unwrap(), 7);
    let without = Notice { page: None, ..with };
    notify::send(&conn, &without).await.unwrap();
    assert_eq!(
        *actions.lock().unwrap(),
        [vec!["default".to_owned(), "podstage".to_owned()], vec![]]
    );
    // Another action key is no click on the notice itself.
    for key in ["other", "default"] {
        peer.send(&signal(
            PEER,
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "ActionInvoked",
            &(7u32, key),
        ))
        .await
        .unwrap();
    }
    let got = tokio::time::timeout(WAIT, clicks.next())
        .await
        .expect("a click in time");
    assert_eq!(got, Some(7));
}

#[test]
fn test_the_doctor_runs_at_start_and_only_fails_ask() {
    covers!("F-TRY-01", "T-TRY-01");
    let idle = || state(vec![sandbox("stream-a", PlayStatus::Ready)], vec![]);
    let warned = Checked {
        fails: 0,
        warns: 2,
        finished: 1,
        ..Checked::default()
    };
    let scene = Scene::with("en", idle(), &config("always"), warned);
    wait("the doctor's count", || {
        scene.model().find(SHOW_PROBLEMS).is_some()
    });
    assert_eq!(
        scene.model().find(SHOW_PROBLEMS).unwrap().label,
        "Setup: 2 problem(s)"
    );
    assert_eq!(scene.model().icon, IconState::Idle);
    assert_eq!(scene.doctor_runs.load(Ordering::SeqCst), 1);

    let failed = Checked {
        fails: 1,
        warns: 0,
        finished: 1,
        ..Checked::default()
    };
    let scene = Scene::with("en", idle(), &config("always"), failed);
    wait("the doctor's count", || {
        scene.model().find(SHOW_PROBLEMS).is_some()
    });
    assert_eq!(scene.model().icon, IconState::Attention);
    assert_eq!(
        scene.model().tooltip,
        "podstage\n○ stopped\nSetup: 1 problem(s)"
    );
}

#[test]
fn test_an_end_is_told_at_the_menu_opening() {
    covers!("T-TRY-02");
    let running = state(
        vec![sandbox("stream-a", PlayStatus::Running)],
        vec![session("stream-a", SessionStatus::Running)],
    );
    let scene = Scene::new("en", running);
    assert!(scene.model().find(&format!("{STOP}:stream-a")).is_some());
    // The session ends while no page reads; the person opens the menu
    // once, and nothing else happens.
    scene.next(state(vec![sandbox("stream-a", PlayStatus::Ready)], vec![]));
    assert!(scene.notices().is_empty());
    scene.world.advance(HOLD + Duration::from_millis(1));
    wait("the end's notice", || !scene.notices().is_empty());
    let n = scene.notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0].body, "The session of 'stream-a' ended.");
}

#[test]
fn test_an_end_is_told_after_a_build_inside_the_hold() {
    covers!("T-TRY-02");
    let running = state(
        vec![sandbox("stream-a", PlayStatus::Running)],
        vec![session("stream-a", SessionStatus::Running)],
    );
    let scene = Scene::new("en", running);
    let gone = || state(vec![sandbox("stream-a", PlayStatus::Ready)], vec![]);
    scene.next(gone());
    // Half a hold later something builds the state again (a config write
    // here): it still holds the end, and it is the cached state when the
    // hold has passed.
    scene.world.advance(HOLD / 2);
    let mut again = gone();
    again.config_rev = scene.state.lock().unwrap().config_rev + 1;
    let stamp = again.config_rev;
    *scene.state.lock().unwrap() = again;
    scene
        .world
        .config("schema = 1\n\n[web]\nlan = false\n# rebuilt\n");
    scene.send(Event::Shown);
    wait("the build inside the hold", || {
        scene.seen.0.lock().unwrap().models.last().unwrap().0 == stamp
    });
    assert!(scene.notices().is_empty());
    scene.world.advance(HOLD / 2 + Duration::from_millis(100));
    wait("the end's notice", || !scene.notices().is_empty());
    assert_eq!(scene.notices()[0].body, "The session of 'stream-a' ended.");
}

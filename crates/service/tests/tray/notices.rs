//! What the tray says on its own, and when.

use podstage_core::auth::devices;
use podstage_core::auth::requests::{self, AccessState};
use podstage_core::error::Error;
use podstage_proto::Code;
use podstage_proto::api::DeviceRight;
use podstage_service::tray::run::Checked;

use super::*;
use crate::common::jobs::spec;

#[test]
fn test_notice_only_for_stops_nobody_asked_for() {
    covers!("T-TRY-02");
    let all = || {
        state(
            vec![
                sandbox("stream-a", PlayStatus::Running),
                sandbox("stream-b", PlayStatus::Running),
                sandbox("stream-c", PlayStatus::Running),
            ],
            vec![
                session("stream-a", SessionStatus::Running),
                session("stream-b", SessionStatus::Running),
                session("stream-c", SessionStatus::Running),
            ],
        )
    };
    let without = |gone: &[&str]| {
        let mut s = all();
        s.sessions
            .retain(|e| !gone.contains(&e.sandbox.as_ref().unwrap().as_str()));
        s
    };
    let scene = Scene::new("en", all());

    // Stop stream-a from the menu: its end is the person's own.
    scene.click(&format!("{STOP}:stream-a"));
    wait("the stop job", || {
        scene
            .shared()
            .jobs
            .running()
            .iter()
            .any(|j| j.kind == JobKind::PlayStop)
    });
    scene.next(without(&["stream-a"]));
    std::fs::write(stop_release(scene.shared()), "").unwrap();
    wait("the stop job's end", || {
        scene.shared().jobs.running().is_empty()
    });

    // stream-b ends on its own, stream-c restarts within one build.
    scene.next(without(&["stream-a", "stream-b", "stream-c"]));
    assert!(scene.notices().is_empty(), "{:?}", scene.notices());
    scene.next(without(&["stream-a", "stream-b"]));
    let notices = scene.notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].summary, "podstage");
    assert_eq!(notices[0].body, "The session of 'stream-b' ended.");
    scene.next(without(&["stream-a", "stream-b"]));
    assert_eq!(scene.notices().len(), 1);
}

#[test]
fn test_start_outcomes() {
    covers!("F-TRY-01");
    let scene = Scene::new(
        "en",
        state(ready(&["stream-a", "stream-b", "stream-c"]), vec![]),
    );

    // A failed start is one notice with the sentence of the job's code,
    // the web UI's, not the service's English detail.
    scene.click(&format!("{START}:stream-b"));
    wait("the failed start's notice", || !scene.notices().is_empty());
    let n = scene.notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(
        n[0].body,
        "The start of 'stream-b' failed: The streaming image is missing or outdated. Build it, then start the session again."
    );

    // A blocked start of the tray's own opens the Sessions page.
    scene.click(&format!("{START}:stream-c"));
    wait("the Sessions page", || scene.opened().len() == 1);
    assert_eq!(page_of(&scene, &scene.opened()[0]), "/#session");

    // A start that is done says nothing, nor does a reserved session that
    // is cleared.
    scene.click(&format!("{START}:stream-a"));
    wait("the start's end", || {
        scene.shared().jobs.running().is_empty()
    });
    let mut reserved = state(ready(&["stream-b", "stream-c"]), vec![]);
    reserved
        .sessions
        .push(session("stream-a", SessionStatus::Reserved));
    scene.next(reserved);
    scene.next(state(ready(&["stream-a", "stream-b", "stream-c"]), vec![]));
    scene.next(state(ready(&["stream-a", "stream-b", "stream-c"]), vec![]));
    assert_eq!(scene.notices().len(), 1, "{:?}", scene.notices());
    assert_eq!(scene.opened().len(), 1);
}

/// With the notices off, a start the person clicked in the tray still
/// reports its failure; one made elsewhere does not.
#[test]
fn test_a_failed_start_from_the_tray_is_told_with_the_notices_off() {
    covers!("F-TRY-01", "T-TRY-02");
    let off = "schema = 1\n\n[web]\nlan = false\n\n[app]\nnotifications = false\n";
    let first = state(ready(&["stream-a", "stream-b"]), vec![]);
    let scene = Scene::with("en", first, off, Checked::default());
    // A start of another surface that fails.
    let shared = scene.shared();
    shared
        .jobs
        .start(
            spec("play.start", Some("stream-a")),
            || Ok(()),
            |_| Err::<(), _>(Error::new(Code::ImageMissing, "no image")),
        )
        .unwrap();
    wait("its end", || scene.shared().jobs.running().is_empty());
    scene.next(state(ready(&["stream-a", "stream-b"]), vec![]));
    assert!(scene.notices().is_empty(), "{:?}", scene.notices());

    scene.click(&format!("{START}:stream-b"));
    wait("the failed start's notice", || !scene.notices().is_empty());
    let n = scene.notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(
        n[0].body.starts_with("The start of 'stream-b' failed"),
        "{n:?}"
    );
}

#[test]
fn test_tray_never_wakes_the_service_at_rest() {
    covers!("R-UI-03");
    let scene = Scene::new("en", state(ready(&["stream-a"]), vec![]));
    let builds = scene.builds.load(std::sync::atomic::Ordering::SeqCst);
    let models = scene.models();

    // No timer: an hour passes on the clock and in a while of real time,
    // nothing is read.
    scene.world.advance(Duration::from_secs(3600));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        scene.builds.load(std::sync::atomic::Ordering::SeqCst),
        builds
    );
    assert_eq!(scene.models(), models);

    // A page's read feeds the tray: one build for both.
    scene.set(state(
        vec![sandbox("stream-a", PlayStatus::Running)],
        vec![session("stream-a", SessionStatus::Running)],
    ));
    let shared = scene.shared();
    shared
        .snapshot
        .for_reader(&shared.ctx, &shared.jobs, Some(&Caller::Local))
        .unwrap();
    scene.wait_models(models + 1);
    assert_eq!(
        scene.builds.load(std::sync::atomic::Ordering::SeqCst),
        builds + 1
    );
    assert_eq!(scene.model().icon, IconState::Running);
}

#[test]
fn test_a_device_asking_is_told_without_a_poll() {
    covers!("F-TRY-01", "R-UI-03");
    let scene = Scene::new("en", state(ready(&["stream-a"]), vec![]));
    scene
        .world
        .config("schema = 1\n\n[web]\nlan = false\naccess_requests = true\n");
    // The served request reaches the tray; no page reads the state.
    let svc = scene.svc.as_ref().unwrap();
    let asked = local(
        svc,
        &Request::post("/api/v1/auth/request", r#"{"device":"tablet"}"#),
    );
    assert_eq!(asked.status, 200);
    wait("the request's notice", || !scene.notices().is_empty());
    let n = scene.notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(
        n[0].body
            .starts_with("Allow device 'tablet' (192.168.1.50)?\n"),
        "{n:?}"
    );
    wait("the request's entry", || {
        keys(&scene.model()).iter().any(|k| k.starts_with(ALLOW))
    });
    assert_eq!(scene.model().icon, IconState::Attention);
}

/// With one sandbox to give, the entry lets the device in to play there;
/// the label carries the number, and the click names the request it was
/// made on, also when a second device asks under the same name.
#[test]
fn test_allow_works_from_the_menu_while_there_is_one_sandbox() {
    covers!("F-DEV-18", "F-TRY-01");
    let asked = |id: &str, check| PendingDevice {
        id: id.to_owned(),
        name: "tablet".to_owned(),
        address: "192.168.1.50".to_owned(),
        check,
        handover: false,
    };
    let two = Extras {
        requests: vec![asked("r1", 42), asked("r2", 17)],
        ..Extras::default()
    };
    let one = state(ready(&["stream-a"]), vec![]);
    let m = model::model(&one, &two, "en");
    let entry = m.find(&format!("{ALLOW}:r2")).unwrap();
    assert_eq!(entry.label, "Allow device 'tablet' if it shows 17");
    assert_eq!(
        entry.action,
        Some(Action::Allow {
            request: "r2".to_owned(),
            sandbox: sid("stream-a")
        })
    );
    // None and several are a question for the page.
    for names in [&[][..], &["stream-a", "stream-b"]] {
        let m = model::model(&state(ready(names), vec![]), &two, "en");
        let entry = m.find(&format!("{ALLOW}:r1")).unwrap();
        assert_eq!(entry.label, "Allow device 'tablet' …");
        assert_eq!(entry.action, Some(Action::Open(Some(WebPage::Devices))));
    }

    // Through the route: the device plays, in that sandbox.
    let config = "schema = 1\n\n[web]\nlan = false\naccess_requests = true\n\n\
                  [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n";
    let scene = Scene::with("en", one.clone(), config, Checked::default());
    let ctx = scene.world.ctx();
    let ticket = requests::ask(&ctx, "tablet", "192.168.1.50").unwrap();
    let mut allowed = None;
    scene.next(one.clone());
    scene.click(&format!("{ALLOW}:{}", ticket.id));
    wait("the token", || {
        allowed = match requests::poll(&ctx, &ticket.id, ticket.poll.as_str()).unwrap() {
            AccessState::Allowed { token } => Some(token),
            _ => None,
        };
        allowed.is_some()
    });
    let device = devices::verify(&ctx, allowed.unwrap().as_str())
        .unwrap()
        .unwrap();
    assert_eq!(device.right, DeviceRight::Play);
    assert_eq!(device.sandboxes.listed(), Some(vec![sid("stream-a")]));
    // Only the question itself was announced: the allow met no refusal.
    let said = scene.notices();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].body.contains("Allow only if the device shows"));
}

#[test]
fn test_no_allow_while_access_requests_are_off() {
    covers!("F-TRY-01");
    let scene = Scene::new("en", state(ready(&["stream-a"]), vec![]));
    // A request left from a switch-off whose deny failed: filed while the
    // switch was on, then the switch turned off by hand.
    scene
        .world
        .config("schema = 1\n\n[web]\nlan = false\naccess_requests = true\n");
    podstage_core::auth::requests::ask(&scene.world.ctx(), "tablet", "192.168.1.50").unwrap();
    scene
        .world
        .config("schema = 1\n\n[web]\nlan = false\naccess_requests = false\n");
    scene.next(state(ready(&["stream-a"]), vec![]));
    assert!(
        !keys(&scene.model()).iter().any(|k| k.starts_with(ALLOW)),
        "{:?}",
        keys(&scene.model())
    );
    assert_ne!(scene.model().icon, IconState::Attention);
    assert!(scene.notices().is_empty(), "{:?}", scene.notices());
}

#[test]
fn test_tray_shows_the_pairing_entry_while_pending() {
    covers!("F-DEV-12", "F-TRY-01");
    let idle = state(ready(&["stream-a"]), vec![]);
    let waiting = Extras {
        pairing: vec![super::pending_pairing()],
        ..Extras::default()
    };
    let m = model::model(&idle, &waiting, "en");
    let entry = m.find(&format!("{PAIR}:r1")).unwrap();
    assert_eq!(
        entry.label,
        "192.168.1.50 (name: \"tablet\"): enter pairing PIN …"
    );
    assert!(entry.enabled);
    assert_eq!(entry.action, Some(Action::Open(Some(WebPage::Devices))));
    assert_eq!(m.icon, IconState::Attention);
    assert_eq!(
        m.tooltip,
        "podstage\n○ stopped\n192.168.1.50 (name: \"tablet\"): Moonlight device waiting for a PIN"
    );
    assert_eq!(
        model::model(&idle, &waiting, "de")
            .find(&format!("{PAIR}:r1"))
            .unwrap()
            .label,
        "192.168.1.50 (Name: \"tablet\"): Kopplungs-PIN eingeben …"
    );
    assert!(
        model::model(&idle, &Extras::default(), "en")
            .find(&format!("{PAIR}:r1"))
            .is_none()
    );

    // In the running tray: one notice when the pairing starts to wait, and
    // the entry leaves with it.
    let scene = Scene::new("en", idle.clone());
    let companion = scene.shared().companion.clone();
    assert!(scene.model().find(&format!("{PAIR}:r1")).is_none());
    companion.set_pairing(vec![super::pending_pairing()]);
    scene.next(idle.clone());
    assert!(scene.model().find(&format!("{PAIR}:r1")).is_some());
    scene.next(idle.clone());
    let n = scene.notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(
        n[0].body,
        "192.168.1.50 (name: \"tablet\"): Moonlight device waiting for a PIN"
    );
    assert_eq!(n[0].page, Some(WebPage::Devices));
    companion.set_pairing(Vec::new());
    scene.next(idle);
    assert!(scene.model().find(&format!("{PAIR}:r1")).is_none());
    assert_eq!(scene.notices().len(), 1);
}

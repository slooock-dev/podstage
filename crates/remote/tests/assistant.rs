//! The assistant and the update offer as the screens run them, against a
//! fake host and a scripted runner. Steam, its files and the client's data
//! folder are temporary; nothing real is closed, started or written.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_remote::args::StartMode;
use podstage_remote::screens::{App, Overlay, Page, SetupButton, SetupStep, UpdatePhase};
use podstage_remote::state::ClientState;
use podstage_remote::{launchsh, shortcut, update};
use podstage_sdlui::{Action, Dir};
use podstage_testkit::{FakeRun, covers};
use serde_json::json;
use sha2::{Digest, Sha256};
use support::*;

const ACCOUNT: &str = "12345";

struct Setup {
    home: Home,
    run: Arc<FakeRun>,
    now: u64,
}

impl Setup {
    fn new() -> Setup {
        let home = Home::new("");
        let run = Arc::new(FakeRun::new());
        run.on("avahi-browse", Vec::<String>::new()).not_found();
        Setup { home, run, now: 0 }
    }

    fn steam_home(&self, app: &App) -> PathBuf {
        app.env.home.clone()
    }

    fn app(&self, state: ClientState, host: &str, code: &str) -> App {
        let mut env = self.home.env();
        let download = env.home.join("Downloads/podstage-client.AppImage");
        fs::create_dir_all(download.parent().expect("parent")).expect("folder");
        fs::write(&download, "client").expect("download");
        fs::create_dir_all(
            env.home
                .join(".local/share/Steam/userdata")
                .join(ACCOUNT)
                .join("config"),
        )
        .expect("account");
        env.appimage = Some(download);
        env.applications = Some(env.home.join(".local/share/applications"));
        env.runner = self.run.clone();
        App::new(env, state, StartMode::Assistant, host, code)
    }

    fn until(&mut self, app: &mut App, what: &str, ready: impl Fn(&App) -> bool) {
        until(what, || {
            self.now += 100;
            app.tick(self.now);
            ready(app)
        });
    }
}

fn at(app: &App, step: SetupStep) -> bool {
    matches!(&app.page, Page::Assistant(a) if a.step == step && !a.buttons.is_empty())
}

fn press(app: &mut App, button: SetupButton) {
    let Page::Assistant(a) = &app.page else {
        panic!("not the assistant");
    };
    let at = a.buttons.iter().position(|b| *b == button).expect("button");
    for _ in 0..at {
        app.act(Action::Move(Dir::Down));
    }
    app.act(Action::Confirm);
}

#[test]
fn test_the_assistant_places_signs_in_and_creates_the_shortcut() {
    covers!("F-CLT-03", "F-CLT-10", "R-CLT-07");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/auth/pair" => ok(json!({"token": "new-token"})),
        _ => plain(false)(r),
    });
    let mut s = Setup::new();
    s.run.on("pgrep", ["-x", "steam"]).ran(1, "", "");
    let address = host.base.trim_start_matches("http://").to_owned();
    let mut app = s.app(ClientState::default(), &address, "abc234");

    s.until(&mut app, "the sign-in step", |a| {
        matches!(a.page, Page::Host(_))
    });
    let data = app.env.dirs.data.clone();
    assert!(data.join(update::CURRENT).is_file());
    assert!(data.join(launchsh::NAME).is_file());
    let apps = app.env.applications.clone().expect("menu folder");
    assert!(apps.join("podstage-client.desktop").is_file());
    // Prefilled: "Sign in" has the focus.
    app.act(Action::Confirm);
    s.until(&mut app, "the shortcut step", |a| {
        at(a, SetupStep::Shortcut)
    });
    let Page::Assistant(page) = &app.page else {
        unreachable!()
    };
    let done: Vec<SetupStep> = page.lines.iter().map(|(s, _)| *s).collect();
    assert_eq!(done, [SetupStep::Place, SetupStep::Host]);
    assert_eq!(
        page.buttons,
        [SetupButton::Create, SetupButton::Skip, SetupButton::Quit]
    );
    press(&mut app, SetupButton::Create);
    s.until(&mut app, "the end", |a| at(a, SetupStep::Done));
    let Page::Assistant(page) = &app.page else {
        unreachable!()
    };
    assert_eq!(page.buttons, [SetupButton::Continue, SetupButton::Quit]);
    assert!(page.text.contains("application menu"), "{}", page.text);
    let config = s
        .steam_home(&app)
        .join(".local/share/Steam/userdata")
        .join(ACCOUNT)
        .join("config");
    assert!(config.join("shortcuts.vdf").is_file());
    let id = shortcut::appid(&data.join(launchsh::NAME));
    assert!(config.join(format!("grid/{id}_hero.png")).is_file());
    assert_eq!(
        ClientState::load(&app.env.dirs.state_file()).token,
        "new-token"
    );
    // Steam was closed already: nothing asked it to close.
    assert!(s.run.calls().iter().all(|c| c.program != "steam"));
    s.run.assert_no_undeclared();
    press(&mut app, SetupButton::Continue);
    assert!(matches!(app.page, Page::Tiles(_)));
}

#[test]
fn test_a_signed_in_client_keeps_its_host_and_may_skip() {
    covers!("F-CLT-03");
    let host = FakeHost::start(plain(false));
    let mut s = Setup::new();
    let state = ClientState {
        host: host.base.clone(),
        token: "test-token".to_owned(),
        ..ClientState::default()
    };
    let mut app = s.app(state, "", "");
    s.until(&mut app, "the shortcut step", |a| {
        at(a, SetupStep::Shortcut)
    });
    let Page::Assistant(page) = &app.page else {
        unreachable!()
    };
    let done: Vec<SetupStep> = page.lines.iter().map(|(s, _)| *s).collect();
    assert_eq!(done, [SetupStep::Place, SetupStep::Host]);
    press(&mut app, SetupButton::Skip);
    assert!(at(&app, SetupStep::Done));
    assert!(s.run.calls().iter().all(|c| c.program != "pgrep"));
    press(&mut app, SetupButton::Quit);
    assert!(app.quit);
}

/// The assistant makes no sandbox: its end goes on to those of the host.
/// Without one a device that only plays is told where one comes from.
#[test]
fn test_the_end_offers_the_sandboxes_or_says_where_to_get_one() {
    covers!("F-CLT-03", "F-DEV-13");
    for (right, own, told) in [
        ("play", true, false),
        ("play", false, true),
        ("manage", false, false),
    ] {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/state" => {
                let own = own.then(|| sandbox("stream-a", true, json!([])));
                let mut state = state(vec![], own.into_iter().collect());
                state["right"] = json!(right);
                ok(state)
            }
            _ => plain(false)(r),
        });
        let mut s = Setup::new();
        let state = ClientState {
            host: host.base.clone(),
            token: "test-token".to_owned(),
            ..ClientState::default()
        };
        let mut app = s.app(state, "", "");
        s.until(&mut app, "the shortcut step", |a| {
            at(a, SetupStep::Shortcut)
        });
        press(&mut app, SetupButton::Skip);
        s.until(&mut app, "the host's state", |a| a.host().state.is_some());
        assert!(at(&app, SetupStep::Done));
        assert_eq!(app.no_sandbox().is_some(), told, "{right} {own}");
        press(&mut app, SetupButton::Continue);
        assert!(matches!(app.page, Page::Tiles(_)));
        assert_eq!(app.shown().len(), usize::from(own));
    }
}

fn package_host(version: &'static str, api: u32, body: &'static [u8]) -> FakeHost {
    let sha: String = Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/hello" => {
            let mut h = hello();
            h["version"] = json!(version);
            h["api"] = json!(api);
            h["client"] = json!({"version": version, "sha256": sha, "size": body.len()});
            ok(h)
        }
        update::PACKAGE_PATH => Answer {
            status: 200,
            headers: String::new(),
            body: body.to_vec(),
        },
        _ => plain(false)(r),
    })
}

fn tiles(host: &FakeHost, s: &Setup) -> App {
    let mut env = s.home.env();
    env.runner = s.run.clone();
    let state = ClientState {
        host: host.base.clone(),
        token: "test-token".to_owned(),
        ..ClientState::default()
    };
    App::new(env, state, StartMode::Tiles, "", "")
}

#[test]
fn test_an_offer_can_wait_and_a_required_update_cannot() {
    covers!("F-UPD-02", "T-CLT-03");
    let api = podstage_proto::api::API_LEVEL;
    let host = package_host("9.9.9", api, b"package");
    let mut s = Setup::new();
    let mut app = tiles(&host, &s);
    s.until(&mut app, "the offer", |a| {
        matches!(a.overlay, Some(Overlay::Update(_)))
    });
    let Some(Overlay::Update(prompt)) = &app.overlay else {
        unreachable!()
    };
    assert!(!prompt.required);
    // Later: closed, not asked again in this run, still in the menu.
    app.act(Action::Back);
    assert!(app.overlay.is_none());
    for _ in 0..5 {
        s.now += 100;
        app.tick(s.now);
    }
    assert!(app.overlay.is_none());
    app.act(Action::Menu);
    app.act(Action::Move(Dir::Down));
    app.act(Action::Confirm);
    assert!(
        matches!(app.overlay, Some(Overlay::Update(_))),
        "the menu's update entry"
    );

    let other = package_host("9.9.9", api + 1, b"package");
    let mut app = tiles(&other, &s);
    s.until(&mut app, "the demand", |a| {
        matches!(a.overlay, Some(Overlay::Update(_)))
    });
    let Some(Overlay::Update(prompt)) = &app.overlay else {
        unreachable!()
    };
    assert!(prompt.required);
    app.act(Action::Back);
    assert!(app.quit, "no later for another API level");
}

#[test]
fn test_update_now_installs_and_hands_launch_sh_to_main() {
    covers!("F-UPD-02", "R-CLT-03");
    let api = podstage_proto::api::API_LEVEL;
    let host = package_host("9.9.9", api, b"new client");
    let s = Setup::new();
    let data = s.home.dirs().data;
    fs::create_dir_all(&data).expect("data");
    fs::write(data.join(update::CURRENT), "old client").expect("client");
    launchsh::write(&data).expect("launch.sh");
    let new = data.join(update::NEW);
    s.run
        .on(new.as_os_str(), ["--version"])
        .ok("podstage 9.9.9\n");
    let mut s = s;
    let mut app = tiles(&host, &s);
    s.until(&mut app, "the offer", |a| {
        matches!(a.overlay, Some(Overlay::Update(_)))
    });
    app.act(Action::Confirm);
    s.until(&mut app, "the install", |a| a.quit);
    assert_eq!(
        app.exec.as_deref(),
        Some(data.join(launchsh::NAME).as_path())
    );
    assert_eq!(
        fs::read(data.join(update::CURRENT)).expect("client"),
        b"new client"
    );
    assert_eq!(
        fs::read(data.join(update::PREV)).expect("prev"),
        b"old client"
    );
    assert_eq!(
        fs::read_to_string(data.join(update::MARKER)).expect("marker"),
        "0\n"
    );
    assert_eq!(app.state.pending_version, "9.9.9");
    assert!(
        host.requests()
            .iter()
            .any(|r| r.path == update::PACKAGE_PATH && r.auth.is_none())
    );

    // A package that fails its check: the version is declined, the client
    // stays.
    let bad = package_host("9.9.8", api, b"new client");
    fs::write(data.join(update::CURRENT), "old client").expect("client");
    let _ = fs::remove_file(data.join(update::MARKER));
    let mut app = tiles(&bad, &s);
    s.until(&mut app, "the offer", |a| {
        matches!(a.overlay, Some(Overlay::Update(_)))
    });
    app.act(Action::Confirm);
    s.until(&mut app, "the failure", |a| {
        matches!(&a.overlay, Some(Overlay::Update(p)) if matches!(p.phase, UpdatePhase::Failed(_)))
    });
    assert!(!app.quit);
    assert_eq!(app.state.declined_versions, ["9.9.8"]);
    assert_eq!(
        fs::read(data.join(update::CURRENT)).expect("client"),
        b"old client"
    );
    assert!(!Path::new(&new).exists());
}
